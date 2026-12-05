"""pc_cleaner 插件 v0.2：掃描 + 清理。

做的事很少：
1. 從設定讀 pc-cleaner.exe 的路徑，檢查格式。
2. 組出「固定的」命令列，交給宿主的 execute_command（宿主一定會彈窗請玩家確認；
   清理命令含 --delete，宿主會顯示「刪除確認」那種彈窗）。
3. 解析助手印出來的 JSON，整理成角色好講的中文結果。

真正的刪除與所有路徑安全檢查都在 pc-cleaner.exe 裡；這個檔案自己不碰任何檔案。
從模型來的參數只有：寫死清單裡的類別 id、格式嚴格檢查過的 scan_id、幾個 true/false。
任何其他字串都不會被拼進命令列。
"""

try:
    import json
except ImportError:  # 理論上用不到；沒有 json 模組時退回原始文字
    json = None

HELPER_NAME = "pc-cleaner.exe"

# 與 manifest 的 enum、助手的類別 id 一致
CATEGORY_IDS = [
    "user_temp",
    "win_temp",
    "thumb_cache",
    "wu_download",
    "recycle_bin",
    "chrome_cache",
    "edge_cache",
    "firefox_cache",
]

LABEL_ZH = {
    "user_temp": "使用者暫存",
    "win_temp": "Windows 暫存",
    "thumb_cache": "縮圖快取",
    "wu_download": "Windows Update 下載暫存",
    "recycle_bin": "資源回收筒",
    "chrome_cache": "Chrome 快取",
    "edge_cache": "Edge 快取",
    "firefox_cache": "Firefox 快取",
}

# 需要「各自單獨確認」的類別 → 對應的參數名稱與助手旗標
RISKY = {
    "recycle_bin": ("confirm_recycle_bin", "--confirm-recycle-bin"),
    "win_temp": ("confirm_win_temp", "--confirm-win-temp"),
    "wu_download": ("confirm_wu_download", "--confirm-wu-download"),
}
# 系統位置：要管理員權限（UAC），而且要跟其他類別分開清
SYSTEM_CATEGORIES = ["win_temp", "wu_download"]

CLEAN_STATUS_ZH = {
    "ok": "完成",
    "partial": "部分完成（有檔案使用中或權限不足，已略過，這是正常的）",
    "need_admin": "需要管理員權限，這次沒清到",
    "refused_browser_running": "瀏覽器還開著，這一類完全沒動",
    "refused_root_shape": "位置看起來不對勁，安全起見整類拒絕",
    "not_found": "找不到（可能沒安裝）",
    "unavailable": "目前無法執行",
    "timeout": "到時間上限，還沒清完（可以再清一次）",
}

HELPER_ERROR_ZH = {
    "scan_not_found": "找不到這個 scan_id 的掃描紀錄，請先重新掃描。",
    "scan_expired": "掃描結果已經超過 30 分鐘，請先重新掃描、讓玩家重新確認。",
    "scan_in_future": "掃描時間比現在還晚（電腦時鐘可能變過），請重新掃描。",
    "scan_unreadable": "掃描紀錄讀不懂，請重新掃描。",
    "scan_id_mismatch": "掃描紀錄跟 scan_id 對不上，請重新掃描。",
    "scan_from_older_version": "這是舊版本的掃描結果，請重新掃描。",
    "whitelist_changed": "清理規則已更新，舊的掃描結果作廢，請重新掃描。",
    "category_not_in_scan": "有類別不在那次掃描裡；只能清掃描過、玩家看過大小的類別。",
    "bad_scan_id": "scan_id 格式不對。",
    "categories_required": "必須明確指定要清的類別。",
    "unknown_category": "有不認得的類別。",
    "mode_required": "必須指定試跑或真的刪除其中一種。",
    "confirm_recycle_bin_required": "清空資源回收筒需要玩家單獨確認。",
    "confirm_win_temp_required": "Windows 暫存需要玩家單獨確認。",
    "confirm_wu_download_required": "Windows Update 下載暫存需要玩家單獨確認。",
    "mixed_system_categories": "Windows 暫存 / Windows Update 下載暫存要跟其他類別分開清。",
    "log_unavailable": "沒辦法寫清理紀錄檔，為了安全拒絕刪除。",
    "logs_unavailable": "找不到紀錄資料夾（LOCALAPPDATA 沒設定），沒辦法對照掃描紀錄。",
    "usage": "命令格式錯誤（可能是助手版本太舊，請換成 v0.2 的 pc-cleaner.exe）。",
}

