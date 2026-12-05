# pc_cleaner：LingChat 的謹慎型電腦清理插件

[English README](README.en.md)

讓 LingChat 的角色幫你掃描電腦裡常見的垃圾檔案，並且**只在你明確同意之後**才刪除。
它是一個小型清理工具，範圍刻意做得很窄。

由兩部分組成：

| 部分 | 說明 |
| --- | --- |
| `plugin/pc_cleaner/` | LingChat 插件（Python，在 LingChat 沙箱裡跑）。它自己不碰任何檔案，只組出固定格式的命令，交給 LingChat 內建的 `execute_command`，宿主一定會先彈窗讓你確認。 |
| `pc-cleaner/` | 助手程式 `pc-cleaner.exe`（Rust，Windows）。真正的掃描、刪除和下面所有安全檢查都在這裡。 |

版本：**0.2.0**（掃描 + 清理）。變動見 [CHANGELOG.md](CHANGELOG.md)。

## 能清哪些東西

固定白名單，白名單以外的地方一律不碰。

| 類別 id | 位置 | 說明 |
| --- | --- | --- |
| `user_temp` 使用者暫存 | `%TEMP%` | 只刪最後修改超過 24 小時的檔案 |
| `win_temp` Windows 暫存 | `%SystemRoot%\Temp` | 要管理員權限（UAC），要單獨確認；同樣只刪超過 24 小時的 |
| `thumb_cache` 縮圖快取 | `%LOCALAPPDATA%\Microsoft\Windows\Explorer\thumbcache_*.db` | 只刪符合這個檔名的檔案，Windows 會自己重建 |
| `wu_download` Windows Update 下載暫存 | `%SystemRoot%\SoftwareDistribution\Download` | 要管理員權限（UAC），要單獨確認 |
| `recycle_bin` 資源回收筒 | 目前使用者所有磁碟的資源回收筒 | 用 `SHEmptyRecycleBinW` 清空，**清了救不回來**，要單獨確認 |
| `chrome_cache` / `edge_cache` | `User Data\Default`、`Profile N` 底下的 `Cache`、`Code Cache`、`GPUCache`、`ShaderCache`、`GrShaderCache`、`Service Worker\CacheStorage` | 瀏覽器開著就整類拒絕 |
| `firefox_cache` | `%LOCALAPPDATA%\Mozilla\Firefox\Profiles\*\cache2`、`startupCache` | Firefox 開著就整類拒絕 |

## 絕對不碰的東西

- 白名單以外的任何位置。
- LingChat 的 data 資料夾（在插件設定填 `lingchat_data_dir`，會變成 `--exclude`）；另外不論在哪裡，
  名稱是 `game_data`、以 `vector_index` 開頭、或叫 `game_database.db` 的路徑都會跳過。
- `pc-cleaner.exe` 自己所在的資料夾，以及它的紀錄資料夾。
- 瀏覽器的 Cookie、密碼、歷史、書籤、擴充功能、`Login Data`、`Cookies` 等。只清上表列的快取資料夾，
  而且只在 `Default` / `Profile N` 這兩種設定檔裡。
- 符號連結、junction 等 reparse point：不跟進、不刪除。
- 正在執行的程式：助手**永遠不會結束任何行程**。瀏覽器開著時只會拒絕清它的快取，請你自己關掉。
- 被鎖住 / 使用中的檔案：略過並計數，不會強制刪除。

## 安全機制

1. **先掃描。** `pc_cleaner_scan` 只讀，回報每一類的大小，並把結果存成快照
   `%LOCALAPPDATA%\LingChat-pc-cleaner\logs\scan-<id>.json`（`scan_id`）。
2. **對話中明確同意。** 工具說明要求角色先列出類別和大小、等你明確說好。`recycle_bin`、`win_temp`、
   `wu_download` 每一項都要再單獨問一次（`confirm_*` 參數），真的刪除還要 `user_confirmed=true`。
3. **宿主確認彈窗。** 每次執行助手都經過 LingChat 的 `execute_command`，會跳出確認視窗
   （清理命令含 `--delete`，LingChat 會用「刪除確認」那種彈窗）。想保留這個彈窗，命令權限請維持預設的**手動**。
