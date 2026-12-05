"""CPython tests for plugin/pc_cleaner/main.py with a fake LingChat ctx.

Run: python3 -m unittest discover -s tests
Nothing here executes the helper; execute_command is faked.
"""
import importlib.util
import json
import os
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("pc_main", os.path.join(HERE, "..", "plugin", "pc_cleaner", "main.py"))
pc = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pc)

HELPER = "D:\\Tools\\pc-cleaner\\pc-cleaner.exe"
SID = "20261205T042933Z-0f30de41"


def wrap(obj, code=0):
    return {"ok": True, "exit_code": code, "output": "退出码: %d\nstdout:\n%s\nstderr:\n" % (code, json.dumps(obj))}


class Fake:
    def __init__(self, reply):
        self.calls = []
        self.reply = reply

    def __call__(self, name, params):
        self.calls.append((name, params))
        return self.reply


def ctx(tool, args, reply=None, cfg=None):
    fake = Fake(reply if reply is not None else wrap({"ok": True, "categories": [], "total_bytes": 0}))
    c = {
        "tool_name": tool,
        "args": args,
        "config": cfg if cfg is not None else {"helper_path": HELPER, "lingchat_data_dir": "D:\\LingChat\\data\\"},
        "call_tool": fake,
    }
    return c, fake


CLEAN_OK = {
    "ok": True, "mode": "dry-run", "scan_id": SID, "total_bytes": 2048, "total_files": 2,
    "log_path": "C:\\x\\dryrun.jsonl",
    "categories": [{"id": "thumb_cache", "status": "ok", "bytes": 2048, "files": 2, "skipped_count": 0,
                    "skipped": {"locked": 0}, "sample_paths": ["C:\\a\\thumbcache_32.db"]}],
}


class ScanTests(unittest.TestCase):
    def test_scan_command_is_fixed(self):
        c, f = ctx("pc_cleaner_scan", {"categories": ["user_temp", "user_temp"]})
        r = pc.run(c)
        self.assertTrue(r["ok"], r)
        cmd = f.calls[0][1]["command"]
        self.assertEqual(cmd, '""%s" scan --json --max-seconds 40 --exclude "D:\\LingChat\\data" --categories user_temp"' % HELPER)
        self.assertNotIn("uac", f.calls[0][1])
        self.assertIn("pc_cleaner_clean", r["note_for_assistant"])

    def test_bad_helper_rejected(self):
        for h in ["", "pc-cleaner.exe", "D:\\x\\cmd.exe", 'D:\\a&b\\pc-cleaner.exe']:
            c, f = ctx("pc_cleaner_scan", {}, cfg={"helper_path": h})
            self.assertFalse(pc.run(c)["ok"])
            self.assertEqual(f.calls, [])