STATUS_ZH = {
    "ok": "掃描完成",
    "partial": "部分項目被略過（權限不足或檔案使用中）",
    "need_admin": "需要管理員權限，這次沒掃到",
    "denied": "存取被拒",
    "not_found": "找不到（可能沒安裝）",
    "excluded": "已排除（LingChat 資料）",
    "timeout": "掃描到時間上限就停了，實際會更大",
    "unavailable": "目前無法查詢",
}

BROWSER_ZH = {"chrome": "Chrome", "edge": "Edge", "firefox": "Firefox"}

# cmd.exe 會誤判這些字元，路徑裡不准出現
FORBIDDEN_CHARS = '"%^&|<>\r\n'


def run(ctx):
    """插件入口：按 ctx["tool_name"] 分派。"""
    tool = ctx["tool_name"]
    if tool == "pc_cleaner_scan":
        return _scan(ctx)
    if tool == "pc_cleaner_clean":
        return _clean(ctx)
    return _err("unknown_tool", "未知工具 " + str(tool))


# ---------------------------------------------------------------- 小工具


def _err(code, message, **extra):
    e = {"code": code, "message": message}
    for k in extra:
        e[k] = extra[k]
    return {"ok": False, "error": e}


def _human_bytes(n):
    n = float(n)
    if n >= 1024.0 * 1024.0 * 1024.0:
        return "%.2f GB" % (n / (1024.0 * 1024.0 * 1024.0))
    if n >= 1024.0 * 1024.0:
        return "%.1f MB" % (n / (1024.0 * 1024.0))
    if n >= 1024.0:
        return "%d KB" % int(n / 1024.0)
    return "%d B" % int(n)


def _has_forbidden(s):
    for ch in FORBIDDEN_CHARS:
        if ch in s:
            return True
    return False


def _is_absolute_windows_path(p):
    if len(p) >= 3 and p[1] == ":" and p[2] in ("\\", "/"):
        return True
    return p.startswith("\\\\")


def _basename(p):
    p = p.replace("/", "\\")
    return p.rsplit("\\", 1)[-1]


def _check_helper(cfg):
    """回傳 (path, error_dict)。"""
    helper = str(cfg.get("helper_path") or "").strip()
    if not helper:
        return None, _err(
            "helper_not_configured",
            "還沒有設定 pc-cleaner.exe 的路徑。請到 設定 → 插件 → 電腦清理 填入完整路徑。",
        )
    if _has_forbidden(helper):
        return None, _err("bad_helper_path", '路徑含有不允許的字元（" % ^ & | < > 或換行）。')
    if not _is_absolute_windows_path(helper):
        return None, _err("bad_helper_path", "helper_path 必須是完整路徑，例如 D:\\Tools\\pc-cleaner\\pc-cleaner.exe。")
    if _basename(helper).lower() != HELPER_NAME:
        return None, _err("bad_helper_path", "檔名必須是 " + HELPER_NAME + "，為了安全不接受其他程式。")
    return helper, None


def _check_data_dir(cfg):
    """回傳 (dir_or_None, error_dict_or_None)。目錄是可選的。"""
    d = str(cfg.get("lingchat_data_dir") or "").strip()
    if not d:
        return None, None
    if _has_forbidden(d):
        return None, _err("bad_data_dir", '資料夾路徑含有不允許的字元（" % ^ & | < > 或換行）。')
    if not _is_absolute_windows_path(d):
        return None, _err("bad_data_dir", "lingchat_data_dir 必須是完整路徑，例如 D:\\LingChat\\data。")
    # 結尾的反斜線會吃掉後面的引號，先去掉（但保留 C:\ 這種根目錄的格式不重要，這裡是 data 資料夾）
    while len(d) > 3 and (d.endswith("\\") or d.endswith("/")):
        d = d[:-1]
    return d, None


def _check_categories(args):
    """只接受寫死的類別 id；回傳 (list, error_dict_or_None)。"""
    raw = args.get("categories")
    if not raw:
        return [], None
    if not isinstance(raw, list):
        return None, _err("bad_categories", "categories 必須是字串陣列。")
    out = []
    for c in raw:
        if c not in CATEGORY_IDS:
            return None, _err("bad_categories", "不認得的類別：" + str(c))
        if c not in out:
            out.append(c)
    return out, None


