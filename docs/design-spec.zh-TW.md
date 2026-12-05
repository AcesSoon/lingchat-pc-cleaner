# LingChat 電腦清理插件功能規格（pc_cleaner）

> 這是 pc_cleaner 最初的設計規格（v0.1 撰寫時）。實際行為以程式碼與 README 為準；兩者不同時，以程式碼為準。v0.2 的變動見 CHANGELOG.md。


- 版本：v0.1（討論後初稿）
- 日期：2026-12-05（澳洲東部時間 Australia/Sydney）
- 對齊原始碼：LingChat 0.6.0beta1，原始碼路徑以 `<LingChat 原始碼>` 表示
- 狀態：先討論、後動手。本文件是規格，不是成品程式碼。
- 範圍：Windows 桌面版。Android / iOS 不做（見 §4）。

你跟她說「幫我清一下電腦」，她先掃描、按類別回報大概能清多少（例如「暫存檔 3.2 GB、Chrome 快取 1.1 GB」），你確認之後才刪。預設是空跑（dry-run），刪之前會再問一次。

---

## 1. 目標

讓角色用自然對話幫你做「安全清理」，而且只清事先寫死的白名單目錄。

具體要做到：

1. 掃描白名單類別，回報每一類的大小與檔案數。
2. 你說「好」或指定要清哪些類別之後，才真正刪。
3. 正在使用、被鎖住的檔案直接跳過，整次清理不要因為一兩個檔案失敗就中止。
4. 清完後告訴你釋放了多少空間、跳過了哪些、寫一份紀錄。
5. 瀏覽器還開著時，先提醒你關掉再清快取。
6. 絕對不碰 LingChat 的記憶與資料目錄。

## 2. 非目標（這版明確不做）

- 不清登錄檔（風險高、好處很小）。
- 不刪瀏覽器的 Cookie、密碼、歷史、書籤、登入狀態、Local Storage、IndexedDB。
- 不自動點確認、不靜默提權、不把 LingChat 長期開成系統管理員。
- 不上架官方創意工坊（見 §4：這套做法會走宿主的命令通道，指南寫明不適合上傳工坊）。
- 不做 macOS / Linux / 手機清理。
- 不殺行程、不重開 Explorer、不關 Windows Update 服務。檔案被鎖就跳過。

---

## 3. 使用流程

1. 你說類似「幫我清一下電腦」「電腦是不是該清理了」「看看暫存佔了多少」。
2. 角色呼叫工具 `pc_cleaner_scan`。宿主預設會彈「命令」確認窗（`chat:command_approval`），你點允許後才開始掃。
3. 掃描結果回到角色手上。她用自己的語氣回報每一類有多大，並註明：
   - 哪一類因為權限不足掃不到（例如 `C:\Windows\Temp`），需要的話稍後再走 UAC；
   - 哪個瀏覽器還開著，快取可能掃不全、也不該現在刪。
4. 她停下來等你確認。沒有你的明確同意，不得呼叫清理工具。
5. 你說「好，清吧」「只清暫存和瀏覽器」「Windows 更新那些先不要」。
6. 角色呼叫 `pc_cleaner_clean`，帶上這次掃描的 `scan_id`、你選的類別，以及 `confirm=true`。命令列必須帶 `--delete`，讓宿主走更嚴的刪除確認窗（`chat:command_delete_approval`）。
7. 你再點一次允許（若該類需要管理員，還會再跳 Windows UAC）。助手這時才刪白名單裡的內容。
8. 她回報：釋放了多少、刪了多少、跳過多少（鎖定／權限／符號連結）、紀錄寫在哪裡。

若掃描已超過 30 分鐘，或你中間改過要清的範圍，必須先重新掃描，舊的 `scan_id` 作廢。

---

## 4. 為什麼不能「只寫一個 Python 插件就直接刪檔」

LingChat 的官方插件是 **Python**，目錄放在 `data/plugins/<id>/`，用 `manifest.toml` 宣告，腳本入口是 `run(ctx)`。這些都來自 `docs/plugin-dev-guide.md` 與 `crates/ling-chat-plugins`。

但插件腳本本身**碰不到** Windows 暫存目錄。來源如下（皆出自原始碼／官方指南，不是猜測）：

