//! 唯讀走訪器。整個檔案只用 read_dir / metadata，沒有任何會修改或刪除檔案的呼叫。
//! 掃描（scan）與清理（clean）共用同一個走訪器；真正的刪除與刪除前的重新驗證在 safety.rs / clean.rs。
//!
//! 安全重點：
//! - 不跟隨符號連結 / junction（遇到就略過並計數）
//! - 讀不到（權限不足）或被鎖住的項目只計數，不中斷
//! - 命中排除清單（LingChat 資料）的目錄整棵略過
//! - 用迭代（不是遞迴）走目錄，避免很深的目錄把堆疊用爆

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::Serialize;

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
pub struct Counts {
    pub bytes: u64,
    pub files: u64,
    pub dirs: u64,
    pub skipped_denied: u64,
    pub skipped_locked: u64,
    pub skipped_symlink: u64,
    pub skipped_excluded: u64,
    pub skipped_error: u64,
    /// 根目錄本身就讀不到（權限不足）
    pub root_denied: bool,
    /// 根目錄不存在
    pub root_missing: bool,
    /// 超過時間上限而中途停止
    pub truncated: bool,
}

impl Counts {
    pub fn skipped_total(&self) -> u64 {
        self.skipped_denied
            + self.skipped_locked
            + self.skipped_symlink
            + self.skipped_excluded
            + self.skipped_error
    }

    pub fn merge(&mut self, o: &Counts) {
        self.bytes += o.bytes;
        self.files += o.files;
        self.dirs += o.dirs;
        self.skipped_denied += o.skipped_denied;
        self.skipped_locked += o.skipped_locked;
        self.skipped_symlink += o.skipped_symlink;
        self.skipped_excluded += o.skipped_excluded;
        self.skipped_error += o.skipped_error;
        self.truncated |= o.truncated;
    }
}

/// 把 I/O 錯誤分成：權限不足 / 檔案被鎖 / 其他。
enum Why {
    Denied,
    Locked,
    Other,
}

fn classify(e: &io::Error) -> Why {
    if e.kind() == io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(5) {
        return Why::Denied;
    }
    // Windows：32 = ERROR_SHARING_VIOLATION，33 = ERROR_LOCK_VIOLATION
    if matches!(e.raw_os_error(), Some(32) | Some(33)) {
        return Why::Locked;
    }
    Why::Other
}

fn count_err(c: &mut Counts, e: &io::Error) {
    match classify(e) {
        Why::Denied => c.skipped_denied += 1,
        Why::Locked => c.skipped_locked += 1,
        Why::Other => c.skipped_error += 1,
    }
}

// ---------------------------------------------------------------- 排除清單

/// 排除清單：LingChat 的資料不論在哪都不算、不碰。
#[derive(Clone, Debug, Default)]
pub struct Excluder {
    /// 已正規化的排除目錄（--exclude 傳入）
    dirs: Vec<String>,
}

/// 正規化：小寫、斜線統一、去掉 `\\?\` 前綴與結尾分隔符。
pub fn normalize(p: &Path) -> String {
    let mut s = p.to_string_lossy().replace('/', "\\").to_lowercase();
    if let Some(rest) = s.strip_prefix("\\\\?\\") {
        s = rest.to_string();
    }
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s
}

/// `path` 是否等於 `root` 或在 `root` 底下。
/// 比對「完整路徑 + 分隔符」，所以 `C:\Windows\Temp2` 不會被當成 `C:\Windows\Temp` 的子路徑。
pub fn is_within(path: &str, root: &str) -> bool {
    if path == root {
        return true;
    }
    let mut prefix = root.to_string();
    if !prefix.ends_with('\\') {
        prefix.push('\\');
    }
    path.starts_with(&prefix)
}

impl Excluder {
    /// 排除目錄同時記錄「原樣」與「canonicalize 後」兩種寫法，
    /// 這樣不論比對的是走訪時的原始路徑還是刪除前的 canonical 路徑都會命中。
    pub fn new<I: IntoIterator<Item = PathBuf>>(dirs: I) -> Excluder {
        let mut out: Vec<String> = Vec::new();
        for p in dirs {
            let n = normalize(&p);
            if !n.is_empty() && !out.contains(&n) {
                out.push(n);
            }
            if let Ok(c) = fs::canonicalize(&p) {
                let n = normalize(&c);
                if !n.is_empty() && !out.contains(&n) {
                    out.push(n);
                }
            }
        }
        Excluder { dirs: out }
    }