def _build_command(helper, data_dir, categories):
    """組出固定命令列。

    宿主用 `cmd.exe /D /C <command>` 執行。cmd 在命令以引號開頭、且含多組引號時
    會剝掉第一個與最後一個引號，所以整串再包一層引號，剝掉之後剛好是我們要的命令。
    """
    inner = '"' + helper + '" scan --json --max-seconds 40'
    if data_dir:
        inner += ' --exclude "' + data_dir + '"'
    if categories:
        inner += " --categories " + ",".join(categories)
    return '"' + inner + '"'


def _extract_json_text(output):
    """execute_command 的 output 長得像：
        退出碼: 0
        stdout:
        {...JSON...}
        stderr:
        ...
    把 stdout 區段裡的 JSON 切出來。"""
    s = output or ""
    i = s.find("stdout:")
    if i >= 0:
        s = s[i + len("stdout:"):]
    j = s.find("\nstderr:")
    if j >= 0:
        s = s[:j]
    a = s.find("{")
    b = s.rfind("}")
    if a < 0 or b < a:
        return ""
    return s[a : b + 1]


# ---------------------------------------------------------------- 主流程


def _scan(ctx):
    cfg = ctx.get("config") or {}
    args = ctx.get("args") or {}

    helper, e = _check_helper(cfg)
    if e:
        return e
    data_dir, e = _check_data_dir(cfg)
    if e:
        return e
    categories, e = _check_categories(args)
    if e:
        return e

    command = _build_command(helper, data_dir, categories)
    data, e = _run_helper(ctx, command, 90, False, "pc_cleaner 掃描（只讀）")
    if e:
        return e
    return _format_result(data)


def _run_helper(ctx, command, timeout_seconds, uac, description):
    """交給宿主 execute_command 執行，回傳 (data, error)。
    宿主會在這裡彈窗讓玩家確認，確認最久等 120 秒。"""
    params = {
        "command": command,
        "timeout_seconds": timeout_seconds,
        "description": description,
    }
    if uac:
        params["uac"] = True
    r = ctx["call_tool"]("execute_command", params)
    if not r.get("ok"):
        return None, _err(
            "command_failed",
            "命令沒有執行成功（可能是玩家按了拒絕、確認逾時，或這個平台沒有 execute_command）。",
            detail=str(r.get("error")),
        )

    exit_code = r.get("exit_code")
    output = r.get("output") or ""
    text = _extract_json_text(output)

    if not text:
        if uac and exit_code == 0:
            return None, _err(
                "no_output_elevated",
                "以管理員身分執行完了，但拿不到結果。請玩家到 %LOCALAPPDATA%\\LingChat-pc-cleaner\\logs 看最新的 clean-*.jsonl。",
            )
        return None, _err(
            "helper_failed",
            "pc-cleaner.exe 沒有正常結束（退出碼 " + str(exit_code) + "）。請確認路徑正確、檔案存在、版本是 v0.2。",
            output=output[:1500],
        )

    if json is None:
        return None, {"ok": True, "raw_json": text[:12000], "note_for_assistant": "沒有 json 模組，請直接閱讀 raw_json。"}

    try:
        data = json.loads(text)
    except Exception:
        return None, _err("bad_output", "讀不懂 pc-cleaner.exe 的輸出。", output=output[:1500])

    if not data.get("ok"):
        code = str(data.get("code") or "helper_error")
        return None, _err(
            code,
            HELPER_ERROR_ZH.get(code, "pc-cleaner.exe 回報錯誤：" + str(data.get("error"))),
            detail=str(data.get("error")),
        )
    return data, None


