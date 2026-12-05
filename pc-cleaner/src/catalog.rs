//! 硬編碼白名單（規格 §6）。這個檔案是「能掃哪些地方」的唯一來源。
//!
//! 規則：
//! - 路徑只能從這裡產生；命令列不接受任意掃描路徑。
//! - 這一版只讀取（掃描），整個程式沒有任何刪除程式碼。
//! - 瀏覽器只列出 Cache 類子目錄，Cookie / Login Data / History 等不在名單內。

use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;

/// 一個類別怎麼找到它的掃描目標。
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    UserTemp,
    WinTemp,
    ThumbCache,
    WuDownload,
    RecycleBin,
    /// Chrome / Edge：`User Data` 目錄（相對 LOCALAPPDATA）
    Chromium(&'static [&'static str]),
    /// Firefox：`Profiles` 目錄（相對 LOCALAPPDATA）
    Firefox(&'static [&'static str]),
}

#[derive(Clone, Copy, Debug)]
pub struct Category {
    pub id: &'static str,
    pub label: &'static str,
    pub label_zh: &'static str,
    pub kind: Kind,
    /// 系統位置：讀不到時要標 need_admin
    pub system: bool,
    /// 對應的瀏覽器行程代號（chrome / edge / firefox），非瀏覽器為 None
    pub browser: Option<&'static str>,
}

/// Chrome / Edge 每個 Profile 底下允許掃描的快取子目錄（每項是路徑分段）。
pub const CHROMIUM_CACHE_DIRS: &[&[&str]] = &[
    &["Cache"],
    &["Code Cache"],
    &["GPUCache"],
    &["ShaderCache"],
    &["GrShaderCache"],
    &["Service Worker", "CacheStorage"],
];

/// Firefox 每個 profile 底下允許掃描的快取子目錄。
pub const FIREFOX_CACHE_DIRS: &[&[&str]] = &[&["cache2"], &["startupCache"]];

pub const CATEGORIES: &[Category] = &[
    Category {
        id: "user_temp",
        label: "User temp (%TEMP%)",
        label_zh: "使用者暫存",
        kind: Kind::UserTemp,
        system: false,
        browser: None,
    },
    Category {
        id: "win_temp",
        label: "Windows temp (C:\\Windows\\Temp)",
        label_zh: "Windows 暫存",
        kind: Kind::WinTemp,
        system: true,
        browser: None,
    },
    Category {
        id: "thumb_cache",
        label: "Explorer thumbnail cache",
        label_zh: "縮圖快取",
        kind: Kind::ThumbCache,
        system: false,
        browser: None,
    },
    Category {
        id: "wu_download",
        label: "Windows Update download temp",
        label_zh: "Windows Update 下載暫存",
        kind: Kind::WuDownload,
        system: true,
        browser: None,
    },
    Category {
        id: "recycle_bin",
        label: "Recycle Bin (current user)",
        label_zh: "資源回收筒",
        kind: Kind::RecycleBin,
        system: false,
        browser: None,
    },
    Category {
        id: "chrome_cache",
        label: "Chrome cache",
        label_zh: "Chrome 快取",
        kind: Kind::Chromium(&["Google", "Chrome", "User Data"]),
        system: false,
        browser: Some("chrome"),
    },
    Category {
        id: "edge_cache",
        label: "Edge cache",
        label_zh: "Edge 快取",
        kind: Kind::Chromium(&["Microsoft", "Edge", "User Data"]),
        system: false,
        browser: Some("edge"),
    },
    Category {
        id: "firefox_cache",
        label: "Firefox cache",
        label_zh: "Firefox 快取",
        kind: Kind::Firefox(&["Mozilla", "Firefox", "Profiles"]),
        system: false,
        browser: Some("firefox"),
    },
];

pub fn find(id: &str) -> Option<&'static Category> {
    CATEGORIES.iter().find(|c| c.id == id)
}

/// 一個實際要掃的目標。
#[derive(Clone, Debug)]
pub enum Target {
    /// 整棵目錄樹（只算內容，不跟隨連結）
    Tree(PathBuf),
    /// 單一目錄下符合檔名規則的檔案（不遞迴）
    Files {
        dir: PathBuf,
        prefix: &'static str,
        suffix: &'static str,
    },
    /// 資源回收筒：只呼叫查詢 API（唯讀）
    RecycleBin,
}

/// 環境變數的快照；測試時可以換成假的目錄。
#[derive(Clone, Debug)]
pub struct Roots {
    pub temp: Option<PathBuf>,
    pub local_app_data: Option<PathBuf>,
    pub system_root: PathBuf,
}

impl Roots {
    pub fn from_env() -> Roots {
        let env = |k: &str| std::env::var_os(k).filter(|v: &OsString| !v.is_empty());
        let local_app_data = env("LOCALAPPDATA").map(PathBuf::from);
        let temp = env("TEMP")
            .or_else(|| env("TMP"))
            .map(PathBuf::from)
            .or_else(|| local_app_data.as_ref().map(|p| p.join("Temp")));
        let system_root = env("SystemRoot")
            .or_else(|| env("windir"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
        Roots {
            temp,
            local_app_data,
            system_root,
        }
    }
}

fn join_all(base: &PathBuf, parts: &[&str]) -> PathBuf {
    let mut p = base.clone();
    for s in parts {
        p.push(s);
    }
    p
}

/// 子目錄名稱列表（只列目錄；讀不到就當空）。
fn child_dirs(dir: &PathBuf) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            // DirEntry::file_type 不跟隨符號連結；連結不當成 Profile。
            if let Ok(ft) = e.file_type() {
                if ft.is_dir() && !ft.is_symlink() {
                    out.push((e.file_name().to_string_lossy().into_owned(), e.path()));
                }
            }
        }
    }
    out.sort();
    out
}

/// 展開某個類別的掃描目標。
pub fn targets(cat: &Category, roots: &Roots) -> Vec<Target> {
    match cat.kind {
        Kind::UserTemp => roots.temp.iter().cloned().map(Target::Tree).collect(),
        Kind::WinTemp => vec![Target::Tree(roots.system_root.join("Temp"))],
        Kind::WuDownload => vec![Target::Tree(
            roots.system_root.join("SoftwareDistribution").join("Download"),
        )],
        Kind::ThumbCache => roots
            .local_app_data
            .iter()
            .map(|l| Target::Files {
                dir: join_all(l, &["Microsoft", "Windows", "Explorer"]),
                prefix: "thumbcache_",
                suffix: ".db",
            })
            .collect(),
        Kind::RecycleBin => vec![Target::RecycleBin],
        Kind::Chromium(base) => {
            let Some(l) = roots.local_app_data.as_ref() else {
                return Vec::new();
            };
            let user_data = join_all(l, base);
            let mut out = Vec::new();
            for (name, dir) in child_dirs(&user_data) {
                // 只認 Default / Profile N；其他（System Profile、Crashpad…）不碰
                if name == "Default" || name.starts_with("Profile ") {
                    for sub in CHROMIUM_CACHE_DIRS {
                        out.push(Target::Tree(join_all(&dir, sub)));
                    }
                }
            }
            out
        }
        Kind::Firefox(base) => {
            let Some(l) = roots.local_app_data.as_ref() else {
                return Vec::new();
            };
            let profiles = join_all(l, base);
            let mut out = Vec::new();
            for (_name, dir) in child_dirs(&profiles) {
                for sub in FIREFOX_CACHE_DIRS {
                    out.push(Target::Tree(join_all(&dir, sub)));
                }
            }
            out
        }
    }
}
