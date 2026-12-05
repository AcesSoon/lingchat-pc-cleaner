//! pc-cleaner：LingChat 電腦清理插件的助手程式。
//!
//! v0.2：
//! - `scan`：只讀，回報白名單位置的大小，並把結果存成快照（scan_id）。
//! - `clean`：要有 30 分鐘內的 scan_id、明確的類別清單，以及 `--dry-run` 或 `--delete`。
//!   刪除規則見 clean.rs / safety.rs。這個程式永遠不結束任何行程。

mod catalog;
mod clean;
mod platform;
mod report;
mod safety;
mod scan;
mod snapshot;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use catalog::{Category, Roots, Target};
use report::*;
use scan::{Counts, Excluder};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const DEFAULT_MAX_SECONDS: u64 = 45;
const DEFAULT_CLEAN_MAX_SECONDS: u64 = 60;

const HELP: &str = "\
pc-cleaner - LingChat pc_cleaner helper

USAGE:
  pc-cleaner scan  [--json] [--pretty] [--categories id1,id2] [--exclude DIR]...
                   [--max-seconds N] [--no-log]
  pc-cleaner clean --scan-id ID --categories id1,id2 (--dry-run | --delete)
                   [--confirm-recycle-bin] [--confirm-win-temp] [--confirm-wu-download]
                   [--exclude DIR]... [--max-seconds N] [--json] [--pretty]
  pc-cleaner categories
  pc-cleaner --version | --help

scan (read only):
  --json            print one JSON object on stdout (ASCII only) instead of the text summary
  --pretty          pretty-print the JSON
  --categories IDS  comma separated category ids (default: all, see `categories`)
  --exclude DIR     extra directory to leave alone (repeatable). Use it to protect the LingChat data folder.
  --max-seconds N   stop scanning after N seconds (default 45)
  --no-log          do not write the scan snapshot (clean then cannot use this scan)

clean:
  --scan-id ID      id printed by a scan in the last 30 minutes (required)
  --categories IDS  explicit list, no default (required)
  --dry-run         only list what would be deleted (writes a dryrun-*.jsonl log)
  --delete          really delete. recycle_bin / win_temp / wu_download each need their
                    own --confirm-* flag; win_temp / wu_download must be cleaned in a
                    separate call (they usually need administrator rights)
  --max-seconds N   stop after N seconds (default 60)

Only files inside the fixed whitelist are touched. Locked files are skipped.
In user_temp / win_temp, files modified in the last 24 hours are kept.
Browser caches are refused while that browser is running. No process is ever killed.
";

struct ScanOpts {
    json: bool,
    pretty: bool,
    categories: Vec<String>,
    excludes: Vec<PathBuf>,
    max_seconds: u64,
    write_log: bool,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = run(&args);
    std::process::exit(code);
}

fn run(args: &[String]) -> i32 {
    let Some(cmd) = args.first().map(String::as_str) else {
        print!("{}", HELP);
        return 2;
    };
    match cmd {
        "--help" | "-h" | "help" => {
            print!("{}", HELP);
            0
        }
        "--version" | "-V" => {
            println!("pc-cleaner {}", VERSION);
            0
        }
        "categories" => {
            for c in catalog::CATEGORIES {
                println!("{}\t{}\t{}", c.id, c.label, c.label_zh);
            }
            0
        }
        "scan" => match parse_scan(&args[1..]) {
            Ok(opts) => do_scan(opts),
            Err(msg) => usage_error(&msg),
        },
        "clean" => match parse_clean(&args[1..]) {
            Ok(opts) => do_clean(opts),
            Err(msg) => usage_error(&msg),
        },
        "delete" | "remove" => usage_error("use `clean --scan-id ID --categories ... --dry-run|--delete`"),
        other => usage_error(&format!("unknown command: {}", other)),
    }
}

fn usage_error(msg: &str) -> i32 {
    coded_error("usage", msg)
}

fn coded_error(code: &str, msg: &str) -> i32 {
    // 錯誤輸出成 JSON，方便插件解析；退出碼 2。
    let body = serde_json::json!({"ok": false, "code": code, "error": msg}).to_string();
    println!("{}", escape_non_ascii(&body));
    2
}