4. **助手端檢查**（在 `pc-cleaner.exe` 裡，插件或模型都繞不過）：
   - `clean` 必須指定 `--dry-run` 或 `--delete`、明確的 `--categories`，以及一個 **30 分鐘內**、
     同一白名單版本、而且包含這些類別的掃描 `scan_id`。
   - 要刪的路徑在清理當下由白名單重新產生，不會從快照檔讀路徑。
   - 每個白名單根目錄 canonicalize 之後必須「長得像」該類別（例如 `...\Windows\Temp`），不像就整類拒絕。
   - **每個檔案在刪除前一刻重新驗證**：不是連結 / reparse point、canonicalize 後仍在根目錄底下、
     不是根目錄本身、沒被排除、路徑裡沒有受保護的名稱；實際刪除的是 canonical 路徑。
   - 清空後的子資料夾用 `remove_dir` 移除（只能刪空資料夾），根目錄本身永遠保留。程式裡沒有任何遞迴刪除。
   - `win_temp` / `wu_download` 必須跟其他類別分開清，而且只有這種呼叫才會要求 UAC。
   - `--delete` 如果寫不了紀錄檔就拒絕執行。
5. **紀錄檔。** 每次執行都會在快照旁寫一份 JSON Lines 紀錄（`dryrun-*.jsonl` / `clean-*.jsonl`），
   列出每個刪掉（或試跑時會刪）的路徑、大小、略過的原因和錯誤。

## 安裝

1. 從 GitHub Release 下載 `pc-cleaner.exe` 和 `pc_cleaner-plugin-v0.2.0.zip`，用 `SHA256SUMS.txt` 核對
   （PowerShell：`Get-FileHash .\pc-cleaner.exe -Algorithm SHA256`）。
