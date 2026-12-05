# Changelog

## 0.2.0 — 2026-12-05

### Added
- `pc-cleaner clean` command: `--scan-id ID --categories ... (--dry-run | --delete)`.
  - Requires a saved scan that is at most 30 minutes old, made with the same whitelist version, and
    that included every requested category.
  - Every file is re-validated right before deletion (canonical path, no links/reparse points, still
    under the whitelisted root, not excluded, no protected names).
  - Whitelist roots must match the expected shape for their category, or the category is refused.
  - Locked / in-use and read-only files are skipped and counted.
  - `user_temp` / `win_temp`: files modified in the last 24 hours are kept.
  - Browser caches are refused while that browser is running. No process is ever killed.
  - Recycle Bin is emptied with `SHEmptyRecycleBinW`, only with `--confirm-recycle-bin`.
  - `win_temp` / `wu_download` need `--confirm-win-temp` / `--confirm-wu-download` and must be cleaned
    in a separate call from other categories.
  - `--dry-run` lists exactly what would be deleted.
  - JSON-lines logs (`dryrun-*.jsonl` / `clean-*.jsonl`) with every path, bytes freed, skips and errors.
    `--delete` refuses to run without a log file.
- Plugin tool `pc_cleaner_clean(scan_id, categories, dry_run, user_confirmed, confirm_recycle_bin,
  confirm_win_temp, confirm_wu_download)`. Requests UAC only for `win_temp` / `wu_download` deletes.
- Scan snapshots now record `scanned_at_unix` and `whitelist_version`; scans also exclude the helper's
  own folder and log folder.
- English and Chinese READMEs, design spec under `docs/`, plugin tests under `tests/`.

### Changed
- Error output from the helper now includes a machine-readable `code`.
- Scan snapshots are created with create-new (never overwritten).
- Plugin manifest: name, description and author updated; example paths are generic.

## 0.1.0

- First version: read-only `scan` that reports sizes per category and saves a snapshot. No deletion code.
- Plugin tool `pc_cleaner_scan`.