class CleanTests(unittest.TestCase):
    def test_dry_run_builds_command_without_confirmation(self):
        c, f = ctx("pc_cleaner_clean", {"scan_id": SID, "categories": ["thumb_cache"], "dry_run": True}, wrap(CLEAN_OK))
        r = pc.run(c)
        self.assertTrue(r["ok"], r)
        p = f.calls[0][1]
        self.assertEqual(
            p["command"],
            '""%s" clean --json --scan-id %s --categories thumb_cache --dry-run --exclude "D:\\LingChat\\data" --max-seconds 60"' % (HELPER, SID),
        )
        self.assertNotIn("--delete", p["command"])
        self.assertNotIn("uac", p)
        self.assertEqual(r["mode"], "dry-run")
        self.assertIn("什麼都沒刪", r["message"])

    def test_delete_requires_user_confirmed_true(self):
        for v in [None, False, "true", 1]:
            args = {"scan_id": SID, "categories": ["thumb_cache"]}
            if v is not None:
                args["user_confirmed"] = v
            c, f = ctx("pc_cleaner_clean", args)
            r = pc.run(c)
            self.assertEqual(r["error"]["code"], "need_user_confirmation")
            self.assertEqual(f.calls, [])
        c, f = ctx("pc_cleaner_clean", {"scan_id": SID, "categories": ["thumb_cache"], "user_confirmed": True}, wrap(dict(CLEAN_OK, mode="delete")))
        r = pc.run(c)
        self.assertTrue(r["ok"], r)
        self.assertIn(" --delete", f.calls[0][1]["command"])

    def test_risky_categories_need_their_own_flag(self):
        for cat, param, flag in [
            ("recycle_bin", "confirm_recycle_bin", "--confirm-recycle-bin"),
            ("win_temp", "confirm_win_temp", "--confirm-win-temp"),
            ("wu_download", "confirm_wu_download", "--confirm-wu-download"),
        ]:
            c, f = ctx("pc_cleaner_clean", {"scan_id": SID, "categories": [cat], "user_confirmed": True})
            r = pc.run(c)
            self.assertEqual(r["error"]["code"], param + "_required")
            self.assertEqual(f.calls, [])
            c, f = ctx("pc_cleaner_clean", {"scan_id": SID, "categories": [cat], "user_confirmed": True, param: True}, wrap(CLEAN_OK))
            self.assertTrue(pc.run(c)["ok"])
            self.assertIn(flag, f.calls[0][1]["command"])
            self.assertEqual(f.calls[0][1].get("uac", False), cat != "recycle_bin")
            cmd = f.calls[0][1]["command"]
            if cat == "recycle_bin":
                self.assertTrue(cmd.startswith('""'))
            else:
                # UAC 模式：命令寫進 .bat，不能有外層引號
                self.assertTrue(cmd.startswith('"' + HELPER + '" clean '), cmd)
                self.assertTrue(cmd.endswith("--max-seconds 60"), cmd)

    def test_mixed_system_rejected_and_no_uac_for_dry_run(self):
        c, f = ctx("pc_cleaner_clean", {"scan_id": SID, "categories": ["win_temp", "user_temp"], "user_confirmed": True, "confirm_win_temp": True})
        self.assertEqual(pc.run(c)["error"]["code"], "mixed_system_categories")
        c, f = ctx("pc_cleaner_clean", {"scan_id": SID, "categories": ["win_temp", "user_temp"], "dry_run": True}, wrap(CLEAN_OK))
        self.assertTrue(pc.run(c)["ok"])
        self.assertNotIn("uac", f.calls[0][1])

    def test_scan_id_and_categories_validated(self):
        bad_ids = ["", "x", SID.upper(), SID[:-1] + "g", '20261205T042933Z-0f30de4"', "..\\..\\20261205T042933Z", 123]
        for sid in bad_ids:
            c, f = ctx("pc_cleaner_clean", {"scan_id": sid, "categories": ["thumb_cache"], "dry_run": True})
            self.assertEqual(pc.run(c)["error"]["code"], "bad_scan_id", sid)
            self.assertEqual(f.calls, [])
        for cats in [None, [], "thumb_cache", ["thumb_cache & del C:\\"], ["all"]]:
            c, f = ctx("pc_cleaner_clean", {"scan_id": SID, "categories": cats, "dry_run": True})
            self.assertFalse(pc.run(c)["ok"])
            self.assertEqual(f.calls, [])

    def test_helper_error_codes_are_translated(self):
        c, f = ctx("pc_cleaner_clean", {"scan_id": SID, "categories": ["thumb_cache"], "dry_run": True},
                   wrap({"ok": False, "code": "scan_expired", "error": "scan is older than 30 minutes"}, 2))
        r = pc.run(c)
        self.assertEqual(r["error"]["code"], "scan_expired")
        self.assertIn("30 分鐘", r["error"]["message"])

    def test_declined_dialog(self):
        c, f = ctx("pc_cleaner_clean", {"scan_id": SID, "categories": ["thumb_cache"], "dry_run": True}, {"ok": False, "error": "denied"})
        self.assertEqual(pc.run(c)["error"]["code"], "command_failed")

    def test_locked_files_reported(self):
        data = json.loads(json.dumps(CLEAN_OK))
        data["mode"] = "delete"
        data["categories"][0].update(status="partial", skipped={"locked": 3}, skipped_count=3)
        c, f = ctx("pc_cleaner_clean", {"scan_id": SID, "categories": ["thumb_cache"], "user_confirmed": True}, wrap(data))
        r = pc.run(c)
        self.assertIn("3 個檔案使用中", r["message"])
        self.assertIn("釋放", r["message"])


if __name__ == "__main__":
    unittest.main()