2. 把 `pc-cleaner.exe` 放到你想放的資料夾，例如 `D:\Tools\pc-cleaner\`。路徑不能含 `" % ^ & | < >`。
3. LingChat：**設定 → 插件 → 從壓縮包導入插件**，選那個 zip。導入後插件預設是關閉的，請開啟 **pc_cleaner**。
   （從舊版更新：選「覆蓋」導入會連插件設定一起清掉；想保留設定，可以改成直接把 `manifest.toml` 和 `main.py`
   複製覆蓋到 `data\plugins\pc_cleaner\`。）
4. 插件設定：
   - `helper_path`：`pc-cleaner.exe` 的完整路徑（檔名必須剛好是 `pc-cleaner.exe`）。
   - `lingchat_data_dir`（建議填）：你的 LingChat `data` 資料夾。
5. 確認角色可以用插件工具（設定 → 工具 → 「插件工具」有勾）。需要 LingChat **桌面版**（`execute_command` 只有桌面版有）。

## 安全測試步驟（請照順序）

### 第 0 步：確認版本

- 終端機執行 `pc-cleaner.exe --version`，應該顯示 `pc-cleaner 0.2.0`。
- LingChat 插件頁的 pc_cleaner 版本應該是 0.2.0，而且有兩個工具：`pc_cleaner_scan`、`pc_cleaner_clean`。

### 第 1 步：試跑（dry-run，什麼都不刪）

1. 跟角色說：「幫我掃描一下電腦的垃圾檔案」。宿主彈窗 → 確認。角色會回報每一類的大小。
2. 接著說：「先試跑看看清縮圖快取和暫存會刪什麼，不要真的刪」。宿主彈窗 → 確認命令裡是
   `--dry-run`、**沒有** `--delete` → 確認。
3. 角色會說每一類「會刪」多少。數字可能比掃描小：使用中的檔案和 24 小時內的新暫存檔不會刪，這是正常的。
4. 打開 `%LOCALAPPDATA%\LingChat-pc-cleaner\logs\`，看最新的 `dryrun-*.jsonl`，裡面每一行
   `"would_delete"` 都是一個會被刪的檔案。確認裡面沒有你不想刪的東西。

也可以不透過角色，自己在終端機跑：

```
pc-cleaner.exe scan
pc-cleaner.exe clean --scan-id <掃描印出的 scan_id> --categories thumb_cache,user_temp --dry-run
```

### 第 2 步：第一次真的刪：只刪縮圖快取

1. 重新掃描（scan_id 只有 30 分鐘有效）。
2. 跟角色說：「只清縮圖快取」。角色應該先告訴你大小並問你要不要清 → 你說「好」。
3. 宿主會跳「刪除確認」彈窗，命令裡應該是 `--categories thumb_cache --delete` → 確認。
4. 很多 `thumbcache_*.db` 正被檔案總管使用，會被「略過」，這是正常的。
5. 檢查：最新的 `clean-*.jsonl` 裡 `"deleted"` 的路徑都在 `...\Microsoft\Windows\Explorer\`、檔名都是
   `thumbcache_*.db`。打開有圖片的資料夾，縮圖會重新產生。

### 第 3 步：其他類別（一次一類，慢慢來）

- 使用者暫存：「清使用者暫存」。
- 瀏覽器快取：**先關掉瀏覽器**（包括背景執行的），再說「清 Chrome 快取」。瀏覽器開著時會被拒絕，什麼都不會動。
  只清快取，不會登出、不會刪密碼或歷史。
- 資源回收筒：角色會單獨再問一次。**清了救不回來**，先確認裡面沒有要救的東西。
- Windows 暫存 / Windows Update 下載暫存：角色會單獨問、而且要分開一次清；宿主彈窗後還會跳 Windows 的 UAC。
  Windows Update 正在下載或安裝更新時，請不要清 `wu_download`。

## 從原始碼建置

需要 Rust（stable）。在 Windows 上：

```
cd pc-cleaner
cargo test
cargo build --release
```

exe 在 `pc-cleaner\target\release\pc-cleaner.exe`。

在 Linux 交叉編譯（Release 的 exe 就是這樣建的）：

```
rustup target add x86_64-pc-windows-gnu
sudo apt install mingw-w64
cd pc-cleaner
cargo build --release --target x86_64-pc-windows-gnu
```

Release 的 exe 建置時加了
`RUSTFLAGS="--remap-path-prefix=$HOME/.cargo/registry/src=/cargo-registry --remap-path-prefix=$PWD=/pc-cleaner"`，
避免 exe 裡出現建置機器的路徑。工具鏈版本不同時不保證位元完全相同；想確定自己跑的是什麼，就自己建置。

`pc-cleaner/.cargo/config.toml` 已設定這個目標用 MinGW 連結器。依賴只有 `serde`、`serde_json`。

插件測試（CPython，用假的 LingChat ctx，不會執行任何命令）：

```
python3 -m unittest discover -s tests
```

Rust 測試裡會刪檔的部分，只在系統暫存區底下每次新建的唯一資料夾裡進行。

## 限制

- **使用宿主的命令通道。** LingChat 的 Python 沙箱刻意不讓插件碰檔案，所以這個插件透過
  `call_tool("execute_command", ...)` 執行外部 exe。這個通道權限很大；本插件只會送出 `main.py`
  裡那幾種固定格式的命令，能進到命令裡的只有寫死的類別 id、格式嚴格檢查的 `scan_id`、true/false，
  以及你自己設定的路徑。每一條命令你都會在 LingChat 的彈窗裡看到並確認。
- 需要另外下載一個 exe；不放心可以自己從 `pc-cleaner/` 建置。
- 只支援 Windows（LingChat 桌面版）；清空資源回收筒需要 64 位元。
- UAC 依賴 LingChat 的提權模式。如果提權後是**另一個** Windows 帳號，那個帳號的 `%LOCALAPPDATA%`
  沒有你的掃描紀錄，清理會被拒絕（`scan_not_found`）。
- 使用中的檔案會略過，所以實際釋放的空間可能比掃描少。
- 唯讀檔案會略過（算在「權限不足」），不會修改檔案屬性。
- 刪除是永久的（不會丟進資源回收筒）。
- 目前在 Linux 上跑單元測試、在 Wine 下跑過端對端測試。請先在你的電腦上試跑。

## 授權

AGPL-3.0，跟 [LingChat](https://github.com/SlimeBoyOwO/LingChat) 相同。見 [LICENSE](LICENSE)。