| 限制 | 來源 | 對這個插件的影響 |
| --- | --- | --- |
| 禁止匯入 `os`、`subprocess`、`shutil`、`pathlib`、`ctypes`、`sysconfig` | 指南「沙箱與限制」；`python_backend.rs` 把這些模組在 `sys.modules` 設成 `None` | 腳本不能自己走檔案系統、不能自己開子行程 |
| 腳本不能直接寫檔、開行程、載入系統函式庫；讀檔只剩 `read_data_file`，且只能讀 manifest `read` 宣告過的 `data/` 子目錄 | 同上 | 不能用 Python 去掃 `%TEMP%` 或刪快取 |
| 內建檔案工具（`list_files` / `read_file` / `write_file` / `delete_file` 等）預設鎖在 `data/` | 指南「文件（受文件沙箱限制，默认 `data/`）」；`FileTools::sanitize`（`file_tools.rs`） | 即使用 `ctx["call_tool"]("delete_file", …)`，預設也刪不到系統暫存 |
| `delete_file` 只能刪檔、不能刪目錄 | 指南；`FileTools::remove_file` | 即便開了「允許任意路徑」，也清不掉整個快取資料夾 |
| 「允許任意路徑」是全域設定（`ToolAccessMode::FullAccess` / 舊的 `file_ops_allow_any_path`），預設關閉；行動版強制關閉 | `settings.rs`、`file_tools.rs` | 不該為了這個插件去開這麼大的權限 |
| 插件單次 `timeout_ms` 上限 120000（2 分鐘） | `manifest.rs` 的 `MAX_TIMEOUT_MS`；指南 | 若在插件裡同步等待「審批 120 秒 + 長時間掃描」，可能被外層超時殺掉 |
| `execute_command` **只在桌面端註冊** | 指南「命令（仅桌面端）」；行動版會關掉 command 組 | 手機 APK 這版做不到系統清理 |

指南也寫了：`call_tool` 是受信任通道，可碰到含寫入的工具；「當然不是没有跳过沙箱的方法，但是最好还是别用哦（不然禁止上传官方创意工坊）」。本插件若要清電腦，就必須走這條受信任通道，所以定位是**給你自己用的桌面插件**，不要上傳官方工坊。

**最小可做的作法：** 用 Rust 寫一個只認白名單的命令列助手（這也是你練 Rust 的主戰場），Python 插件只負責跟角色對接，並且用固定指令去呼叫 `execute_command`。不要讓模型自己拼 shell。

---

## 5. 架構

分兩層，責任分開。

```
你說話
  → 角色（Function Calling / Tool RAG）
    → Python 插件工具 pc_cleaner_scan / pc_cleaner_clean
         （data/plugins/pc_cleaner/，run(ctx)）
      → ctx["call_tool"]("execute_command", { 固定命令… })
           宿主彈窗確認（必要時再加 UAC）
        → Rust CLI：pc-cleaner.exe
             只掃 / 只刪硬編碼白名單，輸出 JSON
      → 工具結果回到角色，她用自然語言講給你聽
```

### 5.1 Rust 助手（`pc-cleaner.exe`）

獨立 crate（本 repo 的 `pc-cleaner/`），不需要改 LingChat 本體。exe 放在任何位置都可以，插件設定裡填絕對路徑即可。

子命令：

- `pc-cleaner scan [--json] [--categories user_temp,chrome_cache,…]`
- `pc-cleaner clean --delete --scan-id <id> [--categories …] [--json]`
- `pc-cleaner categories`（列出白名單類別，方便手動測試）

硬性規定：

- `clean` **必須**帶 `--delete`。少這個旗標就只准空跑，或直接拒絕。帶 `--delete` 是故意的：宿主的 `command_may_delete_files`（`skill_files.rs`）會把指令裡的 `--delete` 當成刪除命令，改走 `chat:command_delete_approval`，而不是一般的 `chat:command_approval`。
- 助手自己再檢查一遍白名單、LingChat 排除、符號連結、scan_id。宿主彈窗不是唯一防線。
- 標準輸出只走一份 JSON（給插件解析）。人類看得懂的摘要寫到 stderr 或紀錄檔，避免把日誌跟結果混在 stdout。
- 不要接受「任意路徑」參數。最多接受「類別 id 列表」。模型就算胡謅路徑，助手也不該理。