def _format_result(data):
    cats = []
    lines = []
    for c in data.get("categories", []):
        cid = c.get("id")
        label = LABEL_ZH.get(cid, c.get("label") or str(cid))
        size = _human_bytes(c.get("bytes", 0))
        status = c.get("status", "ok")
        item = {
            "id": cid,
            "label": label,
            "size": size,
            "bytes": c.get("bytes", 0),
            "files": c.get("files", 0),
            "status": status,
            "status_text": STATUS_ZH.get(status, status),
            "need_admin": bool(c.get("need_admin")),
            "skipped_count": c.get("skipped_count", 0),
            "browser_running": bool(c.get("browser_running")),
            "paths": (c.get("paths") or [])[:3],
        }
        cats.append(item)
        line = "%s：%s（%d 個檔案）" % (label, size, int(c.get("files", 0)))
        if status not in ("ok",):
            line += "［" + item["status_text"] + "］"
        if item["need_admin"] and status != "need_admin":
            line += "［部分項目需要管理員權限］"
        if item["browser_running"]:
            line += "［瀏覽器還開著，請先關閉再清］"
        lines.append(line)

    running = []
    for b in data.get("browsers_running", []):
        running.append(BROWSER_ZH.get(b, b))

    total = _human_bytes(data.get("total_bytes", 0))
    message = "掃描完成（只讀，沒有刪除任何東西）。合計約 %s。\n" % total + "\n".join(lines)
    if running:
        message += "\n偵測到瀏覽器正在執行：" + "、".join(running) + "，要清它的快取前請先關掉。"

    return {
        "ok": True,
        "mode": "scan",
        "scan_id": data.get("scan_id"),
        "total_size": total,
        "total_bytes": data.get("total_bytes", 0),
        "total_files": data.get("total_files", 0),
        "any_need_admin": bool(data.get("any_need_admin")),
        "browsers_running": running,
        "categories": cats,
        "log_path": data.get("log_path"),
        "message": message,
        "note_for_assistant": (
            "這是掃描報告，什麼都沒被刪。請用你自己的語氣，按類別回報大小"
            "（例如『暫存檔 3.2 GB、Chrome 快取 1.1 GB』），若有需要管理員權限的項目、或瀏覽器還開著，要提醒玩家。"
            "不要說已經清理了。如果玩家想清：先問他要清哪些類別；"
            "資源回收筒、Windows 暫存、Windows Update 下載暫存要各自單獨問一次（資源回收筒清掉就救不回來）。"
            "玩家明確說好之後，才用 pc_cleaner_clean，scan_id 用這次的值（30 分鐘內有效），"
            "建議第一次先用 dry_run=true 試跑給玩家看。"
        ),
    }


# ---------------------------------------------------------------- 清理


def _valid_scan_id(s):
    """格式：YYYYMMDDTHHMMSSZ-xxxxxxxx（25 字元，小寫十六進位）。"""
    if not isinstance(s, str) or len(s) != 25:
        return False
    for i in range(25):
        ch = s[i]
        if i == 8:
            ok = ch == "T"
        elif i == 15:
            ok = ch == "Z"
        elif i == 16:
            ok = ch == "-"
        elif i < 16:
            ok = ch in "0123456789"
        else:
            ok = ch in "0123456789abcdef"
        if not ok:
            return False
    return True


def _flag(args, name):
    """只有真正的 true 才算數（字串 "true"、1 都不算）。"""
    return args.get(name) is True


def _check_clean_categories(args):
    raw = args.get("categories")
    if not isinstance(raw, list) or not raw:
        return None, _err("categories_required", "必須明確列出要清的類別（不能空白，也沒有「全部」）。")
    out = []
    for c in raw:
        if c not in CATEGORY_IDS:
            return None, _err("bad_categories", "不認得的類別：" + str(c))
        if c not in out:
            out.append(c)
    return out, None


def _build_clean_command(helper, data_dir, scan_id, categories, dry_run, confirm_flags, uac=False):
    """一般模式：宿主用 `cmd.exe /D /C <command>`（raw），所以跟掃描一樣整串再包一層引號。
    UAC 模式：宿主把命令原樣寫進一個 .bat 的一行（後面接 `> 檔案 2> 檔案`），
    那裡不會剝引號，所以不能再包外層引號。"""
    inner = '"' + helper + '" clean --json --scan-id ' + scan_id
    inner += " --categories " + ",".join(categories)
    inner += " --dry-run" if dry_run else " --delete"
    for f in confirm_flags:
        inner += " " + f
    if data_dir:
        inner += ' --exclude "' + data_dir + '"'
    inner += " --max-seconds 60"
    if uac:
        return inner
    return '"' + inner + '"'