    /// 內建的名稱規則：就算 --exclude 沒給，LingChat 資料的典型名稱也不碰。
    pub fn name_is_protected(name: &str) -> bool {
        let n = name.to_lowercase();
        n == "game_data" || n.starts_with("vector_index") || n == "game_database.db"
    }

    pub fn is_excluded(&self, path: &Path) -> bool {
        if let Some(name) = path.file_name() {
            if Self::name_is_protected(&name.to_string_lossy()) {
                return true;
            }
        }
        let np = normalize(path);
        self.dirs.iter().any(|d| is_within(&np, d))
    }

    /// 掃描根目錄是否整個落在排除範圍內。
    pub fn root_is_excluded(&self, root: &Path) -> bool {
        let nr = normalize(root);
        self.dirs.iter().any(|d| is_within(&nr, d))
    }
}

// ---------------------------------------------------------------- 連結判斷

/// Windows：有 FILE_ATTRIBUTE_REPARSE_POINT（junction、符號連結、雲端佔位檔等）。
#[cfg(windows)]
pub fn is_reparse(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
pub fn is_reparse(_meta: &fs::Metadata) -> bool {
    false
}

fn is_reparse_dir(meta: &fs::Metadata) -> bool {
    is_reparse(meta)
}

/// 走訪時交給呼叫端的項目。
#[allow(dead_code)] // File 的大小欄位：掃描用，清理時改在刪除當下重新讀
pub enum Visit<'a> {
    /// 一般檔案與它的大小
    File(&'a Path, u64),
    /// 子目錄（不含根目錄本身），先序
    Dir(&'a Path),
}

// ---------------------------------------------------------------- 掃描

/// 掃一整棵目錄樹，只計算大小與數量。
pub fn scan_tree(root: &Path, excl: &Excluder, deadline: Instant) -> Counts {
    walk_tree(root, excl, deadline, |_| {})
}

/// 走訪一整棵目錄樹：計數，並把每個檔案 / 子目錄交給 `visit`。
/// 不跟隨連結、不進入排除目錄；讀不到的項目只計數。
pub fn walk_tree<F: FnMut(Visit)>(root: &Path, excl: &Excluder, deadline: Instant, mut visit: F) -> Counts {
    let mut c = Counts::default();

    if excl.root_is_excluded(root) {
        c.skipped_excluded += 1;
        return c;
    }
    // symlink_metadata 不跟隨連結
    match fs::symlink_metadata(root) {
        Ok(m) => {
            if m.file_type().is_symlink() || (m.is_dir() && is_reparse_dir(&m)) {
                c.skipped_symlink += 1;
                c.root_missing = true;
                return c;
            }
            if !m.is_dir() {
                c.root_missing = true;
                return c;
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            c.root_missing = true;
            return c;
        }
        Err(e) => {
            count_err(&mut c, &e);
            c.root_denied = matches!(classify(&e), Why::Denied);
            return c;
        }
    }

    let mut stack: Vec<(PathBuf, bool)> = vec![(root.to_path_buf(), true)];
    while let Some((dir, is_root)) = stack.pop() {
        if Instant::now() >= deadline {
            c.truncated = true;
            break;
        }
        let rd = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) => {
                if is_root && matches!(classify(&e), Why::Denied) {
                    c.root_denied = true;
                }
                count_err(&mut c, &e);
                continue;
            }
        };
        for entry in rd {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    count_err(&mut c, &e);
                    continue;
                }
            };
            let path = entry.path();
            // DirEntry::metadata 不跟隨符號連結
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(e) => {
                    count_err(&mut c, &e);
                    continue;
                }
            };
            let ft = meta.file_type();
            if ft.is_symlink() {
                c.skipped_symlink += 1;
                continue;
            }
            if ft.is_dir() {
                if is_reparse_dir(&meta) {
                    // Windows junction / 其他 reparse point 目錄
                    c.skipped_symlink += 1;
                    continue;
                }
                if excl.is_excluded(&path) {
                    c.skipped_excluded += 1;
                    continue;
                }
                c.dirs += 1;
                visit(Visit::Dir(&path));
                stack.push((path, false));
            } else if ft.is_file() {
                if excl.is_excluded(&path) {
                    c.skipped_excluded += 1;
                    continue;
                }
                c.files += 1;
                c.bytes += meta.len();
                visit(Visit::File(&path, meta.len()));
            }
            // 其他型別（裝置檔等）一律不管
        }
    }
    c
}

