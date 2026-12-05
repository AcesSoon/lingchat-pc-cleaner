//! 報告結構、JSON 輸出（純 ASCII）、人類可讀摘要。

use serde::Serialize;

#[derive(Serialize, Debug, Clone)]
pub struct Skipped {
    pub total: u64,
    pub denied: u64,
    pub locked: u64,
    pub symlink: u64,
    pub excluded: u64,
    pub error: u64,
}

#[derive(Serialize, Debug, Clone)]
pub struct TargetReport {
    pub path: String,
    pub bytes: u64,
    pub files: u64,
    pub skipped_count: u64,
    pub status: String,
}

#[derive(Serialize, Debug, Clone)]
pub struct CategoryReport {
    pub id: String,
    pub label: String,
    #[serde(skip)]
    pub label_zh: String,
    /// ok | partial | need_admin | denied | not_found | excluded | timeout | unavailable
    pub status: String,
    pub paths: Vec<String>,
    pub bytes: u64,
    pub files: u64,
    pub dirs: u64,
    pub skipped_count: u64,
    pub skipped: Skipped,
    pub need_admin: bool,
    pub browser_running: bool,
    pub truncated: bool,
    pub note: Option<String>,
    pub targets: Vec<TargetReport>,
}

#[derive(Serialize, Debug, Clone)]
pub struct ScanReport {
    pub ok: bool,
    pub tool: String,
    pub version: String,
    /// 固定是 "scan"（掃描本身永遠只讀）
    pub mode: String,
    pub scan_id: String,
    pub scanned_at_utc: String,
    pub scanned_at_unix: u64,
    /// 白名單版本；clean 會檢查跟自己的一樣才肯動
    pub whitelist_version: u32,
    pub elapsed_ms: u64,
    pub browsers_running: Vec<String>,
    pub excluded_dirs: Vec<String>,
    pub total_bytes: u64,
    pub total_files: u64,
    pub any_need_admin: bool,
    pub warnings: Vec<String>,
    pub log_path: Option<String>,
    pub categories: Vec<CategoryReport>,
    pub summary: String,
}

pub fn human_bytes(b: u64) -> String {
    const KB: f64 = 1024.0;
    let f = b as f64;
    if f >= KB * KB * KB {
        format!("{:.2} GB", f / (KB * KB * KB))
    } else if f >= KB * KB {
        format!("{:.1} MB", f / (KB * KB))
    } else if f >= KB {
        format!("{:.0} KB", f / KB)
    } else {
        format!("{} B", b)
    }
}

/// 序列化成 JSON，並把所有非 ASCII 字元轉成 \uXXXX。
/// 這樣不論宿主用 UTF-8 還是 GBK 解碼命令輸出，JSON 都不會被弄壞（路徑可能含中文使用者名稱）。
pub fn to_ascii_json<T: Serialize>(report: &T, pretty: bool) -> String {
    let raw = if pretty {
        serde_json::to_string_pretty(report)
    } else {
        serde_json::to_string(report)
    }
    .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialize failed: {}\"}}", e));
    escape_non_ascii(&raw)
}

pub fn escape_non_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_ascii() {
            out.push(ch);
        } else {
            let mut buf = [0u16; 2];
            for unit in ch.encode_utf16(&mut buf) {
                out.push_str(&format!("\\u{:04x}", unit));
            }
        }
    }
    out
}

fn status_note_en(c: &CategoryReport) -> String {
    let mut parts: Vec<String> = Vec::new();
    match c.status.as_str() {
        "need_admin" => parts.push("needs administrator rights; not scanned".into()),
        "denied" => parts.push("access denied".into()),
        "not_found" => parts.push("not found / not installed".into()),
        "excluded" => parts.push("excluded (LingChat data)".into()),
        "timeout" => parts.push("scan stopped at time limit; size is a lower bound".into()),
        "unavailable" => parts.push("unavailable".into()),
        _ => {}
    }
    if c.need_admin && c.status != "need_admin" {
        parts.push("some items need administrator rights".into());
    }
    if c.browser_running {
        parts.push("browser is running: close it before cleaning; numbers may be incomplete".into());
    }
    if c.skipped_count > 0 {
        parts.push(format!("{} items skipped", c.skipped_count));
    }
    if let Some(n) = &c.note {
        parts.push(n.clone());
    }
    parts.join("; ")
}