### 5.2 Python 插件（`data/plugins/pc_cleaner/`）

目錄要跟官方範例一樣（參考內建的 `tavily`、`keenable`）：

```
data/plugins/pc_cleaner/
├── manifest.toml
├── main.py              # 入口：def run(ctx)
├── plugin_host.pyi      # 可選，從 docs/ 拷一份，只給編輯器補全
└── （不要把 API 金鑰或 settings.json 放進來）
```

`manifest.toml` 要點（欄位名稱以指南為準）：

- `id = "pc_cleaner"`，且必須等於目錄名。
- `[[tools]]` 兩個工具：`pc_cleaner_scan`、`pc_cleaner_clean`，`script = "main.py"`。
- 工具名全域唯一，已用插件前綴。
- `examples` 寫 3～5 句你平常會說的中文，例如「幫我清一下電腦」「看看暫存佔了多少」「清理瀏覽器快取」。這會進 Tool RAG 檢索語料（指南「examples」段）。預設 `tool_rag = true`（`settings.rs`），例子寫不好，她可能根本找不到這個工具。
- `timeout_ms = 120000`（上限）。因為 `execute_command` 在真正跑指令前，審批本身最長可能等 120 秒（`request_user_approval` 註解，`skill_files.rs`）。插件預設 30 秒不夠點確認窗。
- `[[config]]`：`helper_path`（`pc-cleaner.exe` 的絕對路徑，必填）、可選的預設類別。
- 這版**不必**開 `send_user_message` 或 `trigger_proactive`。玩家說話 → 她呼叫工具 → 工具結果進入這一輪 → 她直接回你，這是內建閉環。`trigger_proactive` 是「主動開口」排隊，適合之後做定時提醒，不是清理當下必要的。
- 導入後預設是關閉的，要在「設定 → 插件」手動開啟；改完 manifest 要按「重新掃描插件」。這些行為來自指南「打包与导入」。

`main.py` 的職責很小：

1. 從 `ctx["tool_name"]`、`ctx["args"]`、`ctx["config"]` 讀參數。
2. 檢查 `helper_path` 存在、是檔案、副檔名是 `.exe`（或你指定的固定檔名）。路徑裡有空格就加引號。
3. **自行組出固定命令**，不要把模型給的字串拼進 shell。例如：
   - 掃描：`"<helper_path>" scan --json`
   - 清理：`"<helper_path>" clean --delete --scan-id <已校驗的 id> --json`
4. `call_tool = ctx["call_tool"]`，然後呼叫 `"execute_command"`。
5. 判斷回傳的 `ok` 與 `exit_code`（指南寫了：`ok` 只代表呼叫成功，命令成敗看 `exit_code`）。解析 `output` 裡的 JSON，再以工具結果回給模型。
6. 清理時若掃描結果標了 `need_admin`，且你這次選了那些類別，才加上 `"uac": true`。不要預設提權。注意：標準權限下，`run_in_background=true` **不能**同時 `uac=true`（`ExecuteCommand::execute` 會直接拒絕）。需要 UAC 的清理走前景即可。

掃描若可能超過約 1 分鐘，前景預設超時是 60 秒、最大 300 秒（`command_executor.rs`）。建議掃描時明確傳 `timeout_seconds`（例如 180）。若還是常常超時，再改 `run_in_background=true` 並給必填的 `description`（例如「掃描電腦可清理檔案」）；後台完成後宿主會自動通知模型，不必輪詢。後台預設 600 秒、最大 3600 秒。

`cwd` 可以給助手所在目錄的絕對路徑。`resolve_working_directory`（`command_executor.rs`）允許絕對路徑，不限制必須在 `data/` 裡。不要把 `cwd` 設到要被清理的目錄。

### 5.3 為什麼不讓角色直接呼叫 `execute_command`

`execute_command` 會用 `cmd.exe /D /C` 跑任意命令（Windows，見 `skill_files.rs` 的工具描述）。模型一旦自己組指令，風險遠大於清理暫存。插件存在的意義，就是把「能跑的命令」收成兩條死指令。

---

## 6. 清理類別與硬編碼白名單

