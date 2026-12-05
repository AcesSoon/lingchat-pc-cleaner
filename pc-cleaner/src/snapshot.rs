//! 掃描快照：scan 寫、clean 讀。clean 只拿它來「把關」（有沒有掃過、多久以前、掃了哪些類別），
//! 要刪的路徑一律在 clean 當下由白名單重新產生，絕不從快照檔讀路徑來刪。

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// 白名單版本。白名單內容一改就要 +1，舊掃描自動作廢。
pub const WHITELIST_VERSION: u32 = 1;
/// 掃描結果有效時間（規格 §3：30 分鐘）。
pub const MAX_AGE_SECS: u64 = 30 * 60;
/// 容許的時鐘誤差（快照時間比現在晚超過這麼多就拒絕）。
pub const MAX_FUTURE_SKEW_SECS: u64 = 5 * 60;

#[derive(Debug, Deserialize)]
pub struct SnapCategory {
    pub id: String,
    /// 目前只記錄、不判斷（保留給之後用）
    #[allow(dead_code)]
    #[serde(default)]
    pub status: String,
}

#[derive(Debug, Deserialize)]
pub struct Snapshot {
    pub scan_id: String,
    #[serde(default)]
    pub scanned_at_unix: Option<u64>,
    #[serde(default)]
    pub whitelist_version: Option<u32>,
    #[serde(default)]
    pub excluded_dirs: Vec<String>,
    #[serde(default)]
    pub categories: Vec<SnapCategory>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct SnapError {
    pub code: &'static str,
    pub message: String,
}

fn err(code: &'static str, message: impl Into<String>) -> SnapError {
    SnapError {
        code,
        message: message.into(),
    }
}

/// scan_id 格式：`YYYYMMDDTHHMMSSZ-xxxxxxxx`（共 25 字元）。
/// 嚴格檢查格式，順便杜絕 `..\` 之類的路徑穿越。
pub fn valid_scan_id(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 25 {
        return false;
    }
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(|c| c.is_ascii_digit());
    digits(0..8)
        && b[8] == b'T'
        && digits(9..15)
        && b[15] == b'Z'
        && b[16] == b'-'
        && b[17..25].iter().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
}

pub fn snapshot_path(logs_dir: &Path, scan_id: &str) -> PathBuf {
    logs_dir.join(format!("scan-{}.json", scan_id))
}

/// 讀並驗證快照。`now` 是 unix 秒。
pub fn load(logs_dir: &Path, scan_id: &str, now: u64) -> Result<Snapshot, SnapError> {
    if !valid_scan_id(scan_id) {
        return Err(err("bad_scan_id", "scan_id format is invalid"));
    }
    let path = snapshot_path(logs_dir, scan_id);
    let text = std::fs::read_to_string(&path).map_err(|_| {
        err(
            "scan_not_found",
            "no saved scan with this scan_id (run `scan` again; scans run with --no-log cannot be used)",
        )
    })?;
    let snap: Snapshot =
        serde_json::from_str(&text).map_err(|_| err("scan_unreadable", "saved scan file is not valid JSON"))?;
    check(&snap, scan_id, now)?;
    Ok(snap)
}

pub fn check(snap: &Snapshot, scan_id: &str, now: u64) -> Result<(), SnapError> {
    if snap.scan_id != scan_id {
        return Err(err("scan_id_mismatch", "saved scan does not match scan_id"));
    }
    let (Some(at), Some(ver)) = (snap.scanned_at_unix, snap.whitelist_version) else {
        return Err(err("scan_from_older_version", "this scan was made by an older pc-cleaner; scan again"));
    };
    if ver != WHITELIST_VERSION {
        return Err(err("whitelist_changed", "the whitelist changed since this scan; scan again"));
    }
    if at > now + MAX_FUTURE_SKEW_SECS {
        return Err(err("scan_in_future", "scan time is in the future; check the system clock and scan again"));
    }
    if now.saturating_sub(at) > MAX_AGE_SECS {
        return Err(err("scan_expired", "this scan is older than 30 minutes; scan again"));
    }
    Ok(())
}

/// 要清的類別必須都在這次掃描裡出現過。
pub fn require_categories(snap: &Snapshot, wanted: &[String]) -> Result<(), SnapError> {
    for id in wanted {
        if !snap.categories.iter().any(|c| &c.id == id) {
            return Err(err(
                "category_not_in_scan",
                format!("category {} was not part of this scan; scan it first", id),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(at: Option<u64>, ver: Option<u32>) -> Snapshot {
        Snapshot {
            scan_id: "20261205T042933Z-0f30de41".into(),
            scanned_at_unix: at,
            whitelist_version: ver,
            excluded_dirs: vec![],
            categories: vec![SnapCategory { id: "user_temp".into(), status: "ok".into() }],
        }
    }
    const ID: &str = "20261205T042933Z-0f30de41";

    #[test]
    fn scan_id_format() {
        assert!(valid_scan_id(ID));
        assert!(!valid_scan_id("20261205T042933Z-0F30DE41"), "uppercase hex not produced by us");
        assert!(!valid_scan_id("..\\..\\windows\\system32\\x"));
        assert!(!valid_scan_id("20261205T042933Z-0f30de4"));
        assert!(!valid_scan_id("20261205T042933Z-0f30de41/"));
        assert!(!valid_scan_id(""));
    }

    #[test]
    fn expiry_and_versions() {
        let now = 1_000_000;
        assert!(check(&snap(Some(now - 60), Some(WHITELIST_VERSION)), ID, now).is_ok());
        assert!(check(&snap(Some(now - MAX_AGE_SECS), Some(WHITELIST_VERSION)), ID, now).is_ok());
        assert_eq!(check(&snap(Some(now - MAX_AGE_SECS - 1), Some(WHITELIST_VERSION)), ID, now).unwrap_err().code, "scan_expired");
        assert_eq!(check(&snap(Some(now + 3600), Some(WHITELIST_VERSION)), ID, now).unwrap_err().code, "scan_in_future");
        assert_eq!(check(&snap(None, None), ID, now).unwrap_err().code, "scan_from_older_version");
        assert_eq!(check(&snap(Some(now), Some(WHITELIST_VERSION + 1)), ID, now).unwrap_err().code, "whitelist_changed");
        assert_eq!(check(&snap(Some(now), Some(WHITELIST_VERSION)), "20261205T042933Z-00000000", now).unwrap_err().code, "scan_id_mismatch");
    }

    #[test]
    fn categories_must_be_in_scan() {
        let s = snap(Some(1), Some(WHITELIST_VERSION));
        assert!(require_categories(&s, &["user_temp".into()]).is_ok());
        assert_eq!(require_categories(&s, &["chrome_cache".into()]).unwrap_err().code, "category_not_in_scan");
    }

    #[test]
    fn load_rejects_bad_id_and_missing_file() {
        let dir = std::env::temp_dir();
        assert_eq!(load(&dir, "../../etc/passwd", 0).unwrap_err().code, "bad_scan_id");
        assert_eq!(load(&dir.join("pc-cleaner-no-such-dir"), ID, 0).unwrap_err().code, "scan_not_found");
    }
}