fn status_note_zh(c: &CategoryReport) -> String {
    let mut parts: Vec<String> = Vec::new();
    match c.status.as_str() {
        "need_admin" => parts.push("需要管理員權限，沒掃到".into()),
        "denied" => parts.push("存取被拒".into()),
        "not_found" => parts.push("找不到（可能沒安裝）".into()),
        "excluded" => parts.push("已排除（LingChat 資料）".into()),
        "timeout" => parts.push("掃描到時間上限就停了，數字偏小".into()),
        "unavailable" => parts.push("目前無法查詢".into()),
        _ => {}
    }
    if c.need_admin && c.status != "need_admin" {
        parts.push("部分項目需要管理員權限".into());
    }
    if c.browser_running {
        parts.push("瀏覽器還開著，清理前請先關閉，數字可能不完整".into());
    }
    if c.skipped_count > 0 {
        parts.push(format!("略過 {} 個項目", c.skipped_count));
    }
    parts.join("；")
}

/// 英文（純 ASCII）摘要，放進 JSON 的 summary 欄位。
pub fn summary_en(r: &ScanReport) -> String {
    let mut s = String::new();
    s.push_str(&format!(
        "Scan only, nothing was deleted. scan_id={}. Total reclaimable-looking size: {} in {} files.\n",
        r.scan_id,
        human_bytes(r.total_bytes),
        r.total_files
    ));
    for c in &r.categories {
        let note = status_note_en(c);
        s.push_str(&format!(
            "- {}: {} ({} files) [{}]{}\n",
            c.label,
            human_bytes(c.bytes),
            c.files,
            c.status,
            if note.is_empty() { String::new() } else { format!(" - {}", note) }
        ));
    }
    if !r.browsers_running.is_empty() {
        s.push_str(&format!(
            "Running browsers: {}. Close them before cleaning their caches.\n",
            r.browsers_running.join(", ")
        ));
    }
    s
}

/// 中文摘要，給直接在終端機執行時看。
pub fn summary_zh(r: &ScanReport) -> String {
    let mut s = String::new();
    s.push_str(&format!(
        "pc-cleaner 掃描完成（掃描只讀，沒有刪除任何東西）\nscan_id: {}\n合計：{}（{} 個檔案）\n\n",
        r.scan_id,
        human_bytes(r.total_bytes),
        r.total_files
    ));
    for c in &r.categories {
        let note = status_note_zh(c);
        s.push_str(&format!(
            "- {}：{}（{} 個檔案）[{}]{}\n",
            c.label_zh,
            human_bytes(c.bytes),
            c.files,
            c.status,
            if note.is_empty() { String::new() } else { format!(" — {}", note) }
        ));
    }
    if !r.browsers_running.is_empty() {
        s.push_str(&format!(
            "\n偵測到瀏覽器正在執行：{}。之後要清快取前請先關掉。\n",
            r.browsers_running.join("、")
        ));
    }
    if let Some(p) = &r.log_path {
        s.push_str(&format!("\n紀錄：{}\n", p));
    }
    for w in &r.warnings {
        s.push_str(&format!("注意：{}\n", w));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_escape_roundtrips() {
        let original = "C:\\Users\\小明\\Temp 😀";
        let esc = escape_non_ascii(&serde_json::to_string(original).unwrap());
        assert!(esc.is_ascii());
        let back: String = serde_json::from_str(&esc).unwrap();
        assert_eq!(back, original);
    }

    #[test]
    fn bytes_format() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(2048), "2 KB");
        assert_eq!(human_bytes(3 * 1024 * 1024), "3.0 MB");
        assert_eq!(human_bytes(3_435_973_836), "3.20 GB");
    }
}