fn parse_scan(args: &[String]) -> Result<ScanOpts, String> {
    let mut o = ScanOpts {
        json: false,
        pretty: false,
        categories: Vec::new(),
        excludes: Vec::new(),
        max_seconds: DEFAULT_MAX_SECONDS,
        write_log: true,
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => o.json = true,
            "--pretty" => o.pretty = true,
            "--no-log" => o.write_log = false,
            "--categories" => {
                i += 1;
                let v = args.get(i).ok_or("--categories needs a value")?;
                for id in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    if catalog::find(id).is_none() {
                        return Err(format!("unknown category id: {}", id));
                    }
                    if !o.categories.iter().any(|c| c == id) {
                        o.categories.push(id.to_string());
                    }
                }
            }
            "--exclude" => {
                i += 1;
                let v = args.get(i).ok_or("--exclude needs a directory")?;
                if !v.trim().is_empty() {
                    o.excludes.push(PathBuf::from(v));
                }
            }
            "--max-seconds" => {
                i += 1;
                let v = args.get(i).ok_or("--max-seconds needs a number")?;
                o.max_seconds = v
                    .parse::<u64>()
                    .map_err(|_| "--max-seconds must be a whole number".to_string())?
                    .clamp(1, 600);
            }
            "--delete" | "--dry-run" | "--clean" | "--remove" => {
                return Err("scan never deletes; use the `clean` command".into())
            }
            other => return Err(format!("unknown option: {}", other)),
        }
        i += 1;
    }
    Ok(o)
}

fn do_scan(opts: ScanOpts) -> i32 {
    let roots = Roots::from_env();
    let running = platform::running_browsers();
    let mut opts = opts;
    opts.excludes.extend(own_dirs());
    let mut report = build_report(&opts, &roots, &running);

    // 先寫快照檔（失敗不影響掃描結果，但 clean 會用不了這次掃描）
    if opts.write_log {
        match logs_dir() {
            Some(dir) => match write_snapshot(&report, &dir) {
                Ok(p) => report.log_path = Some(p),
                Err(e) => report.warnings.push(format!("could not write scan snapshot (clean will refuse this scan_id): {}", e)),
            },
            None => report.warnings.push("LOCALAPPDATA is not set; scan snapshot not written".into()),
        }
    }
    report.summary = summary_en(&report);

    let mut out = std::io::stdout().lock();
    if opts.json {
        let _ = writeln!(out, "{}", to_ascii_json(&report, opts.pretty));
    } else {
        let _ = write!(out, "{}", summary_zh(&report));
    }
    0
}

