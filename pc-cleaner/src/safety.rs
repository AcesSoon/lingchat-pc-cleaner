//! 刪除前的最後一道檢查。每個檔案在真正刪除的那一刻都要重新通過這裡。
//!
//! 檢查順序（任何一步失敗就不刪）：
//! 1. symlink_metadata：必須存在、必須是一般檔案（或目錄），不是符號連結、不是 reparse point
//! 2. 相對於白名單根的每一段路徑都不能是受保護名稱（game_data / vector_index* / game_database.db），
//!    也不能有 `..` 之類的非一般分段
//! 3. canonicalize 之後仍在白名單根（同樣 canonicalize 過）底下，且不是根本身
//! 4. 原始路徑與 canonical 路徑都不在排除目錄內
//!
//! 刪除時用的是第 3 步得到的 canonical 路徑，也就是「剛剛驗證過的那一個」。

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::scan::{is_reparse, is_within, normalize, Excluder};

#[derive(Debug)]
pub enum Reject {
    Missing,
    WrongType,
    Link,
    OutsideRoot,
    IsRoot,
    Excluded,
    Io(io::Error),
}

impl Reject {
    pub fn code(&self) -> &'static str {
        match self {
            Reject::Missing => "missing",
            Reject::WrongType => "wrong_type",
            Reject::Link => "link_or_reparse",
            Reject::OutsideRoot => "outside_root",
            Reject::IsRoot => "is_root",
            Reject::Excluded => "excluded",
            Reject::Io(_) => "io_error",
        }
    }
}

/// 白名單根目錄：canonicalize 過、確認是目錄而且本身不是連結。
#[derive(Clone, Debug)]
pub struct Root {
    pub raw: PathBuf,
    pub canon: PathBuf,
    pub norm: String,
}

impl Root {
    pub fn open(raw: &Path) -> Result<Root, Reject> {
        let meta = fs::symlink_metadata(raw).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                Reject::Missing
            } else {
                Reject::Io(e)
            }
        })?;
        if meta.file_type().is_symlink() || is_reparse(&meta) {
            return Err(Reject::Link);
        }
        if !meta.is_dir() {
            return Err(Reject::WrongType);
        }
        let canon = fs::canonicalize(raw).map_err(Reject::Io)?;
        let norm = normalize(&canon);
        Ok(Root {
            raw: raw.to_path_buf(),
            canon,
            norm,
        })
    }
}

fn check_relative_components(path: &Path, root: &Root) -> Result<(), Reject> {
    let rel = path.strip_prefix(&root.raw).map_err(|_| Reject::OutsideRoot)?;
    let mut any = false;
    for comp in rel.components() {
        match comp {
            Component::Normal(name) => {
                any = true;
                if Excluder::name_is_protected(&name.to_string_lossy()) {
                    return Err(Reject::Excluded);
                }
            }
            _ => return Err(Reject::OutsideRoot),
        }
    }
    if !any {
        return Err(Reject::IsRoot);
    }
    Ok(())
}

fn check_common(path: &Path, root: &Root, excl: &Excluder, want_dir: bool) -> Result<(PathBuf, u64), Reject> {
    let meta = fs::symlink_metadata(path).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            Reject::Missing
        } else {
            Reject::Io(e)
        }
    })?;
    if meta.file_type().is_symlink() || is_reparse(&meta) {
        return Err(Reject::Link);
    }
    if want_dir && !meta.is_dir() || !want_dir && !meta.is_file() {
        return Err(Reject::WrongType);
    }
    check_relative_components(path, root)?;
    let canon = fs::canonicalize(path).map_err(Reject::Io)?;
    let n = normalize(&canon);
    if n == root.norm {
        return Err(Reject::IsRoot);
    }
    if !is_within(&n, &root.norm) {
        return Err(Reject::OutsideRoot);
    }
    if excl.is_excluded(path) || excl.is_excluded(&canon) {
        return Err(Reject::Excluded);
    }
    Ok((canon, meta.len()))
}

