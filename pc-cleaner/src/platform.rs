//! 跟作業系統有關的唯讀查詢：有哪些瀏覽器在跑、資源回收筒多大。
//! v0.2 起多了一個「清空資源回收筒」（SHEmptyRecycleBinW），只在 clean --delete 且明確列出
//! recycle_bin、又帶了 --confirm-recycle-bin 時才會被呼叫。這裡永遠不結束任何行程。

/// 回傳正在執行的瀏覽器代號（chrome / edge / firefox）。只提醒，不結束行程。
#[cfg(windows)]
pub fn running_browsers() -> Vec<&'static str> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    // 用完整路徑呼叫 System32 的 tasklist，避免被 PATH 裡同名程式取代。
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let exe = std::path::PathBuf::from(root).join("System32").join("tasklist.exe");
    let out = Command::new(exe)
        .args(["/FO", "CSV", "/NH"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let Ok(out) = out else { return Vec::new() };
    let text = String::from_utf8_lossy(&out.stdout).to_lowercase();
    parse_tasklist(&text)
}

#[cfg(not(windows))]
pub fn running_browsers() -> Vec<&'static str> {
    Vec::new()
}

/// 解析 `tasklist /FO CSV /NH` 的輸出（已轉小寫）。每行第一欄是映像名稱。
#[cfg_attr(not(windows), allow(dead_code))]
pub fn parse_tasklist(text: &str) -> Vec<&'static str> {
    let mut found: Vec<&'static str> = Vec::new();
    for line in text.lines() {
        let name = line.split("\",\"").next().unwrap_or("").trim_matches('"');
        let tag = match name {
            "chrome.exe" => "chrome",
            "msedge.exe" => "edge",
            "firefox.exe" => "firefox",
            _ => continue,
        };
        if !found.contains(&tag) {
            found.push(tag);
        }
    }
    found
}

/// 查詢目前使用者資源回收筒的大小與項目數（只呼叫 SHQueryRecycleBinW，唯讀）。
#[cfg(all(windows, target_arch = "x86_64"))]
pub fn recycle_bin_query() -> Result<(u64, u64), String> {
    // 對應 Windows SDK 的 SHQUERYRBINFO（x64 為預設對齊，總長 24 bytes）。
    #[repr(C)]
    struct ShQueryRbInfo {
        cb_size: u32,
        i64_size: i64,
        i64_num_items: i64,
    }
    #[link(name = "shell32")]
    extern "system" {
        fn SHQueryRecycleBinW(psz_root_path: *const u16, info: *mut ShQueryRbInfo) -> i32;
    }
    let mut info = ShQueryRbInfo {
        cb_size: std::mem::size_of::<ShQueryRbInfo>() as u32,
        i64_size: 0,
        i64_num_items: 0,
    };
    // 根路徑傳 NULL = 所有磁碟機的資源回收筒（僅目前使用者）。
    let hr = unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut info) };
    if hr != 0 {
        return Err(format!("SHQueryRecycleBinW failed: HRESULT 0x{:08x}", hr as u32));
    }
    Ok((info.i64_size.max(0) as u64, info.i64_num_items.max(0) as u64))
}

/// 清空目前使用者在所有磁碟機上的資源回收筒（SHEmptyRecycleBinW，根路徑 NULL）。
/// 不跳確認框、不顯示進度、不播音效（確認已經在對話與宿主彈窗做過了）。
#[cfg(all(windows, target_arch = "x86_64"))]
pub fn recycle_bin_empty() -> Result<(), String> {
    const SHERB_NOCONFIRMATION: u32 = 0x1;
    const SHERB_NOPROGRESSUI: u32 = 0x2;
    const SHERB_NOSOUND: u32 = 0x4;
    // 資源回收筒本來就是空的時候會回 E_UNEXPECTED，視為成功
    const E_UNEXPECTED: u32 = 0x8000_FFFF;
    #[link(name = "shell32")]
    extern "system" {
        fn SHEmptyRecycleBinW(hwnd: *mut core::ffi::c_void, psz_root_path: *const u16, flags: u32) -> i32;
    }
    let hr = unsafe {
        SHEmptyRecycleBinW(
            std::ptr::null_mut(),
            std::ptr::null(),
            SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
        )
    };
    if hr == 0 || hr as u32 == E_UNEXPECTED {
        Ok(())
    } else {
        Err(format!("SHEmptyRecycleBinW failed: HRESULT 0x{:08x}", hr as u32))
    }
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
pub fn recycle_bin_empty() -> Result<(), String> {
    Err("emptying the recycle bin is only available on 64-bit Windows".to_string())
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
pub fn recycle_bin_query() -> Result<(u64, u64), String> {
    Err("recycle bin query is only available on 64-bit Windows".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasklist_parsing() {
        let t = "\"system idle process\",\"0\",\"services\",\"0\",\"8 k\"\r\n\
                 \"chrome.exe\",\"100\",\"console\",\"1\",\"100,000 k\"\r\n\
                 \"chrome.exe\",\"101\",\"console\",\"1\",\"50,000 k\"\r\n\
                 \"firefox.exe\",\"7\",\"console\",\"1\",\"9 k\"\r\n\
                 \"notchrome.exe\",\"8\",\"console\",\"1\",\"9 k\"\r\n";
        let r = parse_tasklist(&t.to_lowercase());
        assert_eq!(r, vec!["chrome", "firefox"]);
    }
}