fn build_report(opts: &ScanOpts, roots: &Roots, running: &[&'static str]) -> ScanReport {
    let started = Instant::now();
    let deadline = started + Duration::from_secs(opts.max_seconds);
    let excl = Excluder::new(opts.excludes.clone());

    let wanted: Vec<&Category> = if opts.categories.is_empty() {
        catalog::CATEGORIES.iter().collect()
    } else {
        opts.categories.iter().filter_map(|id| catalog::find(id)).collect()
    };

    let mut cats = Vec::new();
    for cat in wanted {
        cats.push(scan_category(cat, roots, &excl, deadline, running));
    }

    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let scan_id = make_scan_id(now.as_secs(), now.subsec_nanos());
    let total_bytes = cats.iter().map(|c| c.bytes).sum();
    let total_files = cats.iter().map(|c| c.files).sum();
    let any_need_admin = cats.iter().any(|c| c.need_admin);

    let mut warnings = Vec::new();
    if !running.is_empty() {
        warnings.push(format!(
            "browsers running ({}): close them before cleaning; browser cache numbers may be incomplete",
            running.join(", ")
        ));
    }
    if any_need_admin {
        warnings.push("some system locations need administrator rights; cleaning them needs a separate, elevated (UAC) clean".into());
    }
    if started.elapsed() >= Duration::from_secs(opts.max_seconds) {
        warnings.push("time limit reached; some sizes are lower bounds".into());
    }

    ScanReport {
        ok: true,
        tool: "pc-cleaner".into(),
        version: VERSION.into(),
        mode: "scan".into(),
        scan_id,
        scanned_at_utc: format_utc(now.as_secs()),
        scanned_at_unix: now.as_secs(),
        whitelist_version: snapshot::WHITELIST_VERSION,
        elapsed_ms: started.elapsed().as_millis() as u64,
        browsers_running: running.iter().map(|s| s.to_string()).collect(),
        excluded_dirs: opts.excludes.iter().map(|p| p.to_string_lossy().into_owned()).collect(),
        total_bytes,
        total_files,
        any_need_admin,
        warnings,
        log_path: None,
        categories: cats,
        summary: String::new(),
    }
}

fn scan_category(
    cat: &Category,
    roots: &Roots,
    excl: &Excluder,
    deadline: Instant,
    running: &[&'static str],
) -> CategoryReport {
    let targets = catalog::targets(cat, roots);
    let browser_running = cat.browser.map(|b| running.contains(&b)).unwrap_or(false);

    let mut total = Counts::default();
    let mut target_reports = Vec::new();
    let mut paths = Vec::new();
    let mut any_root_denied = false;
    let mut all_missing = true;
    let mut all_excluded = !targets.is_empty();
    let mut unavailable: Option<String> = None;

    for t in &targets {
        let (path_str, c) = match t {
            Target::Tree(p) => (p.to_string_lossy().into_owned(), scan::scan_tree(p, excl, deadline)),
            Target::Files { dir, prefix, suffix } => (
                format!("{}\\{}*{}", dir.to_string_lossy(), prefix, suffix),
                scan::scan_files(dir, prefix, suffix, excl, deadline),
            ),
            Target::RecycleBin => {
                let mut c = Counts::default();
                match platform::recycle_bin_query() {
                    Ok((bytes, items)) => {
                        c.bytes = bytes;
                        c.files = items;
                    }
                    Err(e) => unavailable = Some(e),
                }
                ("<current user recycle bin>".to_string(), c)
            }
        };
        any_root_denied |= c.root_denied;
        if !c.root_missing {
            all_missing = false;
        }
        if c.skipped_excluded == 0 || c.files > 0 || c.bytes > 0 {
            all_excluded = false;
        }
        let status = if c.root_missing {
            "not_found"
        } else if c.root_denied {
            "denied"
        } else if c.truncated {
            "timeout"
        } else if c.skipped_denied + c.skipped_locked + c.skipped_error > 0 {
            "partial"
        } else {
            "ok"
        };
        target_reports.push(TargetReport {
            path: path_str.clone(),
            bytes: c.bytes,
            files: c.files,
            skipped_count: c.skipped_total(),
            status: status.to_string(),
        });
        paths.push(path_str);
        total.merge(&c);
    }

    // 狀態與 need_admin
    let mut note = None;
    let mut need_admin = false;
    let status: &str = if targets.is_empty() || (all_missing && unavailable.is_none() && !matches!(cat.kind, catalog::Kind::RecycleBin)) {
        "not_found"
    } else if let Some(e) = unavailable {
        note = Some(e);
        "unavailable"
    } else if all_excluded {
        "excluded"
    } else if any_root_denied && cat.system {
        need_admin = true;
        "need_admin"
    } else if any_root_denied {
        "denied"
    } else if total.truncated {
        "timeout"
    } else if cat.system && total.skipped_denied > 0 {
        need_admin = true;
        "partial"
    } else if total.skipped_denied + total.skipped_locked + total.skipped_error > 0 {
        "partial"
    } else {
        "ok"
    };

    if status == "partial" && total.skipped_locked > 0 {
        note = Some("some files are locked/in use; they would be skipped by any cleaning".into());
    }

    CategoryReport {
        id: cat.id.into(),
        label: cat.label.into(),
        label_zh: cat.label_zh.into(),
        status: status.into(),
        paths,
        bytes: total.bytes,
        files: total.files,
        dirs: total.dirs,
        skipped_count: total.skipped_total(),
        skipped: Skipped {
            total: total.skipped_total(),
            denied: total.skipped_denied,
            locked: total.skipped_locked,
            symlink: total.skipped_symlink,
            excluded: total.skipped_excluded,
            error: total.skipped_error,
        },
        need_admin,
        browser_running,
        truncated: total.truncated,
        note,
        targets: target_reports,
    }
}

// ---------------------------------------------------------------- 時間 / id / 快照

fn make_scan_id(secs: u64, nanos: u32) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (secs, nanos, std::process::id()).hash(&mut h);
    format!("{}-{:08x}", format_compact_utc(secs), (h.finish() & 0xffff_ffff) as u32)
}

/// 把 unix 秒轉成 (年, 月, 日, 時, 分, 秒)（UTC）。
fn civil(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = (secs % 86_400) as u32;
    // Howard Hinnant 的 civil_from_days
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d, rem / 3600, (rem % 3600) / 60, rem % 60)
}