/// 檔案刪除前檢查。成功回傳 (要刪的 canonical 路徑, 大小)。
pub fn check_file(path: &Path, root: &Root, excl: &Excluder) -> Result<(PathBuf, u64), Reject> {
    check_common(path, root, excl, false)
}

/// 空目錄移除前檢查（只會用 remove_dir，非空目錄本來就刪不掉）。
pub fn check_dir(path: &Path, root: &Root, excl: &Excluder) -> Result<PathBuf, Reject> {
    check_common(path, root, excl, true).map(|(p, _)| p)
}

/// 白名單根的「形狀」檢查：就算環境變數被改成奇怪的值（例如 TEMP=C:\），
/// canonical 根目錄也必須長得像這個類別該有的樣子，否則整類拒絕。
pub fn root_shape_ok(category_id: &str, norm: &str) -> bool {
    let parts: Vec<&str> = norm.split('\\').filter(|s| !s.is_empty()).collect();
    if parts.len() < 3 {
        return false;
    }
    let last = parts[parts.len() - 1];
    let prev = parts[parts.len() - 2];
    let is_temp = |s: &str| s == "temp" || s == "tmp";
    match category_id {
        "user_temp" => {
            is_temp(last) || (is_temp(prev) && !last.is_empty() && last.chars().all(|c| c.is_ascii_digit()))
        }
        "win_temp" => norm.ends_with("\\windows\\temp"),
        "wu_download" => norm.ends_with("\\softwaredistribution\\download"),
        "thumb_cache" => norm.ends_with("\\microsoft\\windows\\explorer"),
        "chrome_cache" | "edge_cache" => {
            norm.contains("\\user data\\")
                && ["\\cache", "\\code cache", "\\gpucache", "\\shadercache", "\\grshadercache", "\\service worker\\cachestorage"]
                    .iter()
                    .any(|s| norm.ends_with(s))
        }
        "firefox_cache" => {
            norm.contains("\\profiles\\") && (norm.ends_with("\\cache2") || norm.ends_with("\\startupcache"))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tmp(name: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let p = std::env::temp_dir().join(format!("pc-cleaner-safety-{}-{}-{}", name, std::process::id(), nanos));
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn file_inside_root_passes() {
        let r = tmp("ok").join("Temp");
        fs::create_dir_all(r.join("sub")).unwrap();
        fs::write(r.join("sub/a.tmp"), b"12345").unwrap();
        let root = Root::open(&r).unwrap();
        let (canon, len) = check_file(&r.join("sub/a.tmp"), &root, &Excluder::default()).unwrap();
        assert_eq!(len, 5);
        assert!(canon.ends_with("sub/a.tmp"));
    }

    #[test]
    fn root_itself_and_parent_escape_rejected() {
        let base = tmp("escape");
        let r = base.join("Temp");
        fs::create_dir_all(&r).unwrap();
        fs::write(base.join("outside.txt"), b"x").unwrap();
        let root = Root::open(&r).unwrap();
        assert!(matches!(check_dir(&r, &root, &Excluder::default()), Err(Reject::IsRoot)));
        let sneaky = r.join("..").join("outside.txt");
        assert!(matches!(check_file(&sneaky, &root, &Excluder::default()), Err(Reject::OutsideRoot)));
        // 完全不在根底下
        assert!(matches!(check_file(&base.join("outside.txt"), &root, &Excluder::default()), Err(Reject::OutsideRoot)));
    }

    #[test]
    fn protected_names_and_exclude_dirs_rejected() {
        let r = tmp("prot").join("Temp");
        fs::create_dir_all(r.join("game_data/notes")).unwrap();
        fs::create_dir_all(r.join("LingChat/data")).unwrap();
        fs::write(r.join("game_data/notes/a.json"), b"x").unwrap();
        fs::write(r.join("game_database.db"), b"x").unwrap();
        fs::write(r.join("vector_index.db"), b"x").unwrap();
        fs::write(r.join("LingChat/data/b.txt"), b"x").unwrap();
        let root = Root::open(&r).unwrap();
        let ex = Excluder::new([r.join("LingChat")]);
        for p in ["game_data/notes/a.json", "game_database.db", "vector_index.db", "LingChat/data/b.txt"] {
            assert!(matches!(check_file(&r.join(p), &root, &ex), Err(Reject::Excluded)), "{p}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_rejected_even_inside_root() {
        use std::os::unix::fs::symlink;
        let base = tmp("links");
        let outside = base.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("precious.txt"), b"keep me").unwrap();
        let r = base.join("Temp");
        fs::create_dir_all(&r).unwrap();
        symlink(&outside, r.join("dirlink")).unwrap();
        symlink(outside.join("precious.txt"), r.join("filelink")).unwrap();
        let root = Root::open(&r).unwrap();
        let ex = Excluder::default();
        // 連結本身：拒絕
        assert!(matches!(check_file(&r.join("filelink"), &root, &ex), Err(Reject::Link)));
        assert!(matches!(check_dir(&r.join("dirlink"), &root, &ex), Err(Reject::Link)));
        // 經由目錄連結走到外面的檔案：canonical 不在根底下 → 拒絕
        assert!(matches!(check_file(&r.join("dirlink/precious.txt"), &root, &ex), Err(Reject::OutsideRoot)));
        // 根目錄本身是連結：拒絕
        assert!(matches!(Root::open(&r.join("dirlink")), Err(Reject::Link)));
    }

    #[test]
    fn wrong_type_and_missing() {
        let r = tmp("types").join("Temp");
        fs::create_dir_all(r.join("d")).unwrap();
        fs::write(r.join("f"), b"x").unwrap();
        let root = Root::open(&r).unwrap();
        let ex = Excluder::default();
        assert!(matches!(check_file(&r.join("d"), &root, &ex), Err(Reject::WrongType)));
        assert!(matches!(check_dir(&r.join("f"), &root, &ex), Err(Reject::WrongType)));
        assert!(matches!(check_file(&r.join("nope"), &root, &ex), Err(Reject::Missing)));
        assert!(matches!(Root::open(&r.join("nope")), Err(Reject::Missing)));
    }

    #[test]
    fn root_shapes() {
        assert!(root_shape_ok("user_temp", "c:\\users\\x\\appdata\\local\\temp"));
        assert!(root_shape_ok("user_temp", "c:\\users\\x\\appdata\\local\\temp\\2"));
        assert!(!root_shape_ok("user_temp", "c:\\"));
        assert!(!root_shape_ok("user_temp", "c:\\temp"), "too shallow");
        assert!(!root_shape_ok("user_temp", "c:\\users\\x\\documents"));
        assert!(root_shape_ok("win_temp", "c:\\windows\\temp"));
        assert!(!root_shape_ok("win_temp", "c:\\windows\\temp2"));
        assert!(!root_shape_ok("win_temp", "c:\\windows"));
        assert!(root_shape_ok("wu_download", "c:\\windows\\softwaredistribution\\download"));
        assert!(root_shape_ok("thumb_cache", "c:\\users\\x\\appdata\\local\\microsoft\\windows\\explorer"));
        assert!(root_shape_ok("chrome_cache", "c:\\users\\x\\appdata\\local\\google\\chrome\\user data\\default\\cache"));
        assert!(root_shape_ok("edge_cache", "c:\\u\\x\\microsoft\\edge\\user data\\profile 1\\service worker\\cachestorage"));
        assert!(!root_shape_ok("chrome_cache", "c:\\users\\x\\appdata\\local\\google\\chrome\\user data\\default"));
        assert!(!root_shape_ok("chrome_cache", "c:\\users\\x\\user data\\default\\cookies"));
        assert!(root_shape_ok("firefox_cache", "c:\\u\\x\\mozilla\\firefox\\profiles\\abc.default\\cache2"));
        assert!(!root_shape_ok("firefox_cache", "c:\\u\\x\\mozilla\\firefox\\profiles\\abc.default"));
        assert!(!root_shape_ok("recycle_bin", "c:\\$recycle.bin\\s-1-5"));
    }
}