只清下表。路徑要在助手裡寫死，執行期再展開環境變數與目前使用者的 SID／Profile。**禁止**接受使用者或模型傳入的任意路徑。

「目錄本身不要刪，只刪內容」適用於系統目錄（例如 `C:\Windows\Temp`、`SoftwareDistribution\Download`）。

### 6.1 系統與使用者暫存

| 類別 id | 顯示名稱 | 路徑 | 權限 | 備註 |
| --- | --- | --- | --- | --- |
| `user_temp` | 使用者暫存 | `%TEMP%`（通常是 `%LOCALAPPDATA%\Temp`） | 一般 | 只刪內容。若 `%TEMP%` 碰巧落在 LingChat 的 `data/` 裡，整類跳過並紀錄（防呆，正常不該發生） |
| `win_temp` | Windows 暫存 | `C:\Windows\Temp` | 可能需要管理員 | 權限不足就標 `need_admin`，不要崩潰 |
| `thumb_cache` | 縮圖快取 | `%LOCALAPPDATA%\Microsoft\Windows\Explorer\thumbcache_*.db` | 一般，但常被鎖 | Explorer 開著時常刪不掉，跳過並說明 |
| `wu_download` | Windows Update 下載暫存 | `C:\Windows\SoftwareDistribution\Download` 的**內容** | 通常要管理員 | 不要刪掉 `Download` 這個資料夾本身，也不要去停服務 |
| `recycle_bin` | 資源回收筒 | 目前登入使用者的資源回收筒 | 一般 | 只用正式的資源回收筒 API（例如 `SHEmptyRecycleBin`），只清目前使用者。禁止對 `C:\$Recycle.Bin` 做無差別 `rd`，以免碰到別人的單元 |

### 6.2 瀏覽器快取（只清 Cache，不動登入資料）

對每個本機 Profile 各自計算。沒安裝的瀏覽器就回報「未找到」，不要當錯誤。