pub(crate) fn format_utc(secs: u64) -> String {
    let (y, mo, d, h, mi, s) = civil(secs);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", y, mo, d, h, mi, s)
}

pub(crate) fn format_compact_utc(secs: u64) -> String {
    let (y, mo, d, h, mi, s) = civil(secs);
    format!("{:04}{:02}{:02}T{:02}{:02}{:02}Z", y, mo, d, h, mi, s)
}

/// 快照與清理紀錄的資料夾：%LOCALAPPDATA%\LingChat-pc-cleaner\logs
fn logs_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    if base.is_empty() {
        return None;
    }
    Some(PathBuf::from(base).join("LingChat-pc-cleaner").join("logs"))
}

/// 一律排除的目錄：本程式所在的資料夾，以及紀錄資料夾的上一層。
fn own_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        v.push(dir);
    }
    if let Some(l) = logs_dir() {
        if let Some(parent) = l.parent() {
            v.push(parent.to_path_buf());
        }
    }
    v
}

/// 把掃描結果存成快照：<dir>\scan-<id>.json
/// 這是新增檔案，不覆蓋、不刪除任何東西（scan_id 每次不同）。
fn write_snapshot(r: &ScanReport, dir: &Path) -> Result<String, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = snapshot::snapshot_path(dir, &r.scan_id);
    let text = to_ascii_json(r, true);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

// ---------------------------------------------------------------- clean

fn parse_clean(args: &[String]) -> Result<clean::CleanOpts, String> {
    let mut o = clean::CleanOpts {
        max_seconds: DEFAULT_CLEAN_MAX_SECONDS,
        temp_min_age_secs: 24 * 60 * 60,
        ..Default::default()
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => o.json = true,
            "--pretty" => o.pretty = true,
            "--delete" => o.delete = true,
            "--dry-run" => o.dry_run = true,
            "--confirm-recycle-bin" => o.confirm_recycle_bin = true,
            "--confirm-win-temp" => o.confirm_win_temp = true,
            "--confirm-wu-download" => o.confirm_wu_download = true,
            "--scan-id" => {
                i += 1;
                o.scan_id = args.get(i).ok_or("--scan-id needs a value")?.trim().to_string();
            }
            "--categories" => {
                i += 1;
                let v = args.get(i).ok_or("--categories needs a value")?;
                for id in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    if catalog::find(id).is_none() {
                        return Err(format!("unknown category id: {}", id));
                    }
                    if !o.categories.iter().any(|c| c == id) {
                        o.categories.push(id.to_string());
                    }
                }
            }
            "--exclude" => {
                i += 1;
                let v = args.get(i).ok_or("--exclude needs a directory")?;
                if !v.trim().is_empty() {
                    o.excludes.push(PathBuf::from(v));
                }
            }
            "--max-seconds" => {
                i += 1;
                let v = args.get(i).ok_or("--max-seconds needs a number")?;
                o.max_seconds = v
                    .parse::<u64>()
                    .map_err(|_| "--max-seconds must be a whole number".to_string())?
                    .clamp(1, 600);
            }
            other => return Err(format!("unknown option: {}", other)),
        }
        i += 1;
    }
    Ok(o)
}

