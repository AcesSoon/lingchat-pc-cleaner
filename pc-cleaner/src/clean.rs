//! clean：刪除白名單內的檔案（階段 2）。
//!
//! 進來之前的把關（全部通過才會碰任何檔案）：
//! - 必須明確指定 `--delete` 或 `--dry-run` 其中之一
//! - 必須明確列出類別（沒有「預設全部」）
//! - scan_id 必須對應一份 30 分鐘內、同一白名單版本的掃描快照，而且類別都在那次掃描裡
//! - recycle_bin / win_temp / wu_download 各自需要自己的確認旗標（只在 --delete 時要求）
//! - 系統類別（win_temp / wu_download）不能和一般類別混在同一次 --delete
//! - --delete 一定要能寫紀錄檔，寫不了就拒絕
//!
//! 每個類別：
//! - 對應的瀏覽器在跑 → 整類拒絕（不結束行程）
//! - 白名單根 canonicalize 後必須「長得像」該類別（safety::root_shape_ok）
//! - 每個檔案在刪除當下重新驗證（safety::check_file），刪 canonical 路徑
//! - 被鎖 / 權限不足 → 略過並計數
//! - 檔案刪完後，從最深的子目錄開始用 remove_dir 移除「已經空了」的子目錄（根目錄本身永遠保留）

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::json;

use crate::catalog::{self, Category, Roots, Target};
use crate::platform;
use crate::report::{escape_non_ascii, human_bytes};
use crate::safety::{self, Reject, Root};
use crate::scan::{self, Excluder, Visit};
use crate::snapshot;

const SAMPLE_LIMIT: usize = 10;

#[derive(Clone, Debug, Default)]
pub struct CleanOpts {
    pub scan_id: String,
    pub categories: Vec<String>,
    pub delete: bool,
    pub dry_run: bool,
    pub confirm_recycle_bin: bool,
    pub confirm_win_temp: bool,
    pub confirm_wu_download: bool,
    pub excludes: Vec<PathBuf>,
    pub max_seconds: u64,
    /// 暫存類別（user_temp / win_temp）只刪「最後修改超過這麼多秒」的檔案。
    /// CLI 預設 24 小時（跟常見清理工具一樣，避免刪到正在安裝 / 解壓到一半的檔案）。
    pub temp_min_age_secs: u64,
    pub json: bool,
    pub pretty: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct CleanError {
    pub code: &'static str,
    pub message: String,
}

fn cerr(code: &'static str, message: impl Into<String>) -> CleanError {
    CleanError {
        code,
        message: message.into(),
    }
}

#[derive(Serialize, Debug, Clone, Default)]
pub struct CleanSkipped {
    pub total: u64,
    /// 暫存檔太新（24 小時內修改過），刻意不刪
    pub recent: u64,
    pub locked: u64,
    pub denied: u64,
    pub link: u64,
    pub outside_root: u64,
    pub excluded: u64,
    pub missing: u64,
    pub error: u64,
}

impl CleanSkipped {
    fn add_io(&mut self, e: &std::io::Error) {
        if e.kind() == std::io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(5) {
            self.denied += 1;
        } else if matches!(e.raw_os_error(), Some(32) | Some(33)) {
            self.locked += 1;
        } else if e.kind() == std::io::ErrorKind::NotFound {
            self.missing += 1;
        } else {
            self.error += 1;
        }
        self.total += 1;
    }
    fn add_reject(&mut self, r: &Reject) {
        match r {
            Reject::Io(e) => return self.add_io(e),
            Reject::Missing => self.missing += 1,
            Reject::Link => self.link += 1,
            Reject::OutsideRoot | Reject::IsRoot | Reject::WrongType => self.outside_root += 1,
            Reject::Excluded => self.excluded += 1,
        }
        self.total += 1;
    }
    fn add_walk(&mut self, c: &scan::Counts) {
        self.denied += c.skipped_denied;
        self.locked += c.skipped_locked;
        self.link += c.skipped_symlink;
        self.excluded += c.skipped_excluded;
        self.error += c.skipped_error;
        self.total += c.skipped_total();
    }
}

#[derive(Serialize, Debug, Clone)]
pub struct CleanCategoryReport {
    pub id: String,
    pub label: String,
    #[serde(skip)]
    pub label_zh: String,
    /// ok | partial | need_admin | refused_browser_running | refused_root_shape | not_found | unavailable | timeout
    pub status: String,
    pub paths: Vec<String>,
    /// --delete：實際刪掉的檔案數 / 位元組；--dry-run：會刪掉的
    pub files: u64,
    pub bytes: u64,
    pub dirs_removed: u64,
    pub skipped_count: u64,
    pub skipped: CleanSkipped,
    pub need_admin: bool,
    pub browser_running: bool,
    pub sample_paths: Vec<String>,
    pub note: Option<String>,
}

#[derive(Serialize, Debug, Clone)]
pub struct CleanReport {
    pub ok: bool,
    pub tool: String,
    pub version: String,
    /// "dry-run" 或 "delete"
    pub mode: String,
    pub scan_id: String,
    pub started_at_utc: String,
    pub elapsed_ms: u64,
    pub browsers_running: Vec<String>,
    pub total_files: u64,
    pub total_bytes: u64,
    pub any_need_admin: bool,
    pub warnings: Vec<String>,
    pub log_path: Option<String>,
    pub categories: Vec<CleanCategoryReport>,
    pub summary: String,
}

/// 逐行 JSON 紀錄（clean-<scan_id>-<time>.jsonl）。
struct Log {
    w: Option<BufWriter<File>>,
}

impl Log {
    fn line(&mut self, v: serde_json::Value) {
        if let Some(w) = self.w.as_mut() {
            let _ = writeln!(w, "{}", escape_non_ascii(&v.to_string()));
        }
    }
}

/// 參數層級的檢查（不碰檔案系統）。
pub fn validate_opts(o: &CleanOpts) -> Result<Vec<&'static Category>, CleanError> {
    if o.delete == o.dry_run {
        return Err(cerr("mode_required", "clean needs exactly one of --delete or --dry-run"));
    }
    if !snapshot::valid_scan_id(&o.scan_id) {
        return Err(cerr("bad_scan_id", "missing or invalid --scan-id"));
    }
    if o.categories.is_empty() {
        return Err(cerr("categories_required", "clean needs an explicit --categories list"));
    }
    let mut cats = Vec::new();
    for id in &o.categories {
        let c = catalog::find(id).ok_or_else(|| cerr("unknown_category", format!("unknown category id: {}", id)))?;
        cats.push(c);
    }
    if o.delete {
        let has = |id: &str| o.categories.iter().any(|c| c == id);
        if has("recycle_bin") && !o.confirm_recycle_bin {
            return Err(cerr("confirm_recycle_bin_required", "recycle_bin needs --confirm-recycle-bin"));
        }
        if has("win_temp") && !o.confirm_win_temp {
            return Err(cerr("confirm_win_temp_required", "win_temp needs --confirm-win-temp"));
        }
        if has("wu_download") && !o.confirm_wu_download {
            return Err(cerr("confirm_wu_download_required", "wu_download needs --confirm-wu-download"));
        }
        let system = cats.iter().filter(|c| c.system).count();
        if system > 0 && system < cats.len() {
            return Err(cerr(
                "mixed_system_categories",
                "clean system categories (win_temp, wu_download) in a separate call from the others",
            ));
        }
    }
    Ok(cats)
}