**Google Chrome**（`%LOCALAPPDATA%\Google\Chrome\User Data\<Profile>\`）只准這些子目錄：

- `Cache`
- `Code Cache`
- `GPUCache`
- `ShaderCache`
- `GrShaderCache`
- `Service Worker\CacheStorage`

**Microsoft Edge**（`%LOCALAPPDATA%\Microsoft\Edge\User Data\<Profile>\`）同樣這一份清單。

**Firefox**（`%LOCALAPPDATA%\Mozilla\Firefox\Profiles\<profile>\`）只准：

- `cache2`
- `startupCache`

**明確禁止**（名稱相近也不許刪，看到就跳過並可寫進紀錄）：

- Chrome / Edge：`Cookies`、`Network\Cookies`、`Login Data`、`Login Data For Account`、`Web Data`、`History`、`Visited Links`、`Bookmarks`、`Preferences`、`Secure Preferences`、`Local Storage`、`Session Storage`、`IndexedDB`、`Extension Cookies`
- Firefox：`cookies.sqlite`、`logins.json`、`key4.db`、`places.sqlite`、`formhistory.sqlite`、`cert9.db`、`permissions.sqlite`

掃到 Chrome / Edge / Firefox 行程還在跑（`chrome.exe`、`msedge.exe`、`firefox.exe`）時：掃描仍可盡量給出已能讀到的大小，但結果裡要標 `browsers_running`。清理對應快取類別前，若行程還在，應拒絕該類或只刪未被鎖定的檔案，並請角色提醒你先關掉瀏覽器。不要由插件去結束瀏覽器行程。

---

## 7. 安全規則

這些是硬紅線，寫進助手測試，不容許「看起來像、就順便刪」。

1. **預設空跑。** 沒有 `--delete` 加上有效、未過期、且對得上這次機器狀態的 `scan_id`，一律不刪。
2. **只走硬編碼白名單。** 目標必須是某個白名單根目錄，或它底下的子路徑。比對時要用「完整路徑 + 後面跟著分隔符」，避免 `C:\Windows\Temp` 誤配到 `C:\Windows\Temp2`。大小寫依 Windows 慣例處理，但不得用模糊字串包含。
3. **正規化後再比，且不得跟著捷徑跑出去。** 走目錄樹時用「不跟隨」的 metadata（類似 `symlink_metadata`）。子項目若是符號連結或 junction，且解析後會離開該白名單根，則跳過並紀錄，不要canonicalize 之後一路追出去。LingChat 自己的檔案工具在收集檔案時也是「絕不跟隨符號連結 / junction」（`file_tools.rs` 註解），本助手要同等嚴格。
4. **鎖定或使用中的檔案跳過。** 遇到 sharing violation / access denied（使用中）就記一筆 `skipped_locked`，繼續下一個。不要重試到死、不要刪不掉就報整次失敗。
5. **排除全部 LingChat 資料。** 不論白名單是否「看起來重疊」，下列路徑及其子樹一律禁止刪、也不列入可釋放空間（開發模式是專案根目錄的 `data/`，正式便攜版是 exe 旁邊的 `data/`，見 `data_dir.rs`）：
   - 整個 `data/` 目錄
   - `data/game_data/notes/`（角色筆記，`ling-chat-notes` 註解寫的是 `<data_dir>/game_data/notes/<角色名>.json`）
   - `data/vector_index/`（含 `vector_index/notes/…`）
   - `data/game_database.db`
   - 助手自己的紀錄目錄（見下）
6. **不清登錄檔，不改瀏覽器登入相關檔案**（§2、§6.2）。
7. **不跟隨、不刪白名單以外的任何東西**，即使路徑只差一個字元、或是「父目錄看起來很像」。
8. **紀錄。** 每次掃描與清理寫到 `%LOCALAPPDATA%\LingChat-pc-cleaner\logs\`（例如 `clean-2026-12-05-141500.jsonl`），內容包括時間、scan_id、類別、每個結果（deleted / skipped_locked / skipped_symlink / denied / excluded）、釋放位元組數。不要把檔案內容、Cookie、密碼寫進紀錄。這個紀錄目錄本身必須排除在清理範圍外。
9. **雙重確認。** 對話裡要你親口同意；宿主還會再彈一次命令／刪除確認窗。不要為了方便去開 `FullAccess`，也不要開命令免確認。預設存取模式是 `ToolAccessMode::Manual`（`settings.rs`：寫入、編輯、刪除與執行命令前逐次詢問）。
10. **本插件不要讀、不要印、不要複製 `settings.json` 或任何含 API 金鑰的檔案。**

---

## 8. 與宿主的接點（名稱以原始碼為準）

實作時請對這些符號，不要自己發明另一套：

| 接點 | 在哪裡 | 怎麼用 |
| --- | --- | --- |
| `data/plugins/<id>/manifest.toml` + `run(ctx)` | 指南「目录结构」「脚本结构」 | 插件型態 |
| `ctx["tool_name"]` / `ctx["args"]` / `ctx["config"]` / `ctx["env"]` / `ctx["call_tool"]` | 指南「ctx 注入的字段」 | 工具腳本參數 |
| `ctx["call_tool"]("execute_command", {…})` | 指南「调用内置工具」；實作走 `ToolExecutor::execute`（`python_backend.rs`） | 唯一建議的出沙箱通道；會走完整工具執行，包含彈窗 |
| `execute_command` 參數：`command`、`cwd`、`uac`、`timeout_seconds`、`run_in_background`、`description` | 指南；`ExecuteCommand`（`skill_files.rs`） | 見 §5.2 |
| 前景回傳 `{ ok, exit_code, output }`；後台回傳 `{ ok, task_id, description, status: "running", message }` | 指南「命令」 | `ok` ≠ 命令成功 |
| `chat:command_approval` / `chat:command_delete_approval` + `resolve_command_approval` | `skill_files.rs`、`tool_settings.rs` | 前端確認窗；審批本身 120 秒超時 |
| `command_may_delete_files` | `skill_files.rs` | 指令含 `--delete`、`del`、`rm`、`remove-item` 等會走刪除確認 |
| 檔案沙箱根：預設 `data_dir` | `SkillAgentConfig::resolve_sandbox_dir` | 開發：`<LingChat 原始碼>\data`；發行：exe 旁的 `data\` |
| 插件啟用與「重新掃描插件」 | 指南 | 改檔後要重掃；啟用開關不會重讀 manifest |
| Tool RAG 的 `examples` | 指南；`PluginTool::definition` 會 `with_rag_examples` | 自然語句要能命中工具 |
| 工具權限：場景組 × 角色組 | `docs/function_call/permission.md` | **很重要：** 新角色預設在 `default` 組且 `enabled=false`，沒被分進有工具權限的角色組時，她根本呼叫不了插件。玩家對話場景是 `UserChat` → `scene_admin`（`all_tools`），但角色組仍要放行。`all_tools=true` 的組會自動包含新工具 |
| 訊號 `ai_reply` / `line_shown` / `ws_message` | 指南「已注册的信号」 | 這版不必訂閱。沒有「使用者剛送出訊息」的官方訊號可拿來當清理扳機，扳機就是工具被模型呼叫 |
| `send_user_message` / `trigger_proactive` | 指南；須在 manifest 頂層聲明 | 這版不用。前者會被當成玩家發言再跑一整輪，容易造成她自己跟自己說話 |

---

## 9. 工具與 JSON 契約

角色看到的是兩個插件工具，不是 `execute_command`。

### 9.1 `pc_cleaner_scan`

參數（JSON Schema，未知欄位要被拒，指南說宿主會校驗）：

- `categories`（可選，字串陣列）：要掃的類別 id。省略 = 全部。

工具回給模型的結果建議長這樣（由助手 JSON 再轉一手也可以，但欄位要穩）：

```json
{
  "ok": true,
  "scan_id": "20261205T141500-xxxxxxxx",
  "scanned_at": "2026-12-05T14:15:00+11:00",
  "expires_in_seconds": 1800,
  "browsers_running": ["chrome"],
  "categories": [
    {
      "id": "user_temp",
      "label": "使用者暫存",
      "bytes": 3435973836,
      "files": 18420,
      "status": "ok"
    },
    {
      "id": "chrome_cache",
      "label": "Chrome 快取",
      "bytes": 1181116006,
      "files": 932,
      "status": "ok",
      "note": "Chrome 正在執行，數字可能偏小；清理前請先關閉瀏覽器"
    },
    {
      "id": "win_temp",
      "label": "Windows 暫存",
      "bytes": 0,
      "files": 0,
      "status": "need_admin",
      "note": "權限不足，尚未掃描"
    }
  ],
  "total_bytes": 4617089842,
  "log_path": "C:\\Users\\<you>\\AppData\\Local\\LingChat-pc-cleaner\\logs\\scan-….jsonl"
}
```

請角色把 `bytes` 講成人話（GB / MB），並列出每一類。`need_admin`、瀏覽器仍在跑，都要講出來。最後問你要不要清、清哪些。

### 9.2 `pc_cleaner_clean`

參數：

- `scan_id`（必填）
- `confirm`（必填，布林；不是 `true` 就拒絕刪除）
- `categories`（可選；省略 = 清該次掃描裡 `status=ok` 的類別，仍跳過 `need_admin`，除非這次明確要求並走了 UAC）

失敗情況（要有清楚錯誤碼，方便她轉述）：

- `confirm_required`：沒確認
- `scan_expired` / `scan_not_found`：請先重新掃描
- `browsers_running`：對應快取類別尚未關瀏覽器（可選擇仍清未鎖定檔案，但必須在結果裡寫清楚）
- `helper_missing`：`helper_path` 不對
- `approval_denied` 或宿主回的錯誤：你在彈窗按了拒絕
- `need_admin`：這次沒提權，系統類別沒清成

成功結果要包含：每類刪除位元組、刪除檔案數、skipped_locked / skipped_symlink / denied、實際釋放空間、紀錄路徑。

`scan_id` 建議對應一份寫在紀錄目錄的掃描快照（類別、當時大小、白名單版本）。清理時若白名單程式已改版，拒絕使用舊 id。

---

## 10. 權限、確認與平台

建議維持宿主預設：

- 存取模式：`Manual`（每條命令、每次刪除都問）
- 不要開 `FullAccess`（那會連檔案沙箱一起放開）
- 不要開命令／刪除免確認

對話確認與宿主彈窗是兩層，都要留著。彈窗會顯示實際 `command` 字串，所以指令必須短、固定、看得出是 `pc-cleaner.exe`，不要包一長串 PowerShell。

`win_temp`、`wu_download` 權限不足時：

1. 先以一般權限掃描／清理能做的部分；
2. 在結果標 `need_admin`；
3. 你若說「系統那些也清」，插件再以前景 + `uac=true` 重跑**同一支**助手（仍是固定命令）。會再跳 UAC。標準權限下不要用「後台 + UAC」。

本功能僅 Windows 桌面。若有一天在 APK 啟用這個插件，工具應直接回「目前平台不支援」，不要叫模型去找 `execute_command`。

設定檢查清單（第一次使用）：

1. 已編譯 `pc-cleaner.exe`，並在插件設定填好路徑。
2. 插件已啟用，且按過「重新掃描插件」。
3. 當前角色已不在停用的 `default` 角色組，而是在可使用工具的組。
4. 存取模式保持手動確認。

---

## 11. 開發階段（由小到大）

### 階段 1：只掃、只報告（先做這個）

- 完成 Rust 助手的 `scan` 與 `categories`。
- 白名單、排除 LingChat、不跟隨連結、鎖定檔案計入但標明。
- 用終端機跑，檢查 JSON 與紀錄檔。還不接 LingChat 也可以。
- 可選：寫一個最小 Python 插件，只註冊 `pc_cleaner_scan`，走 `execute_command`（不帶 `--delete`），讓她只會「看、說、問」，不會刪。

這個階段的完成標準：你說「幫我清一下電腦」，她能正確唸出各類大小，並停下來等你。

### 階段 2：確認後才刪

- 助手加上 `clean --delete --scan-id …`。
- 過期 scan_id、缺 `--delete`、缺 `confirm=true`、路徑逃逸、符號連結逃逸，全部要拒絕或跳過。
- 插件加上 `pc_cleaner_clean`。清理命令必須含 `--delete`，以觸發刪除確認窗。
- 處理瀏覽器仍在跑、`need_admin`、鎖定檔案與釋放空間統計。

### 階段 3：自然語氣與觸發

- 把 `examples` 寫好、必要時微調工具 `description`，讓 Tool RAG 穩定命中。
- 在工具結果裡給角色足夠的中文 `label` / `note`，讓她用自己的口吻說，而不是念 JSON。
- 驗收幾種說法：「幫我清一下電腦」「只清 Chrome」「系統暫存也清（接受 UAC）」「先不要，只告訴我佔多少」。
- （可選，非必須）之後若要她主動提醒「暫存已經很大了」，再考慮 `[startup]` 或你另外做的排程，搭配已聲明的 `trigger_proactive`。那是另一個小功能，不擋階段 2 完成。

不要一開始就做主動提醒、排程清理、自動同意。

---

## 12. 驗收清單

手動或測試都要過：

**掃描**

- [ ] 各白名單類別能出大小與檔案數；未安裝的瀏覽器顯示未找到，而不是報錯。
- [ ] `%TEMP%`、縮圖快取、Chrome/Edge/Firefox 快取路徑正確，且沒把 Cookie／Login Data／History／`places.sqlite` 算進去。
- [ ] `C:\Windows\Temp` 或 Update 下載在未提權時以 `need_admin` 呈現，程式不崩潰。
- [ ] Chrome 開著時，結果有 `browsers_running`，角色會提醒你先關。
- [ ] 空跑不會刪任何檔案。

**安全**

- [ ] 在白名單根目錄裡放一個指向 `data/game_data/notes/` 或桌面的 junction，掃描與清理都必須跳過，筆記檔還在。
- [ ] 名稱相近的假目錄（例如 `C:\Windows\Temp2`、`Cache.bak`、`Login Data`）不會被刪。
- [ ] `data/`、`notes`、`vector_index`、`game_database.db`、紀錄目錄都還在。
- [ ] 沒有 `--delete` 或 `confirm` 不是 `true`，或 scan_id 過期／偽造，都不會刪。
- [ ] 模型即使在工具參數裡塞 `C:\Windows\System32` 或任意路徑，助手也不接受。
- [ ] 刻意鎖一個暫存檔，清理會跳過它並在結果與紀錄裡寫明，其他檔仍能刪。

**確認與宿主**

- [ ] 掃描會跳出命令確認窗；清理（含 `--delete`）會跳出刪除確認窗。按拒絕則不刪。
- [ ] 需要管理員的類別在你同意後才出 UAC；取消 UAC 則只影響那些類別。
- [ ] 清完有釋放空間、各類統計、紀錄檔路徑；紀錄不含檔案內容或秘密。

**對話**

- [ ] 「幫我清一下電腦」會先掃再問，不會直接刪。
- [ ] 「只清暫存和瀏覽器」只動對應類別。
- [ ] 角色在 `default`（無工具權限）組時，行為是可理解的失敗提示，而不是亂叫 `execute_command`。
- [ ] 改完插件後，「重新掃描插件」並啟用，工具才生效。

---

## 15. 哪些是原始碼裡的事實，哪些是這次規格的假設

**來自原始碼或官方指南（`<LingChat 原始碼>`）：**

- 插件是 Python + `manifest.toml`，入口 `run(ctx)`，放在 `data/plugins/<id>/`；`id` 只能是字母、數字、`_`、`-`，且必須等於目錄名。
- 沙箱禁用模組與不能直接碰檔案系統；`read_data_file` 只讀宣告過的 `data/` 子路徑。
- `ctx["call_tool"]` 可呼叫已註冊工具，含 `execute_command`（僅桌面）；失敗不丟例外，先看 `ok`。
- `execute_command` 的參數、超時、後台限制、`uac`、Windows 用 `cmd.exe /D /C`、預設要彈窗確認、刪除類命令走另一個事件名；審批等待約 120 秒；`timeout_hint` 為 430 秒（這是內建工具的，插件工具的 `timeout_hint` 則等於 manifest 的 `timeout_ms`，最高 120 秒）。
- `command_may_delete_files` 會認 `--delete` 等 token。
- `cwd` 若是存在的絕對路徑，可以在沙箱外（僅工作目錄解析如此；這不表示檔案工具也被放開）。
- 檔案工具預設鎖在 `data/`；`delete_file` 不能刪目錄；完全開放路徑是全域危險選項，預設關。
- `data/` 位置：開發模式為專案根 `data/`，發行模式為 exe 旁 `data/`（`data_dir.rs`）。筆記在 `data/game_data/notes/`，向量索引在 `data/vector_index/`，資料庫是 `data/game_database.db`。
- 導入的插件預設關閉；改 manifest 後要「重新掃描插件」。
- 預設 Tool RAG 開啟，工具 `examples` 會進檢索。
- 預設角色組 `default` 無工具權限；玩家對話場景是 `scene_admin` + `all_tools`，但仍要角色組放行。
- 官方指南不鼓勵靠跳過沙箱的方式上架工坊。
- 沒有「使用者送出訊息時」的官方插件訊號；現有訊號是 `ai_reply`、`line_shown`、`ws_message`。

**這次規格裡的假設或建議（原始碼沒有現成的清理插件）：**

- 採用「Rust CLI + 薄 Python 插件」是為了符合現有 API 的最小拆法，不是上游已經這樣設計。
- 類別 id、30 分鐘 scan_id 有效期、紀錄目錄位置、UAC 只在你明確要求系統類別時才開、瀏覽器行程只偵測三個主程式名稱、資源回收筒用正式 API、階段切分、以及 `--delete` 既當助手開關又當宿主刪除確認的觸發詞，都是本規格的設計選擇。
- 瀏覽器快取子目錄清單是保守白名單，不是從 LingChat 原始碼讀來的；之後若要加（例如某個新版快取資料夾），必須先改白名單再掃，不能臨時開放。
- 插件超時上限 120 秒 vs 審批最長 120 秒，在你點確認較慢時可能會打架。這是真實的 API 限制。緩解方式：工具 `timeout_ms` 設到上限、盡快點彈窗；掃描改後台（不能同時 UAC）。若實務上仍不夠用，再考慮把清理做成 `ling-chat-main` 裡的內建 Rust 工具（可以設像 `execute_command` 那樣較長的 `timeout_hint`）——那就不只是插件了，要另開討論。
- 本機若還有尚未提交的修改，以上對齊的是撰寫規格時讀到的 LingChat 原始碼內容。

---

寫完階段 1 的助手後，可以把程式或測試輸出拿來 review。不要把 `settings.json` 或 API 金鑰貼進對話或丟上 GitHub。