fn do_clean(opts: clean::CleanOpts) -> i32 {
    let roots = Roots::from_env();
    let running = platform::running_browsers();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let logs = logs_dir();
    match clean::run_clean(&opts, &roots, logs.as_deref(), &own_dirs(), &running, now) {
        Err(e) => coded_error(e.code, &e.message),
        Ok(report) => {
            let mut out = std::io::stdout().lock();
            if opts.json {
                let _ = writeln!(out, "{}", to_ascii_json(&report, opts.pretty));
            } else {
                let _ = write!(out, "{}", clean::summary_zh(&report));
            }
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn utc_formatting() {
        assert_eq!(format_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc(1_764_920_100), "2025-12-05T07:35:00Z");
        assert_eq!(format_compact_utc(951_782_400), "20000229T000000Z");
    }

    #[test]
    fn parse_rejects_delete_flags_and_unknowns() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(parse_scan(&a(&["--delete"])).is_err());
        assert!(parse_scan(&a(&["--dry-run"])).is_err());
        assert!(parse_scan(&a(&["--bogus"])).is_err());
        assert!(parse_scan(&a(&["--categories", "nope"])).is_err());
        let ok = parse_scan(&a(&["--json", "--categories", "user_temp,user_temp", "--max-seconds", "9"])).unwrap();
        assert!(ok.json);
        assert_eq!(ok.categories, vec!["user_temp"]);
        assert_eq!(ok.max_seconds, 9);
    }

    fn opts() -> ScanOpts {
        ScanOpts {
            json: true,
            pretty: false,
            categories: vec![],
            excludes: vec![],
            max_seconds: 30,
            write_log: false,
        }
    }

    fn tmp(name: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let p = std::env::temp_dir().join(format!("pc-cleaner-main-{}-{}-{}", name, std::process::id(), nanos));
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn end_to_end_with_fake_roots() {
        // 假的 LOCALAPPDATA / Windows / TEMP，全部在系統暫存區的唯一目錄裡
        let base = tmp("e2e");
        let local = base.join("Local");
        let win = base.join("Windows");
        let temp = local.join("Temp");
        fs::create_dir_all(&temp).unwrap();
        fs::write(temp.join("a.tmp"), vec![0u8; 1000]).unwrap();
        // Chrome：Default 與 Profile 1 的快取會算；Cookies / Login Data 不會算
        let ud = local.join("Google").join("Chrome").join("User Data");
        for prof in ["Default", "Profile 1", "System Profile"] {
            fs::create_dir_all(ud.join(prof).join("Cache")).unwrap();
            fs::write(ud.join(prof).join("Cache").join("data_0"), vec![0u8; 200]).unwrap();
            fs::write(ud.join(prof).join("Cookies"), vec![0u8; 5000]).unwrap();
            fs::write(ud.join(prof).join("Login Data"), vec![0u8; 5000]).unwrap();
        }
        // Firefox
        let ff = local.join("Mozilla").join("Firefox").join("Profiles").join("abc.default");
        fs::create_dir_all(ff.join("cache2")).unwrap();
        fs::write(ff.join("cache2").join("e1"), vec![0u8; 77]).unwrap();
        fs::write(ff.join("cookies.sqlite"), vec![0u8; 9999]).unwrap();
        // 縮圖
        let ex = local.join("Microsoft").join("Windows").join("Explorer");
        fs::create_dir_all(&ex).unwrap();
        fs::write(ex.join("thumbcache_96.db"), vec![0u8; 33]).unwrap();
        // Windows\Temp 與 Update 下載
        fs::create_dir_all(win.join("Temp")).unwrap();
        fs::write(win.join("Temp").join("w.tmp"), vec![0u8; 11]).unwrap();
        fs::create_dir_all(win.join("Temp2")).unwrap();
        fs::write(win.join("Temp2").join("nope"), vec![0u8; 99999]).unwrap();

        let roots = Roots {
            temp: Some(temp.clone()),
            local_app_data: Some(local.clone()),
            system_root: win.clone(),
        };
        let r = build_report(&opts(), &roots, &["chrome"]);
        let get = |id: &str| r.categories.iter().find(|c| c.id == id).unwrap();

        assert_eq!(get("user_temp").bytes, 1000);
        assert_eq!(get("chrome_cache").bytes, 400, "Cookies/Login Data/System Profile must not count");
        assert_eq!(get("chrome_cache").files, 2);
        assert!(get("chrome_cache").browser_running);
        assert_eq!(get("firefox_cache").bytes, 77);
        assert!(!get("firefox_cache").browser_running);
        assert_eq!(get("thumb_cache").bytes, 33);
        assert_eq!(get("win_temp").bytes, 11, "Temp2 must not be counted");
        assert_eq!(get("edge_cache").status, "not_found");
        assert_eq!(get("wu_download").status, "not_found");
        assert!(r.warnings.iter().any(|w| w.contains("browsers running")));

        // JSON 必須是純 ASCII，並且可以被解析
        let mut r2 = r.clone();
        r2.summary = summary_en(&r2);
        let js = to_ascii_json(&r2, false);
        assert!(js.is_ascii());
        let v: serde_json::Value = serde_json::from_str(&js).unwrap();
        assert_eq!(v["mode"], "scan");
        assert_eq!(v["whitelist_version"], snapshot::WHITELIST_VERSION);
        assert_eq!(v["categories"].as_array().unwrap().len(), 8);
        assert!(v["summary"].as_str().unwrap().contains("nothing was deleted"));
    }

    #[test]
    fn exclude_option_protects_directory() {
        let base = tmp("excl");
        let temp = base.join("Temp");
        fs::create_dir_all(temp.join("LingChat/data/game_data")).unwrap();
        fs::write(temp.join("LingChat/data/game_data/x"), vec![0u8; 500]).unwrap();
        fs::write(temp.join("junk"), vec![0u8; 4]).unwrap();
        let roots = Roots { temp: Some(temp.clone()), local_app_data: None, system_root: base.join("W") };
        let mut o = opts();
        o.categories = vec!["user_temp".into()];
        o.excludes = vec![temp.join("LingChat")];
        let r = build_report(&o, &roots, &[]);
        assert_eq!(r.categories[0].bytes, 4);
        assert_eq!(r.categories[0].skipped.excluded, 1);
    }

    #[test]
    fn parse_clean_flags() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let o = parse_clean(&a(&["--scan-id", "20261205T042933Z-0f30de41", "--categories", "thumb_cache", "--dry-run"])).unwrap();
        assert!(o.dry_run && !o.delete);
        assert_eq!(o.categories, vec!["thumb_cache"]);
        assert_eq!(o.max_seconds, DEFAULT_CLEAN_MAX_SECONDS);
        assert_eq!(o.temp_min_age_secs, 86_400);
        assert!(parse_clean(&a(&["--categories", "nope"])).is_err());
        assert!(parse_clean(&a(&["--force"])).is_err());
        let o = parse_clean(&a(&["--delete", "--confirm-recycle-bin", "--confirm-win-temp", "--confirm-wu-download"])).unwrap();
        assert!(o.delete && o.confirm_recycle_bin && o.confirm_win_temp && o.confirm_wu_download);
        // 沒有 scan_id / 類別時，在 clean 層級被拒
        assert_eq!(clean::validate_opts(&o).unwrap_err().code, "bad_scan_id");
    }

    #[test]
    fn real_scan_snapshot_feeds_clean() {
        // scan 寫出的快照格式必須能被 clean 讀懂（同一份程式碼的往返測試）
        let base = tmp("roundtrip");
        let temp = base.join("Local").join("Temp");
        fs::create_dir_all(temp.join("sub")).unwrap();
        fs::write(temp.join("sub").join("x.tmp"), vec![0u8; 64]).unwrap();
        let logs = base.join("logs");
        let roots = Roots { temp: Some(temp.clone()), local_app_data: Some(base.join("Local")), system_root: base.join("W") };
        let mut o = opts();
        o.categories = vec!["user_temp".into()];
        let r = build_report(&o, &roots, &[]);
        write_snapshot(&r, &logs).unwrap();
        // 同一個 scan_id 不能被覆寫
        assert!(write_snapshot(&r, &logs).is_err());

        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let mut c = clean::CleanOpts {
            scan_id: r.scan_id.clone(),
            categories: vec!["user_temp".into()],
            dry_run: true,
            max_seconds: 30,
            ..Default::default()
        };
        let dr = clean::run_clean(&c, &roots, Some(&logs), &[], &[], now).unwrap();
        assert_eq!(dr.total_bytes, 64);
        assert!(temp.join("sub").join("x.tmp").exists());
        c.dry_run = false;
        c.delete = true;
        let del = clean::run_clean(&c, &roots, Some(&logs), &[], &[], now + 1).unwrap();
        assert_eq!(del.total_bytes, 64);
        assert!(!temp.join("sub").exists());
        assert!(temp.exists());
        // 沒掃過的類別不行
        c.categories = vec!["thumb_cache".into()];
        assert_eq!(clean::run_clean(&c, &roots, Some(&logs), &[], &[], now).unwrap_err().code, "category_not_in_scan");
    }
}
