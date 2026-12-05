# pc_cleaner — a careful PC cleaner plugin for LingChat

[中文說明 (README.zh-TW.md)](README.zh-TW.md)

`pc_cleaner` lets your LingChat character scan the PC for common junk files and, **only after you
explicitly agree**, delete them. It is a small cleanup tool with a deliberately narrow scope.

It has two parts:

| Part | What it is |
| --- | --- |
| `plugin/pc_cleaner/` | The LingChat plugin (Python, runs in LingChat's sandbox). It never touches files itself. It builds a fixed command line and hands it to LingChat's built-in `execute_command` tool, which always shows you an approval dialog first. |
| `pc-cleaner/` | The helper program `pc-cleaner.exe` (Rust, Windows). It does the actual scanning and deleting, with every safety check described below. |

Version: **0.2.0** (scan + clean). See [CHANGELOG.md](CHANGELOG.md).

## What it can clean

Fixed whitelist. Nothing outside these locations is ever read for cleaning or deleted.

| Category id | Location | Notes |
| --- | --- | --- |
| `user_temp` | `%TEMP%` | Only files last modified more than 24 hours ago |
| `win_temp` | `%SystemRoot%\Temp` | Needs admin (UAC). Separate confirmation. Files older than 24 hours only |
| `thumb_cache` | `%LOCALAPPDATA%\Microsoft\Windows\Explorer\thumbcache_*.db` | Only files matching that pattern. Windows rebuilds them |
| `wu_download` | `%SystemRoot%\SoftwareDistribution\Download` | Needs admin (UAC). Separate confirmation |
| `recycle_bin` | Current user's Recycle Bin (all drives) | Emptied with `SHEmptyRecycleBinW`. **Irreversible.** Separate confirmation |
| `chrome_cache` / `edge_cache` | `...\User Data\Default` and `Profile N` → `Cache`, `Code Cache`, `GPUCache`, `ShaderCache`, `GrShaderCache`, `Service Worker\CacheStorage` | Refused while the browser is running |
| `firefox_cache` | `%LOCALAPPDATA%\Mozilla\Firefox\Profiles\*\cache2`, `startupCache` | Refused while Firefox is running |

## What it never touches

- Anything outside the whitelist above.
- The LingChat data folder (pass it as `lingchat_data_dir` in the plugin settings; it becomes an
  `--exclude`), plus any path whose name is `game_data`, starts with `vector_index`, or is
  `game_database.db`, wherever it appears.
- The folder that `pc-cleaner.exe` itself lives in, and its own log folder.
- Browser cookies, passwords, history, bookmarks, extensions, `Login Data`, `Cookies`, etc. Only the
  cache folders listed above are cleaned, and only in `Default` / `Profile N` profiles.
- Symbolic links, junctions and other reparse points are never followed and never deleted.
- Running processes. The helper **never kills a process**; if a browser is open, that browser's cache
  category is refused and you are asked to close it.
- Files that are locked / in use are skipped and counted, not forced.

## Safety model

1. **Scan first.** `pc_cleaner_scan` is read-only. It reports sizes per category and saves a snapshot
   with a `scan_id` to `%LOCALAPPDATA%\LingChat-pc-cleaner\logs\scan-<id>.json`.
2. **Explicit consent in chat.** The tool description tells the character to list categories and sizes
   and get your explicit yes. `recycle_bin`, `win_temp` and `wu_download` each need their own separate
   yes (`confirm_*` flags). Real deletion also needs `user_confirmed=true`.
3. **Host approval dialog.** Every helper run goes through LingChat's `execute_command`, which shows an
   approval dialog (clean commands contain `--delete`, so LingChat shows its delete-approval variant).
   Keep LingChat's command access mode on **Manual** (the default) if you want this dialog.
4. **Helper-side checks** (in `pc-cleaner.exe`, cannot be bypassed by the plugin or the model):
   - `clean` requires `--dry-run` or `--delete`, an explicit `--categories` list, and a `scan_id` from a
     saved scan that is **at most 30 minutes old**, made by the same whitelist version, and that
     included every requested category.
   - Paths to delete are regenerated from the whitelist at clean time; nothing is read from the
     snapshot file.
   - Each whitelist root must canonicalize to a path that looks like that category
     (e.g. `...\Windows\Temp`), otherwise the whole category is refused.
   - **Every file is re-validated right before deletion**: no link / reparse point, still inside the
     root after canonicalization, not the root itself, not excluded, no protected name in the path.
     The canonical path is what gets deleted.
   - Emptied sub-folders are removed with `remove_dir` (only works on empty folders). The root folder
     itself is never removed. There is no recursive delete anywhere in the code.
   - `win_temp` / `wu_download` must be cleaned in a separate call from other categories, and only those
     calls request UAC elevation.
   - `--delete` refuses to run if it cannot create its log file.
5. **Logs.** Every run writes a JSON-lines log (`dryrun-*.jsonl` / `clean-*.jsonl`) next to the scan
   snapshots, listing each deleted (or would-be-deleted) path, bytes, skips and errors.

## Install

1. Download from the GitHub Release: `pc-cleaner.exe` and `pc_cleaner-plugin-v0.2.0.zip`. Check them
   against `SHA256SUMS.txt` (PowerShell: `Get-FileHash .\pc-cleaner.exe -Algorithm SHA256`).
2. Put `pc-cleaner.exe` in a folder of your choice, e.g. `D:\Tools\pc-cleaner\`. The path must not
   contain `" % ^ & | < >`.
3. In LingChat: **Settings → Plugins → Import plugin from archive**, choose the zip. Imported plugins
   start disabled: enable **pc_cleaner**.
   (Updating from an older version: importing with "overwrite" also resets the plugin's settings. You
   can instead copy `manifest.toml` and `main.py` over `data\plugins\pc_cleaner\` to keep them.)
4. Plugin settings:
   - `helper_path`: full path to `pc-cleaner.exe` (file name must be exactly `pc-cleaner.exe`).
   - `lingchat_data_dir` (recommended): your LingChat `data` folder.
5. Make sure plugin tools are allowed for your character (Settings → Tools → plugin tools ticked).
   This plugin needs LingChat **desktop** (`execute_command` is desktop-only).

## Try it safely

1. Ask the character to scan, then ask for a **dry run** ("try it first, don't delete"). Check the
   result and the `dryrun-*.jsonl` log.
2. First real delete: **thumbnail cache only**. Windows simply rebuilds it.
3. Then the rest, one by one. Close browsers before cleaning their caches. Recycle Bin and Windows
   folders each get their own question.

You can also run the helper yourself in a terminal:

```
pc-cleaner.exe scan
pc-cleaner.exe clean --scan-id <id from scan> --categories thumb_cache --dry-run
pc-cleaner.exe clean --scan-id <id> --categories thumb_cache --delete
```

## Build from source

Requires Rust (stable). On Windows:

```
cd pc-cleaner
cargo test
cargo build --release
```

The exe is at `pc-cleaner\target\release\pc-cleaner.exe`.

Cross-compiling from Linux (how the release binary is built):

```
rustup target add x86_64-pc-windows-gnu
sudo apt install mingw-w64
cd pc-cleaner
cargo build --release --target x86_64-pc-windows-gnu
```

The release binary was built with
`RUSTFLAGS="--remap-path-prefix=$HOME/.cargo/registry/src=/cargo-registry --remap-path-prefix=$PWD=/pc-cleaner"`
so no build-machine paths end up in the exe. Exact byte-for-byte reproduction is not guaranteed
(toolchain versions differ); build it yourself if you want to be sure what you run.

`pc-cleaner/.cargo/config.toml` sets the MinGW linker for that target. Dependencies: `serde`,
`serde_json` only.

Plugin tests (CPython, with a fake LingChat context; nothing is executed):

```
python3 -m unittest discover -s tests
```

The Rust tests that delete files only do so inside unique folders under the system temp directory.

## Limitations

- **It uses the host command channel.** The plugin cannot touch files from LingChat's Python sandbox
  (by design), so it runs an external exe through `call_tool("execute_command", ...)`. That channel is
  powerful; this plugin only ever sends the fixed command shapes shown in `main.py`, and only whitelisted
  values (category ids, a strictly formatted `scan_id`, booleans and your configured paths) end up in it.
  You still see and approve every command in LingChat's dialog.
- It ships an external binary. Build it yourself from `pc-cleaner/` if you prefer.
- Windows only (desktop LingChat). 64-bit for the Recycle Bin feature.
- The UAC path relies on LingChat's elevated `execute_command` mode. If elevation runs as a *different*
  Windows account, that account's `%LOCALAPPDATA%` won't have your scan, and the clean is refused
  (`scan_not_found`).
- Locked files (e.g. thumbnail databases in use by Explorer, temp files of running apps) are skipped,
  so the freed size can be smaller than the scan.
- Read-only files are skipped (counted as "denied"); attributes are never changed.
- Deletion is permanent (files are not sent to the Recycle Bin).
- Tested with unit tests on Linux and end-to-end under Wine. Please try the dry run first on your machine.

## License

AGPL-3.0, the same license as [LingChat](https://github.com/SlimeBoyOwO/LingChat). See [LICENSE](LICENSE).