/// 主流程。`logs_dir`：快照與紀錄所在；`own_dirs`：本程式自己的目錄（一律排除）。
pub fn run_clean(
    o: &CleanOpts,
    roots: &Roots,
    logs_dir: Option<&Path>,
    own_dirs: &[PathBuf],
    running: &[&'static str],
    now_unix: u64,
) -> Result<CleanReport, CleanError> {
    let cats = validate_opts(o)?;
    let logs_dir = logs_dir.ok_or_else(|| cerr("logs_unavailable", "LOCALAPPDATA is not set; cannot find the saved scan"))?;
    let snap = snapshot::load(logs_dir, &o.scan_id, now_unix).map_err(|e| cerr(e.code, e.message))?;
    snapshot::require_categories(&snap, &o.categories).map_err(|e| cerr(e.code, e.message))?;

    // 排除清單 = 這次的 --exclude ∪ 掃描時的 --exclude ∪ 本程式自己的目錄
    let mut ex_dirs: Vec<PathBuf> = o.excludes.clone();
    ex_dirs.extend(snap.excluded_dirs.iter().map(PathBuf::from));
    ex_dirs.extend(own_dirs.iter().cloned());
    let excl = Excluder::new(ex_dirs);

    // 紀錄檔：--delete 時寫不了就拒絕
    let mode = if o.delete { "delete" } else { "dry-run" };
    // 同一秒內跑兩次也不會撞名：檔名後面加序號；永遠用 create_new，不覆寫舊紀錄
    let stem = format!(
        "{}-{}-{}",
        if o.delete { "clean" } else { "dryrun" },
        o.scan_id,
        crate::format_compact_utc(now_unix)
    );
    let mut warnings = Vec::new();
    let mut opened: Result<(File, PathBuf), std::io::Error> =
        Err(std::io::Error::new(std::io::ErrorKind::Other, "not attempted"));
    if let Err(e) = fs::create_dir_all(logs_dir) {
        opened = Err(e);
    } else {
        for n in 0..50u32 {
            let name = if n == 0 { format!("{}.jsonl", stem) } else { format!("{}-{}.jsonl", stem, n) };
            let path = logs_dir.join(name);
            match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(f) => {
                    opened = Ok((f, path));
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists || e.raw_os_error() == Some(80) => {
                    opened = Err(e);
                    continue;
                }
                Err(e) => {
                    opened = Err(e);
                    break;
                }
            }
        }
    }
    let (mut log, log_path) = match opened {
        Ok((f, p)) => (Log { w: Some(BufWriter::new(f)) }, Some(p)),
        Err(e) if o.delete => return Err(cerr("log_unavailable", format!("cannot create log file: {}", e))),
        Err(e) => {
            warnings.push(format!("could not create log file: {}", e));
            (Log { w: None }, None)
        }
    };
    let log_path_str = log_path.map(|p| p.to_string_lossy().into_owned());
    log.line(json!({"event":"start","mode":mode,"scan_id":o.scan_id,"categories":o.categories,"time_utc":crate::format_utc(now_unix)}));

    let started = Instant::now();
    let deadline = started + Duration::from_secs(o.max_seconds.max(1));
    let mut reports = Vec::new();
    for cat in cats {
        let r = clean_category(cat, roots, &excl, deadline, running, o.delete, o.temp_min_age_secs, &mut log);
        log.line(json!({"event":"category_done","id":r.id,"status":r.status,"files":r.files,"bytes":r.bytes,"dirs_removed":r.dirs_removed,"skipped":r.skipped}));
        reports.push(r);
    }

    let total_files = reports.iter().map(|c| c.files).sum();
    let total_bytes = reports.iter().map(|c| c.bytes).sum();
    let any_need_admin = reports.iter().any(|c| c.need_admin);
    if reports.iter().any(|c| c.status == "refused_browser_running") {
        warnings.push("some browser caches were refused because the browser is running; close it and try again".into());
    }
    if reports.iter().any(|c| c.status == "timeout") {
        warnings.push("time limit reached; run the same clean again to continue (while the scan is still valid)".into());
    }
    log.line(json!({"event":"end","total_files":total_files,"total_bytes":total_bytes,"elapsed_ms":started.elapsed().as_millis() as u64}));
    if let Some(w) = log.w.as_mut() {
        let _ = w.flush();
    }

    let mut report = CleanReport {
        ok: true,
        tool: "pc-cleaner".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        mode: mode.into(),
        scan_id: o.scan_id.clone(),
        started_at_utc: crate::format_utc(now_unix),
        elapsed_ms: started.elapsed().as_millis() as u64,
        browsers_running: running.iter().map(|s| s.to_string()).collect(),
        total_files,
        total_bytes,
        any_need_admin,
        warnings,
        log_path: log_path_str,
        categories: reports,
        summary: String::new(),
    };
    report.summary = summary_en(&report);
    Ok(report)
}

#[allow(clippy::too_many_arguments)]
fn clean_category(
    cat: &Category,
    roots: &Roots,
    excl: &Excluder,
    deadline: Instant,
    running: &[&'static str],
    delete: bool,
    temp_min_age_secs: u64,
    log: &mut Log,
) -> CleanCategoryReport {
    let min_age = if matches!(cat.id, "user_temp" | "win_temp") { temp_min_age_secs } else { 0 };
    let browser_running = cat.browser.map(|b| running.contains(&b)).unwrap_or(false);
    let mut rep = CleanCategoryReport {
        id: cat.id.into(),
        label: cat.label.into(),
        label_zh: cat.label_zh.into(),
        status: "ok".into(),
        paths: Vec::new(),
        files: 0,
        bytes: 0,
        dirs_removed: 0,
        skipped_count: 0,
        skipped: CleanSkipped::default(),
        need_admin: false,
        browser_running,
        sample_paths: Vec::new(),
        note: None,
    };
    if browser_running {
        rep.status = "refused_browser_running".into();
        rep.note = Some("browser is running; nothing was touched in this category".into());
        log.line(json!({"event":"refused","id":cat.id,"reason":"browser_running"}));
        return rep;
    }

    let targets = catalog::targets(cat, roots);
    if targets.is_empty() {
        rep.status = "not_found".into();
        return rep;
    }

    let mut any_found = false;
    let mut root_denied = false;
    let mut timed_out = false;
    let mut shape_refused = false;

    for t in &targets {
        match t {
            Target::RecycleBin => {
                any_found = true;
                rep.paths.push("<current user recycle bin>".into());
                match platform::recycle_bin_query() {
                    Err(e) => {
                        rep.status = "unavailable".into();
                        rep.note = Some(e);
                    }
                    Ok((bytes, items)) if !delete => {
                        rep.files = items;
                        rep.bytes = bytes;
                        log.line(json!({"event":"would_empty_recycle_bin","bytes":bytes,"items":items}));
                    }
                    Ok((bytes, items)) => match platform::recycle_bin_empty() {
                        Ok(()) => {
                            let (after_b, after_i) = platform::recycle_bin_query().unwrap_or((0, 0));
                            rep.bytes = bytes.saturating_sub(after_b);
                            rep.files = items.saturating_sub(after_i);
                            log.line(json!({"event":"emptied_recycle_bin","bytes_freed":rep.bytes,"items":rep.files}));
                        }
                        Err(e) => {
                            rep.status = "unavailable".into();
                            log.line(json!({"event":"error","id":cat.id,"error":e}));
                            rep.note = Some(e);
                        }
                    },
                }
            }
            Target::Tree(raw) => {
                rep.paths.push(raw.to_string_lossy().into_owned());
                let (found, denied, timeout, shape) = clean_root(cat, raw, None, excl, deadline, delete, min_age, log, &mut rep);
                any_found |= found;
                root_denied |= denied;
                timed_out |= timeout;
                shape_refused |= shape;
            }
            Target::Files { dir, prefix, suffix } => {
                rep.paths.push(format!("{}\\{}*{}", dir.to_string_lossy(), prefix, suffix));
                let (found, denied, timeout, shape) =
                    clean_root(cat, dir, Some((prefix, suffix)), excl, deadline, delete, min_age, log, &mut rep);
                any_found |= found;
                root_denied |= denied;
                timed_out |= timeout;
                shape_refused |= shape;
            }
        }
        if Instant::now() >= deadline {
            timed_out = true;
            break;
        }
    }

    rep.skipped_count = rep.skipped.total;
    if rep.status == "unavailable" {
        return rep;
    }
    rep.need_admin = cat.system && (root_denied || rep.skipped.denied > 0);
    rep.status = if !any_found && !shape_refused {
        "not_found"
    } else if shape_refused && rep.files == 0 {
        "refused_root_shape"
    } else if cat.system && root_denied {
        "need_admin"
    } else if timed_out {
        "timeout"
    } else if rep.skipped.locked + rep.skipped.denied + rep.skipped.error > 0 {
        "partial"
    } else {
        "ok"
    }
    .into();
    if rep.skipped.locked > 0 {
        rep.note = Some(format!("{} files were in use and were left alone", rep.skipped.locked));
    }
    rep
}

/// 清一個白名單根。回傳 (根存在?, 根讀不到?, 逾時?, 形狀不符被拒?)
#[allow(clippy::too_many_arguments)]
fn clean_root(
    cat: &Category,
    raw: &Path,
    file_rule: Option<(&str, &str)>,
    excl: &Excluder,
    deadline: Instant,
    delete: bool,
    min_age_secs: u64,
    log: &mut Log,
    rep: &mut CleanCategoryReport,
) -> (bool, bool, bool, bool) {
    let cutoff = if min_age_secs > 0 {
        std::time::SystemTime::now().checked_sub(Duration::from_secs(min_age_secs))
    } else {
        None
    };
    let root = match Root::open(raw) {
        Ok(r) => r,
        Err(Reject::Missing) => return (false, false, false, false),
        Err(Reject::Io(e)) => {
            let denied = e.kind() == std::io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(5);
            rep.skipped.add_io(&e);
            log.line(json!({"event":"root_error","id":cat.id,"path":raw.to_string_lossy(),"error":e.to_string()}));
            return (true, denied, false, false);
        }
        Err(r) => {
            rep.skipped.add_reject(&r);
            log.line(json!({"event":"root_refused","id":cat.id,"path":raw.to_string_lossy(),"reason":r.code()}));
            return (true, false, false, false);
        }
    };
    if !safety::root_shape_ok(cat.id, &root.norm) {
        log.line(json!({"event":"root_refused","id":cat.id,"path":show(&root.canon),"reason":"root_shape"}));
        return (true, false, false, true);
    }
    if excl.is_excluded(&root.raw) || excl.is_excluded(&root.canon) || excl.root_is_excluded(&root.canon) {
        rep.skipped.excluded += 1;
        rep.skipped.total += 1;
        log.line(json!({"event":"root_refused","id":cat.id,"path":show(&root.canon),"reason":"excluded"}));
        return (true, false, false, false);
    }

    // 先收集，再逐一驗證、刪除
    let mut files: Vec<PathBuf> = Vec::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    let counts = match file_rule {
        None => scan::walk_tree(&root.raw, excl, deadline, |v| match v {
            Visit::File(p, _) => files.push(p.to_path_buf()),
            Visit::Dir(p) => dirs.push(p.to_path_buf()),
        }),
        Some((prefix, suffix)) => scan::walk_files(&root.raw, prefix, suffix, excl, deadline, |v| {
            if let Visit::File(p, _) = v {
                files.push(p.to_path_buf())
            }
        }),
    };
    rep.skipped.add_walk(&counts);
    let mut timeout = counts.truncated;

    for f in &files {
        if Instant::now() >= deadline {
            timeout = true;
            break;
        }
        // 縮圖類別：刪除當下再確認一次檔名規則
        if let Some((prefix, suffix)) = file_rule {
            let name = f.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            if !(name.starts_with(prefix) && name.ends_with(suffix)) {
                continue;
            }
        }
        match safety::check_file(f, &root, excl) {
            Err(r) => {
                rep.skipped.add_reject(&r);
                log.line(json!({"event":"skipped","path":f.to_string_lossy(),"reason":r.code()}));
            }
            Ok((canon, len)) => {
                if let Some(cut) = cutoff {
                    let recent = fs::symlink_metadata(&canon)
                        .and_then(|m| m.modified())
                        .map(|m| m > cut)
                        .unwrap_or(true); // 讀不到時間 → 當成太新，不刪
                    if recent {
                        rep.skipped.recent += 1;
                        rep.skipped.total += 1;
                        continue;
                    }
                }
                if !delete {
                    rep.files += 1;
                    rep.bytes += len;
                    push_sample(rep, &canon);
                    log.line(json!({"event":"would_delete","path":show(&canon),"bytes":len}));
                    continue;
                }
                match fs::remove_file(&canon) {
                    Ok(()) => {
                        rep.files += 1;
                        rep.bytes += len;
                        push_sample(rep, &canon);
                        log.line(json!({"event":"deleted","path":show(&canon),"bytes":len}));
                    }
                    Err(e) => {
                        rep.skipped.add_io(&e);
                        log.line(json!({"event":"skipped","path":show(&canon),"reason":"io_error","error":e.to_string()}));
                    }
                }
            }
        }
    }

    // 移除已經空掉的子目錄（最深的先），根目錄本身永遠不動
    if delete && !timeout {
        dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
        for d in &dirs {
            if let Ok(canon) = safety::check_dir(d, &root, excl) {
                if fs::remove_dir(&canon).is_ok() {
                    rep.dirs_removed += 1;
                    log.line(json!({"event":"removed_empty_dir","path":show(&canon)}));
                }
                // 非空 / 被使用中的目錄刪不掉是正常的，不算錯誤
            }
        }
    }
    (true, counts.root_denied, timeout, false)
}

fn push_sample(rep: &mut CleanCategoryReport, p: &Path) {
    if rep.sample_paths.len() < SAMPLE_LIMIT {
        rep.sample_paths.push(show(p));
    }
}

/// 給人看的路徑：去掉 canonicalize 加上的 `\\?\` 前綴（實際刪除仍用完整路徑）。
fn show(p: &Path) -> String {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{}", rest)
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s.into_owned()
    }
}

fn status_zh(s: &str) -> &'static str {
    match s {
        "ok" => "完成",
        "partial" => "部分完成（有檔案使用中或權限不足，已略過）",
        "need_admin" => "需要管理員權限",
        "refused_browser_running" => "瀏覽器還開著，這類沒動",
        "refused_root_shape" => "路徑不像預期的位置，安全起見整類拒絕",
        "not_found" => "找不到",
        "unavailable" => "無法執行",
        "timeout" => "到時間上限，還沒清完",
        _ => "",
    }
}