def _clean(ctx):
    cfg = ctx.get("config") or {}
    args = ctx.get("args") or {}

    helper, e = _check_helper(cfg)
    if e:
        return e
    data_dir, e = _check_data_dir(cfg)
    if e:
        return e

    scan_id = args.get("scan_id")
    if not _valid_scan_id(scan_id):
        return _err("bad_scan_id", "scan_id 格式不對；請用 pc_cleaner_scan 回傳的 scan_id（30 分鐘內有效）。")
    categories, e = _check_clean_categories(args)
    if e:
        return e

    dry_run = _flag(args, "dry_run")
    confirm_flags = []
    uac = False
    if not dry_run:
        if not _flag(args, "user_confirmed"):
            return _err(
                "need_user_confirmation",
                "還沒有玩家的明確同意。請先把要清的類別和大小列給玩家，玩家說好之後再用 user_confirmed=true 呼叫。",
            )
        for cid in categories:
            if cid in RISKY:
                param, flag = RISKY[cid]
                if not _flag(args, param):
                    return _err(
                        param + "_required",
                        "「" + LABEL_ZH[cid] + "」需要玩家單獨確認一次。請單獨問玩家，玩家同意後再加上 " + param + "=true。",
                    )
                confirm_flags.append(flag)
        system = [c for c in categories if c in SYSTEM_CATEGORIES]
        if system and len(system) != len(categories):
            return _err(
                "mixed_system_categories",
                "Windows 暫存 / Windows Update 下載暫存需要管理員權限，請跟其他類別分開、各呼叫一次。",
            )
        uac = len(system) > 0

    command = _build_clean_command(helper, data_dir, scan_id, categories, dry_run, confirm_flags, uac)
    desc = "pc_cleaner 試跑（不刪除）" if dry_run else "pc_cleaner 刪除：" + "、".join([LABEL_ZH[c] for c in categories])
    data, e = _run_helper(ctx, command, 100, uac, desc)
    if e:
        return e
    return _format_clean_result(data, dry_run)


def _format_clean_result(data, dry_run):
    cats = []
    lines = []
    for c in data.get("categories", []):
        cid = c.get("id")
        label = LABEL_ZH.get(cid, c.get("label") or str(cid))
        status = c.get("status", "ok")
        size = _human_bytes(c.get("bytes", 0))
        sk = c.get("skipped") or {}
        item = {
            "id": cid,
            "label": label,
            "size": size,
            "bytes": c.get("bytes", 0),
            "files": c.get("files", 0),
            "status": status,
            "status_text": CLEAN_STATUS_ZH.get(status, status),
            "skipped_count": c.get("skipped_count", 0),
            "skipped_locked": sk.get("locked", 0),
            "skipped_recent": sk.get("recent", 0),
            "need_admin": bool(c.get("need_admin")),
            "sample_paths": (c.get("sample_paths") or [])[:5],
        }
        cats.append(item)
        line = "%s：%s（%d 個檔案）" % (label, size, int(c.get("files", 0)))
        if status != "ok":
            line += "［" + item["status_text"] + "］"
        if item["skipped_locked"]:
            line += "［%d 個檔案使用中，已略過］" % int(item["skipped_locked"])
        if item["skipped_recent"]:
            line += "［%d 個 24 小時內的新暫存檔，刻意保留］" % int(item["skipped_recent"])
        lines.append(line)

    total = _human_bytes(data.get("total_bytes", 0))
    if dry_run:
        head = "試跑完成（什麼都沒刪）。如果真的清，會刪掉約 %s：\n" % total
        note = (
            "這只是試跑，什麼都沒被刪。請把每一類會刪多少告訴玩家（可以舉一兩個 sample_paths 當例子），"
            "數字可能比掃描時小，因為使用中的檔案和 24 小時內的新暫存檔不會刪，這是正常的。"
            "然後問玩家要不要真的清。玩家明確說好，才用同一個 scan_id、dry_run=false、user_confirmed=true 再呼叫一次；"
            "資源回收筒、Windows 暫存、Windows Update 下載暫存要各自單獨確認。玩家沒說好就不要清。"
        )
    else:
        head = "清理完成，釋放約 %s：\n" % total
        note = (
            "已經真的刪除了。請按類別告訴玩家釋放了多少空間。"
            "有檔案「使用中被略過」是正常的（程式正在用），不用擔心；"
            "瀏覽器還開著被拒絕的類別，請玩家關掉瀏覽器後重新掃描再清。完整紀錄在 log_path。"
        )
    message = head + "\n".join(lines)
    if data.get("log_path"):
        message += "\n紀錄檔：" + str(data.get("log_path"))
    return {
        "ok": True,
        "mode": "dry-run" if dry_run else "delete",
        "scan_id": data.get("scan_id"),
        "total_size": total,
        "total_bytes": data.get("total_bytes", 0),
        "total_files": data.get("total_files", 0),
        "any_need_admin": bool(data.get("any_need_admin")),
        "categories": cats,
        "log_path": data.get("log_path"),
        "message": message,
        "note_for_assistant": note,
    }