/// 掃單一目錄下檔名符合 `prefix*suffix` 的檔案（不遞迴）。
pub fn scan_files(
    dir: &Path,
    prefix: &str,
    suffix: &str,
    excl: &Excluder,
    deadline: Instant,
) -> Counts {
    walk_files(dir, prefix, suffix, excl, deadline, |_| {})
}

/// 單一目錄下符合檔名規則的檔案，逐一交給 `visit`（不遞迴）。
pub fn walk_files<F: FnMut(Visit)>(
    dir: &Path,
    prefix: &str,
    suffix: &str,
    excl: &Excluder,
    deadline: Instant,
    mut visit: F,
) -> Counts {
    let mut c = Counts::default();
    if excl.root_is_excluded(dir) {
        c.skipped_excluded += 1;
        return c;
    }
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            c.root_missing = true;
            return c;
        }
        Err(e) => {
            c.root_denied = matches!(classify(&e), Why::Denied);
            count_err(&mut c, &e);
            return c;
        }
    };
    for entry in rd {
        if Instant::now() >= deadline {
            c.truncated = true;
            break;
        }
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                count_err(&mut c, &e);
                continue;
            }
        };
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if !(name.starts_with(prefix) && name.ends_with(suffix)) {
            continue;
        }
        match entry.metadata() {
            Ok(m) => {
                let ft = m.file_type();
                if ft.is_symlink() || is_reparse(&m) {
                    c.skipped_symlink += 1;
                } else if ft.is_file() {
                    if excl.is_excluded(&entry.path()) {
                        c.skipped_excluded += 1;
                        continue;
                    }
                    c.files += 1;
                    c.bytes += m.len();
                    visit(Visit::File(&entry.path(), m.len()));
                }
            }
            Err(e) => count_err(&mut c, &e),
        }
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn far() -> Instant {
        Instant::now() + Duration::from_secs(60)
    }

    fn tmp(name: &str) -> PathBuf {
        // 每次用新的唯一目錄；程式碼裡完全沒有刪除呼叫，測試用的假目錄留給 OS 暫存區
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!(
            "pc-cleaner-test-{}-{}-{}",
            name,
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn is_within_blocks_prefix_trap() {
        assert!(is_within("c:\\windows\\temp", "c:\\windows\\temp"));
        assert!(is_within("c:\\windows\\temp\\a\\b", "c:\\windows\\temp"));
        assert!(!is_within("c:\\windows\\temp2", "c:\\windows\\temp"));
        assert!(!is_within("c:\\windows\\temp2\\x", "c:\\windows\\temp"));
        assert!(!is_within("c:\\windows", "c:\\windows\\temp"));
    }

    #[test]
    fn normalize_handles_case_slash_prefix() {
        assert_eq!(normalize(Path::new("C:/Windows/TEMP/")), "c:\\windows\\temp");
        assert_eq!(normalize(Path::new("\\\\?\\C:\\Foo")), "c:\\foo");
    }

    #[test]
    fn counts_files_and_dirs() {
        let root = tmp("count");
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::write(root.join("x.bin"), vec![0u8; 100]).unwrap();
        fs::write(root.join("a/y.bin"), vec![0u8; 50]).unwrap();
        fs::write(root.join("a/b/z.bin"), vec![0u8; 25]).unwrap();
        let c = scan_tree(&root, &Excluder::default(), far());
        assert_eq!(c.files, 3);
        assert_eq!(c.bytes, 175);
        assert_eq!(c.dirs, 2);
        assert_eq!(c.skipped_total(), 0);
    }

    #[test]
    fn missing_root_is_flagged() {
        let c = scan_tree(Path::new("/definitely/not/here/xyz"), &Excluder::default(), far());
        assert!(c.root_missing);
        assert_eq!(c.files, 0);
    }

    #[test]
    fn protected_names_are_skipped() {
        let root = tmp("protected");
        fs::create_dir_all(root.join("game_data/notes")).unwrap();
        fs::create_dir_all(root.join("vector_index/notes")).unwrap();
        fs::write(root.join("game_data/notes/a.json"), vec![0u8; 500]).unwrap();
        fs::write(root.join("vector_index/notes/a.db"), vec![0u8; 500]).unwrap();
        fs::write(root.join("game_database.db"), vec![0u8; 500]).unwrap();
        fs::write(root.join("ok.tmp"), vec![0u8; 7]).unwrap();
        let c = scan_tree(&root, &Excluder::default(), far());
        assert_eq!(c.files, 1);
        assert_eq!(c.bytes, 7);
        assert_eq!(c.skipped_excluded, 3);
    }

    #[test]
    fn explicit_exclude_dir_is_skipped() {
        let root = tmp("excl");
        fs::create_dir_all(root.join("lingchat/data")).unwrap();
        fs::write(root.join("lingchat/data/secret.txt"), vec![0u8; 999]).unwrap();
        fs::write(root.join("junk.tmp"), vec![0u8; 3]).unwrap();
        let ex = Excluder::new([root.join("lingchat")]);
        let c = scan_tree(&root, &ex, far());
        assert_eq!(c.files, 1);
        assert_eq!(c.bytes, 3);
        assert_eq!(c.skipped_excluded, 1);
        // 掃描根本身在排除範圍內 → 整個略過
        let c2 = scan_tree(&root.join("lingchat/data"), &ex, far());
        assert_eq!(c2.files, 0);
        assert_eq!(c2.skipped_excluded, 1);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_not_followed() {
        use std::os::unix::fs::symlink;
        let outside = tmp("outside");
        fs::write(outside.join("big.bin"), vec![0u8; 10_000]).unwrap();
        let root = tmp("links");
        fs::write(root.join("a.bin"), vec![0u8; 10]).unwrap();
        symlink(&outside, root.join("link_dir")).unwrap();
        symlink(outside.join("big.bin"), root.join("link_file")).unwrap();
        let c = scan_tree(&root, &Excluder::default(), far());
        assert_eq!(c.files, 1);
        assert_eq!(c.bytes, 10);
        assert_eq!(c.skipped_symlink, 2);
        // 掃描根本身是連結 → 不進去
        let c2 = scan_tree(&root.join("link_dir"), &Excluder::default(), far());
        assert_eq!(c2.files, 0);
        assert_eq!(c2.skipped_symlink, 1);
    }

    #[cfg(unix)]
    #[test]
    fn permission_denied_is_counted_not_fatal() {
        use std::os::unix::fs::PermissionsExt;
        // root 帳號不受權限限制，這個測試沒意義，直接略過
        if unsafe_is_root() {
            return;
        }
        let root = tmp("denied");
        fs::create_dir_all(root.join("locked")).unwrap();
        fs::write(root.join("locked/x"), vec![0u8; 5]).unwrap();
        fs::write(root.join("ok"), vec![0u8; 2]).unwrap();
        fs::set_permissions(root.join("locked"), fs::Permissions::from_mode(0o000)).unwrap();
        let c = scan_tree(&root, &Excluder::default(), far());
        fs::set_permissions(root.join("locked"), fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(c.files, 1);
        assert_eq!(c.skipped_denied, 1);
    }

    #[cfg(unix)]
    fn unsafe_is_root() -> bool {
        std::env::var("USER").map(|u| u == "root").unwrap_or(false)
            || std::fs::read_to_string("/proc/self/status")
                .map(|s| s.lines().any(|l| l.starts_with("Uid:\t0\t")))
                .unwrap_or(false)
    }

    #[test]
    fn scan_files_matches_only_prefix_suffix() {
        let dir = tmp("thumbs");
        fs::write(dir.join("thumbcache_256.db"), vec![0u8; 40]).unwrap();
        fs::write(dir.join("thumbcache_idx.db"), vec![0u8; 10]).unwrap();
        fs::write(dir.join("iconcache_256.db"), vec![0u8; 999]).unwrap();
        fs::write(dir.join("thumbcache_x.txt"), vec![0u8; 999]).unwrap();
        let c = scan_files(&dir, "thumbcache_", ".db", &Excluder::default(), far());
        assert_eq!(c.files, 2);
        assert_eq!(c.bytes, 50);
    }

    #[test]
    fn deadline_truncates() {
        let root = tmp("deadline");
        fs::write(root.join("a"), b"x").unwrap();
        let c = scan_tree(&root, &Excluder::default(), Instant::now());
        assert!(c.truncated);
    }
}