pub fn summary_en(r: &CleanReport) -> String {
    let verb = if r.mode == "delete" { "Deleted" } else { "Dry run (nothing deleted). Would delete" };
    let mut s = format!(
        "{} {} in {} files. scan_id={}.\n",
        verb,
        human_bytes(r.total_bytes),
        r.total_files,
        r.scan_id
    );
    for c in &r.categories {
        s.push_str(&format!(
            "- {}: {} ({} files) [{}]{}{}\n",
            c.label,
            human_bytes(c.bytes),
            c.files,
            c.status,
            if c.skipped_count > 0 { format!(" skipped {}", c.skipped_count) } else { String::new() },
            c.note.as_ref().map(|n| format!(" - {}", n)).unwrap_or_default()
        ));
    }
    if let Some(p) = &r.log_path {
        s.push_str(&format!("Log: {}\n", p));
    }
    s
}

pub fn summary_zh(r: &CleanReport) -> String {
    let head = if r.mode == "delete" {
        "pc-cleaner 清理完成".to_string()
    } else {
        "pc-cleaner 試跑（--dry-run，什麼都沒刪）".to_string()
    };
    let verb = if r.mode == "delete" { "已刪除" } else { "會刪除" };
    let mut s = format!(
        "{}\nscan_id: {}\n{}：{}（{} 個檔案）\n\n",
        head,
        r.scan_id,
        verb,
        human_bytes(r.total_bytes),
        r.total_files
    );
    for c in &r.categories {
        s.push_str(&format!(
            "- {}：{}（{} 個檔案）[{}] {}{}\n",
            c.label_zh,
            human_bytes(c.bytes),
            c.files,
            c.status,
            status_zh(&c.status),
            if c.skipped_count > 0 { format!("；略過 {} 個", c.skipped_count) } else { String::new() }
        ));
        if c.skipped.recent > 0 {
            s.push_str(&format!("    （其中 {} 個是 24 小時內的新暫存檔，刻意保留）\n", c.skipped.recent));
        }
        if r.mode != "delete" {
            for p in c.sample_paths.iter().take(3) {
                s.push_str(&format!("    例：{}\n", p));
            }
        }
    }
    if let Some(p) = &r.log_path {
        s.push_str(&format!("\n完整清單／紀錄：{}\n", p));
    }
    for w in &r.warnings {
        s.push_str(&format!("注意：{}\n", w));
    }
    s
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tmp(name: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let p = std::env::temp_dir().join(format!("pc-cleaner-clean-{}-{}-{}", name, std::process::id(), nanos));
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn base_opts(id: &str, cats: &[&str]) -> CleanOpts {
        CleanOpts {
            scan_id: id.into(),
            categories: cats.iter().map(|s| s.to_string()).collect(),
            dry_run: true,
            max_seconds: 30,
            ..Default::default()
        }
    }

    const ID: &str = "20261205T042933Z-0f30de41";

    #[test]
    fn opts_validation() {
        let mut o = base_opts(ID, &["user_temp"]);
        assert!(validate_opts(&o).is_ok());
        o.dry_run = false;
        assert_eq!(validate_opts(&o).unwrap_err().code, "mode_required");
        o.delete = true;
        o.dry_run = true;
        assert_eq!(validate_opts(&o).unwrap_err().code, "mode_required");
        o.dry_run = false;
        assert!(validate_opts(&o).is_ok());
        o.categories.clear();
        assert_eq!(validate_opts(&o).unwrap_err().code, "categories_required");
        o.categories = vec!["nope".into()];
        assert_eq!(validate_opts(&o).unwrap_err().code, "unknown_category");
        o.categories = vec!["recycle_bin".into()];
        assert_eq!(validate_opts(&o).unwrap_err().code, "confirm_recycle_bin_required");
        o.confirm_recycle_bin = true;
        assert!(validate_opts(&o).is_ok());
        o.categories = vec!["win_temp".into()];
        assert_eq!(validate_opts(&o).unwrap_err().code, "confirm_win_temp_required");
        o.confirm_win_temp = true;
        assert!(validate_opts(&o).is_ok());
        o.categories = vec!["wu_download".into()];
        assert_eq!(validate_opts(&o).unwrap_err().code, "confirm_wu_download_required");
        o.categories = vec!["win_temp".into(), "user_temp".into()];
        assert_eq!(validate_opts(&o).unwrap_err().code, "mixed_system_categories");
        o.scan_id = "../x".into();
        assert_eq!(validate_opts(&o).unwrap_err().code, "bad_scan_id");
        // dry-run 不要求確認旗標，也允許混合
        let o2 = base_opts(ID, &["recycle_bin", "win_temp", "user_temp"]);
        assert!(validate_opts(&o2).is_ok());
    }

    // ------------------------------------------------------------ 沙盒刪除測試（全部在系統暫存區的唯一目錄）

    struct Sandbox {
        base: PathBuf,
        local: PathBuf,
        temp: PathBuf,
        logs: PathBuf,
        roots: Roots,
    }

    fn sandbox(name: &str) -> Sandbox {
        let base = tmp(name);
        let local = base.join("Local");
        let temp = local.join("Temp");
        let logs = base.join("logs");
        fs::create_dir_all(&temp).unwrap();
        fs::create_dir_all(&logs).unwrap();
        let roots = Roots {
            temp: Some(temp.clone()),
            local_app_data: Some(local.clone()),
            system_root: base.join("Windows"),
        };
        Sandbox { base, local, temp, logs, roots }
    }

    fn now() -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
    }

    fn write_snap(sb: &Sandbox, id: &str, at: u64, cats: &[&str], excluded: &[&Path]) {
        let v = serde_json::json!({
            "scan_id": id,
            "scanned_at_unix": at,
            "whitelist_version": snapshot::WHITELIST_VERSION,
            "excluded_dirs": excluded.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>(),
            "categories": cats.iter().map(|c| serde_json::json!({"id": c, "status": "ok"})).collect::<Vec<_>>(),
        });
        fs::write(snapshot::snapshot_path(&sb.logs, id), v.to_string()).unwrap();
    }

    fn put(p: &Path, n: usize) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, vec![0u8; n]).unwrap();
    }

    #[test]
    fn dry_run_lists_but_keeps_everything() {
        let sb = sandbox("dry");
        put(&sb.temp.join("a.tmp"), 100);
        put(&sb.temp.join("sub/b.tmp"), 50);
        write_snap(&sb, ID, now(), &["user_temp"], &[]);
        let o = base_opts(ID, &["user_temp"]);
        let r = run_clean(&o, &sb.roots, Some(&sb.logs), &[], &[], now()).unwrap();
        assert_eq!(r.mode, "dry-run");
        assert_eq!(r.total_files, 2);
        assert_eq!(r.total_bytes, 150);
        assert!(sb.temp.join("a.tmp").exists() && sb.temp.join("sub/b.tmp").exists());
        let log = fs::read_to_string(r.log_path.as_ref().unwrap()).unwrap();
        assert_eq!(log.matches("would_delete").count(), 2);
        assert!(!log.contains("\"deleted\""));
        assert!(summary_zh(&r).contains("什麼都沒刪"));
    }

    #[test]
    fn delete_respects_exclusions_names_links_and_root() {
        let sb = sandbox("del");
        put(&sb.temp.join("a.tmp"), 100);
        put(&sb.temp.join("deep/er/b.tmp"), 10);
        // 排除的 LingChat 資料夾（來自掃描快照）與受保護的名稱
        put(&sb.temp.join("LingChat/data/x.db"), 7);
        put(&sb.temp.join("other/game_data/save.json"), 7);
        put(&sb.temp.join("vector_index_1/v.bin"), 7);
        put(&sb.temp.join("q/game_database.db"), 7);
        // 白名單外的檔案
        let outside = sb.base.join("outside/keep.txt");
        put(&outside, 9);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, sb.temp.join("link-to-outside")).unwrap();
            std::os::unix::fs::symlink(outside.parent().unwrap(), sb.temp.join("dirlink")).unwrap();
        }
        let lingchat = sb.temp.join("LingChat");
        write_snap(&sb, ID, now(), &["user_temp"], &[lingchat.as_path()]);
        let mut o = base_opts(ID, &["user_temp"]);
        o.dry_run = false;
        o.delete = true;
        let r = run_clean(&o, &sb.roots, Some(&sb.logs), &[], &[], now()).unwrap();
        let c = &r.categories[0];
        assert_eq!(c.files, 2, "{:?}", c);
        assert_eq!(c.bytes, 110);
        assert!(!sb.temp.join("a.tmp").exists());
        assert!(!sb.temp.join("deep").exists(), "emptied subdirs are removed");
        assert!(sb.temp.exists(), "the whitelist root itself stays");
        assert!(sb.temp.join("LingChat/data/x.db").exists());
        assert!(sb.temp.join("other/game_data/save.json").exists());
        assert!(sb.temp.join("vector_index_1/v.bin").exists());
        assert!(sb.temp.join("q/game_database.db").exists());
        assert!(outside.exists());
        #[cfg(unix)]
        {
            assert!(fs::symlink_metadata(sb.temp.join("link-to-outside")).is_ok(), "links are not touched");
            assert!(fs::symlink_metadata(sb.temp.join("dirlink")).is_ok());
            assert!(c.skipped.link >= 2);
        }
        assert!(c.skipped.excluded >= 1);
        let log = fs::read_to_string(r.log_path.as_ref().unwrap()).unwrap();
        assert_eq!(log.matches("\"event\":\"deleted\"").count(), 2);
        assert!(log.contains("\"event\":\"end\""));
        assert!(r.log_path.as_ref().unwrap().contains("clean-"));
    }

    #[test]
    fn own_dirs_are_never_touched() {
        let sb = sandbox("own");
        put(&sb.temp.join("tool/pc-cleaner.exe"), 5);
        put(&sb.temp.join("junk"), 5);
        write_snap(&sb, ID, now(), &["user_temp"], &[]);
        let mut o = base_opts(ID, &["user_temp"]);
        o.dry_run = false;
        o.delete = true;
        let own = vec![sb.temp.join("tool")];
        let r = run_clean(&o, &sb.roots, Some(&sb.logs), &own, &[], now()).unwrap();
        assert_eq!(r.total_files, 1);
        assert!(sb.temp.join("tool/pc-cleaner.exe").exists());
    }

    #[test]
    fn scan_id_rules() {
        let sb = sandbox("sid");
        put(&sb.temp.join("a"), 1);
        let mut o = base_opts(ID, &["user_temp"]);
        o.dry_run = false;
        o.delete = true;
        // 沒有快照
        assert_eq!(run_clean(&o, &sb.roots, Some(&sb.logs), &[], &[], now()).unwrap_err().code, "scan_not_found");
        // 過期
        write_snap(&sb, ID, now() - snapshot::MAX_AGE_SECS - 5, &["user_temp"], &[]);
        assert_eq!(run_clean(&o, &sb.roots, Some(&sb.logs), &[], &[], now()).unwrap_err().code, "scan_expired");
        // 類別不在那次掃描裡
        write_snap(&sb, ID, now(), &["thumb_cache"], &[]);
        assert_eq!(
            run_clean(&o, &sb.roots, Some(&sb.logs), &[], &[], now()).unwrap_err().code,
            "category_not_in_scan"
        );
        // 沒有 logs 資料夾
        assert_eq!(run_clean(&o, &sb.roots, None, &[], &[], now()).unwrap_err().code, "logs_unavailable");
        assert!(sb.temp.join("a").exists(), "nothing deleted on any refusal");
    }

    #[test]
    fn browser_running_refuses_category() {
        let sb = sandbox("br");
        let cache = sb.local.join("Google/Chrome/User Data/Default/Cache/data_0");
        put(&cache, 20);
        let cookies = sb.local.join("Google/Chrome/User Data/Default/Cookies");
        put(&cookies, 20);
        write_snap(&sb, ID, now(), &["chrome_cache"], &[]);
        let mut o = base_opts(ID, &["chrome_cache"]);
        o.dry_run = false;
        o.delete = true;
        let r = run_clean(&o, &sb.roots, Some(&sb.logs), &[], &["chrome"], now()).unwrap();
        assert_eq!(r.categories[0].status, "refused_browser_running");
        assert!(cache.exists());
        // 瀏覽器關掉後：只刪 Cache，不碰 Cookies
        let r = run_clean(&o, &sb.roots, Some(&sb.logs), &[], &[], now() + 1).unwrap();
        assert_eq!(r.categories[0].status, "ok");
        assert!(!cache.exists());
        assert!(cookies.exists());
    }

    #[test]
    fn thumbnails_only_matching_files() {
        let sb = sandbox("thumb");
        let ex = sb.local.join("Microsoft/Windows/Explorer");
        put(&ex.join("thumbcache_96.db"), 30);
        put(&ex.join("iconcache_16.db"), 30);
        put(&ex.join("ExplorerStartupLog.etl"), 30);
        put(&sb.temp.join("unrelated.tmp"), 30);
        write_snap(&sb, ID, now(), &["thumb_cache", "user_temp"], &[]);
        let mut o = base_opts(ID, &["thumb_cache"]);
        o.dry_run = false;
        o.delete = true;
        let r = run_clean(&o, &sb.roots, Some(&sb.logs), &[], &[], now()).unwrap();
        assert_eq!(r.total_files, 1);
        assert!(!ex.join("thumbcache_96.db").exists());
        assert!(ex.join("iconcache_16.db").exists());
        assert!(ex.join("ExplorerStartupLog.etl").exists());
        assert!(sb.temp.join("unrelated.tmp").exists(), "only listed categories are cleaned");
    }

    #[test]
    fn unexpected_root_shape_is_refused() {
        let sb = sandbox("shape");
        let weird = sb.base.join("Documents");
        put(&weird.join("important.docx"), 10);
        let roots = Roots { temp: Some(weird.clone()), ..sb.roots.clone() };
        write_snap(&sb, ID, now(), &["user_temp"], &[]);
        let mut o = base_opts(ID, &["user_temp"]);
        o.dry_run = false;
        o.delete = true;
        let r = run_clean(&o, &roots, Some(&sb.logs), &[], &[], now()).unwrap();
        assert_eq!(r.categories[0].status, "refused_root_shape");
        assert!(weird.join("important.docx").exists());
    }

    #[cfg(not(windows))]
    #[test]
    fn recycle_bin_unavailable_off_windows() {
        let sb = sandbox("rb");
        write_snap(&sb, ID, now(), &["recycle_bin"], &[]);
        let mut o = base_opts(ID, &["recycle_bin"]);
        o.dry_run = false;
        o.delete = true;
        o.confirm_recycle_bin = true;
        let r = run_clean(&o, &sb.roots, Some(&sb.logs), &[], &[], now()).unwrap();
        assert_eq!(r.categories[0].status, "unavailable");
    }

    #[test]
    fn json_output_is_ascii() {
        let sb = sandbox("json");
        put(&sb.temp.join("中文檔名.tmp"), 3);
        write_snap(&sb, ID, now(), &["user_temp"], &[]);
        let o = base_opts(ID, &["user_temp"]);
        let r = run_clean(&o, &sb.roots, Some(&sb.logs), &[], &[], now()).unwrap();
        let js = crate::report::to_ascii_json(&r, false);
        assert!(js.is_ascii());
        let v: serde_json::Value = serde_json::from_str(&js).unwrap();
        assert_eq!(v["total_files"], 1);
        assert!(fs::read_to_string(r.log_path.unwrap()).unwrap().is_ascii());
    }

    #[test]
    fn two_runs_in_same_second_get_separate_logs() {
        let sb = sandbox("twice");
        write_snap(&sb, ID, now(), &["user_temp"], &[]);
        let mut o = base_opts(ID, &["user_temp"]);
        o.dry_run = false;
        o.delete = true;
        let t = now();
        let a = run_clean(&o, &sb.roots, Some(&sb.logs), &[], &[], t).unwrap();
        let b = run_clean(&o, &sb.roots, Some(&sb.logs), &[], &[], t).unwrap();
        assert_ne!(a.log_path, b.log_path);
        assert!(show(Path::new(r"\\?\C:\x")) == r"C:\x");
    }

    #[test]
    fn recent_temp_files_are_kept() {
        let sb = sandbox("age");
        let old = sb.temp.join("old.tmp");
        let new = sb.temp.join("new.tmp");
        put(&old, 10);
        put(&new, 10);
        let two_days = SystemTime::now() - Duration::from_secs(2 * 86_400);
        fs::File::options().write(true).open(&old).unwrap().set_modified(two_days).unwrap();
        write_snap(&sb, ID, now(), &["user_temp"], &[]);
        let mut o = base_opts(ID, &["user_temp"]);
        o.dry_run = false;
        o.delete = true;
        o.temp_min_age_secs = 86_400;
        let r = run_clean(&o, &sb.roots, Some(&sb.logs), &[], &[], now()).unwrap();
        assert_eq!(r.total_files, 1);
        assert_eq!(r.categories[0].skipped.recent, 1);
        assert_eq!(r.categories[0].status, "ok", "recent files are not an error");
        assert!(!old.exists());
        assert!(new.exists());
    }
}
