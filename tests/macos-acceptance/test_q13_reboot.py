# SPDX-License-Identifier: AGPL-3.0-only
"""Use real plist parsing and a fake home. Never update the system Services menu."""
import contextlib
import io
import json
from pathlib import Path
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

if sys.platform != "darwin":
    raise unittest.SkipTest("requires macOS")
sys.path.insert(0, str(Path(__file__).resolve().parent))
import q13_reboot as q


def snapshot():
    result = dict(defaultApp=str(q.APP), paths=[str(q.APP)], manager=[])
    for i, (k, name) in enumerate(q.FILES.items()):
        p = Path("/Applications", name + ".app")
        result[k] = [dict(pid=i + 50, ready=True, app=str(p), exe=str(p / "Contents/MacOS" / name))]
    return result


class ServiceRefresh(unittest.TestCase):
    def test_cache_refresh_tolerates_async_registration_and_removal(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "temporary.workflow"
            absent = 'NSBundlePath = "/unrelated.workflow";'
            listed = f'NSBundlePath = "{path}";'
            for exists, expected, first, last in (
                (True, "FOUND", absent, listed),
                (False, "NOT_LISTED", listed, absent),
            ):
                if exists:
                    path.mkdir()
                else:
                    path.rmdir()
                responses = iter((first, last))

                def query(*args, **kwargs):
                    if args[0] == q.PBS:
                        self.assertEqual(args[1:], ("-dump",))
                        return next(responses)
                    self.assertEqual(args[0], "/usr/bin/osascript")
                    self.assertIn("NSUpdateDynamicServices", args[-1])
                    return ""

                with patch.object(q, "run", side_effect=query), patch.object(q.time, "sleep"):
                    self.assertEqual(q.rescan(path), expected)

    def test_refresh_error_does_not_hide_a_registration(self):
        path = Path("/not-installed.workflow")
        listed = f'NSBundlePath = "{path}";'
        with patch.object(q, "run", side_effect=[OSError()] + [listed] * 6), patch.object(q.time, "sleep"):
            self.assertEqual(q.rescan(path), "FOUND")

    def test_empty_or_unavailable_registry_is_not_success(self):
        with patch.object(q, "run", return_value=""), patch.object(q.time, "sleep"):
            self.assertEqual(q.rescan(Path("/not-installed.workflow")), "UNKNOWN")
        with patch.object(q, "run", side_effect=OSError):
            self.assertEqual(q.rescan(Path("/not-installed.workflow")), "UNKNOWN")


class Reboot(unittest.TestCase):
    def setUp(self):
        stack = contextlib.ExitStack()
        self.addCleanup(stack.close)
        self.temp = Path(stack.enter_context(tempfile.TemporaryDirectory())).resolve()
        self.root = self.temp / "private"
        self.root.mkdir(mode=0o700)
        self.services = self.temp / "Services"
        self.services.mkdir(mode=0o700)
        self.src = Path(__file__).resolve().parents[2] / "src-tauri/src/portal_package/mac_services"
        self.templates = {k: (self.src / k).read_bytes() for k in q.PINS}
        self.events = []
        self.emit = lambda a, b: self.events.append((a, b))
        self.menu = q.TemporaryMenu(self.root, self.services, self.templates, self.emit)
        self.actions = q.RebootRun(self.emit, self.menu)
        self.os = snapshot()
        self.opend = []
        self.live = []
        self.before = {k: None for k in q.probe.WATCHED}
        self.config = dict(uid=q.UID, boot="old", stamps=dict.fromkeys(q.CORE,"mock"), clients=dict.fromkeys(q.CLIENTS,"1.0"))
        self.zip = self.root / "go"
        self.zip.write_bytes(b"test marker")
        original = q.run

        def simulate(*cmd, **options):
            if cmd[:2] == (q.PBS, "-read_bundle"):
                self.assertEqual(Path(cmd[2]).parent, self.services)
                return original(*cmd, **options)
            if cmd == ("/usr/bin/open", q.url("codex")):
                self.opend.append(cmd)
                self.launch()
                return ""
            raise AssertionError(cmd)

        def patcher(module, key, *args, **kw):
            return stack.enter_context(patch.object(module, key, *args, **kw))
        for key, value in dict(HOME=self.temp, KIT=self.root, SERVICES=self.services,
                               run=simulate, foreground=lambda: None, state=lambda: self.os,
                               verified=lambda: self.os, boot=lambda: "new").items():
            patcher(q, key, value)
        patcher(q, "inventory", return_value=self.config["clients"])
        patcher(q, "rescan", side_effect=lambda p: "FOUND" if p.exists() else "NOT_LISTED")
        patcher(q.probe, "snapshot", side_effect=lambda home: dict(self.before))
        patcher(q.time, "sleep")
        patcher(q.signal, "signal")
        patcher(q.sys.stdin, "isatty", return_value=True)
        stack.enter_context(contextlib.redirect_stdout(io.StringIO()))
        patcher(q.sys.stdout, "isatty", return_value=True)
        self.answer = patcher(q, "ask")

    def launch(self):
        self.os["manager"] = [dict(pid=81, ready=True, started=time.time(),
                                   exe=str(q.EXE), app=str(q.APP))]

    def test_cross_menu_cold_and_clean(self):
        def reply(prompt, *args):
            if "退出后输入" in prompt:
                self.os["manager"] = []
            if "取消后没重现" in prompt:
                self.launch()
            return "1"
        self.answer.side_effect = reply
        self.actions.menus()
        for host in q.probe.HOSTS:
            prefix = "D1." + host
            self.assertIn((prefix + ".cold", "OBSERVED"), self.events)
            self.assertIn((prefix + ".removal", "GONE"), self.events)
            self.assertIn((prefix + ".host_after", "SAME_PROCESS"), self.events)
        self.assertFalse(self.opend)
        self.assertFalse(list(self.services.iterdir()))
        self.assertFalse(self.menu.journal.exists())

    def test_direct_cold_exactly_once(self):
        self.answer.return_value = "1"
        self.actions.direct()
        self.assertEqual(self.actions.cold, "OBSERVED")
        self.assertEqual(len(self.opend), 1)

    def test_pid_not_observed_does_not_pass(self):
        self.answer.return_value = "1"
        with patch.object(q, "run", return_value=""):
            self.actions.direct()
        self.assertEqual(self.actions.cold, "INCOMPLETE")

    def test_restored_skip_never_opens(self):
        self.launch()
        self.answer.return_value = ""
        self.actions.direct()
        self.actions.menus()
        self.assertFalse(self.opend)
        self.assertFalse(list(self.services.iterdir()))

    def test_two_menu_absences_cannot_pass(self):
        self.answer.side_effect = ["1", "2", "2"]
        self.actions.menus()
        self.assertFalse(list(self.services.iterdir()))
        self.assertFalse(any(v in ("OBSERVED", "GONE") for k, v in self.events))
        self.assertFalse(self.opend)

    def test_manual_interrupt_reclaims_only_own_service(self):
        (self.services / "Other.workflow").mkdir()
        with self.assertRaises(KeyboardInterrupt):
            with self.menu.temporary("claude"):
                raise KeyboardInterrupt
        self.assertEqual([p.name for p in self.services.iterdir()], ["Other.workflow"])
        self.assertFalse(self.menu.journal.exists())

    def test_interrupt_recover_via_persisted_identity(self):
        with self.menu.temporary("codex") as p:
            copy = q.TemporaryMenu(self.root, self.services, self.templates, self.emit)
            copy.cleanup()
            self.assertFalse(q.exists(p))
        self.assertFalse(self.menu.journal.exists())

    def test_changed_target_never_deleted(self):
        with self.assertRaises(q.Halt):
            with self.menu.temporary("codex") as p:
                (p / "other").write_bytes(b"keep")
        self.assertTrue((p / "other").exists())
        self.assertTrue((p / "Contents/Info.plist").exists())
        self.assertTrue(self.menu.journal.exists())

    def test_manual_collision_untouched(self):
        old = self.services / "CCA-App-Manager-existing.workflow"
        old.mkdir()
        with self.assertRaises(q.Halt):
            with self.menu.temporary("codex"):
                self.fail()
        self.assertTrue(old.is_dir())
        self.assertFalse(self.menu.journal.exists())

    def test_link_rejected_on_recovery(self):
        other = self.temp / "keep"
        other.mkdir()
        with self.assertRaises(q.Halt):
            with self.menu.temporary("claude") as p:
                p.rename(self.temp / "moved")
                p.symlink_to(other)
        self.assertTrue(other.is_dir())
        self.assertTrue(p.is_symlink())

    def test_failed_parser_cleans(self):
        with patch.object(q.probe, "pbs_entry", return_value=False), self.assertRaises(q.Halt):
            with self.menu.temporary("codex"):
                self.fail()
        self.assertFalse(list(self.services.iterdir()))

    def test_metadata_change_is_not_success(self):
        def change(*args):
            self.before["codex.auth"] = (1, 42, 2, 100)
            return "1"
        self.answer.side_effect = change
        self.actions.direct()
        self.assertTrue(self.actions.blocked)
        self.assertEqual(self.actions.cold, "INCOMPLETE")

    def test_competing_or_old_app_rejected(self):
        self.launch()
        self.os["paths"].append("/tmp/other.app")
        with self.assertRaises(q.Halt):
            q.binding(self.os, time.time())
        self.os["paths"].pop()
        self.os["manager"][0]["started"] -= 15
        with self.assertRaises(q.BindingError):
            q.binding(self.os, time.time())

    def test_session_same_boot_no_effect(self):
        with patch.object(q, "validate_user", return_value=False):
            q.run_session(self.config, self.templates, self.zip)
        self.assertTrue(self.zip.exists())
        self.assertFalse(list(self.root.glob("receipt-*")))
        self.assertFalse(self.opend)

    def test_after_boot_skip_optional(self):
        self.answer.side_effect = ["1", "", ""]
        with patch.object(q, "validate_user", return_value=True):
            q.run_session(self.config, self.templates, self.zip)
        self.assertFalse(self.zip.exists())
        receipt, = self.root.iterdir()
        records = [json.loads(row) for row in receipt.read_text().splitlines()]
        self.assertEqual(records[-1][1:], ["END", "FINISHED"])
        self.assertEqual(receipt.stat().st_mode & 0o777, 0o600)
        self.assertNotIn(str(self.temp), receipt.read_text())
        self.assertEqual(len(self.opend), 1)

    def test_reboot_full_manual_path_with_optional_links(self):
        def action(prompt,*args):
            if "退出后输入" in prompt:
                self.os["manager"] = []
            if "取消后没重现" in prompt and not self.os["manager"]:
                self.launch()
            return "1"
        self.answer.side_effect = action
        with patch.object(q, "validate_user", return_value=True):
            q.run_session(self.config,self.templates,self.zip)
        receipt, = self.root.iterdir()
        got = {k:v for _,k,v in map(json.loads, receipt.read_text().splitlines())}
        self.assertEqual(got['END'], 'FINISHED')
        self.assertEqual(got['A5'], 'OBSERVED')
        self.assertEqual(len(self.opend), 1)
        for host in q.probe.HOSTS:
            self.assertEqual(got['D1.'+host+'.cold'], 'OBSERVED')
            self.assertEqual(got['D1.'+host+'.removal'], 'GONE')
            for key in ('account_status','switch_official','switch_saved_provider'):
                self.assertEqual(got[host+'.'+key+'.target'], 'MATCH')
        for host in q.CLIENTS:
            for key in ('topup','usage','keys'):
                self.assertEqual(got['host.'+host+'.'+key], 'CORRECT')
        self.assertFalse(list(self.services.iterdir()))

    def test_unchanged_boot_rejected_and_wrong_build_stops(self):
        import hashlib
        with patch.object(q, "EXE", self.zip), patch.object(q, "SHA", hashlib.sha256(b"test marker").hexdigest()):
            self.assertFalse(q.validate_user(self.config, "old"))
            self.assertTrue(q.validate_user(self.config, "new"))
            self.zip.write_bytes(b"replaced")
            with self.assertRaises(q.Halt):
                q.validate_user(self.config, "new")

    def test_stop_in_menu_releases_then_records(self):
        def reply(prompt, *args):
            if "退出后输入" in prompt:
                self.os["manager"] = []
            if "只看，不要点击" in prompt:
                raise q.Halt("stop")
            return "1"
        self.answer.side_effect = reply
        with patch.object(q, "validate_user", return_value=True), self.assertRaises(q.Halt):
            q.run_session(self.config,self.templates,self.zip)
        self.assertTrue(self.zip.exists())
        receipt, = self.root.glob("receipt-*")
        self.assertIn("STOPPED",receipt.read_text())
        self.assertFalse(self.menu.journal.exists())
        self.assertFalse(list(self.services.iterdir()))
