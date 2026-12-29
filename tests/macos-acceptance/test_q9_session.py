# SPDX-License-Identifier: AGPL-3.0-only
"""In-memory package checks and isolated macOS session tests."""
import contextlib
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
import zipfile
from unittest import mock

if sys.version_info < (3, 11):
    raise unittest.SkipTest("Q9 requires Python 3.11+")

sys.path.insert(0, str(Path(__file__).resolve().parent))
if sys.platform == "win32":
    # Only the in-memory package checks run here. No POSIX or macOS system calls.
    with mock.patch.dict(sys.modules, fcntl=mock.Mock(), pwd=mock.Mock()), mock.patch.object(
            os, "getuid", return_value=1, create=True):
        import q9_session as q
else:
    import q9_session as q


def archive(files):
    data = io.BytesIO()
    with zipfile.ZipFile(data, "w") as z:
        for name, body in files.items():
            z.writestr(name, body)
    return data.getvalue()


def marketplace(version, catalog_version):
    prefix = "plugins/" + q.SIDE + "/"
    manifest = {"name": q.SIDE, "version": version}
    catalog = {"name": q.SIDE, "version": catalog_version,
               "officialPreviewUrl": q.PORTAL + "&app=codex&action=switch_official"}
    return {prefix + ".codex-plugin/plugin.json": json.dumps(manifest).encode(),
            prefix + "server/catalog.json": json.dumps(catalog).encode(),
            **{prefix + str(n): b"fixture" for n in range(11)}}


class ReceiptTests(unittest.TestCase):
    def finish(self, session, result):
        with mock.patch.object(q, "signal"), mock.patch.object(q, "execute") as run, \
                contextlib.redirect_stdout(io.StringIO()):
            if isinstance(result, BaseException):
                run.side_effect = result
            else:
                run.return_value = result
            return q.run_session(session)

    def test_receipt_failure_is_not_hidden_by_cleanup(self):
        for state in ({}, {"pending": True}):
            with self.subTest(state=state):
                session = mock.Mock(state=state)
                session.emit.side_effect = [OSError("receipt unavailable"), None, None]
                with self.assertRaisesRegex(OSError, "receipt unavailable"):
                    self.finish(session, q.Stop())
                session.cleanup.assert_called_once_with()
                self.assertIn(mock.call("run.completed", "NOT_FULL_RUN"), session.emit.call_args_list)

    def test_completed_declined_failed_and_pending_are_distinct(self):
        for result, pending, status, label in [
            (True, False, 0, "FINISHED"),
            (None, False, 0, "NOT_FULL_RUN"),
            (q.Stop(), False, 1, "NOT_FULL_RUN"),
            (OSError("fixture"), False, 1, "NOT_FULL_RUN"),
            (OSError("fixture"), True, 2, "NOT_FULL_RUN"),
            (True, True, 2, "FINISHED"),
        ]:
            with self.subTest(result=result, pending=pending):
                session = mock.Mock(state={"pending": True} if pending else {})
                self.assertEqual(self.finish(session, result), status)
                session.cleanup.assert_called_once_with()
                session.emit.assert_any_call("run.completed", label)
                session.emit.assert_any_call("end", "CHECK_CLEANUP" if pending else "SESSION_FILES_CLEAN")


class PackageTests(unittest.TestCase):
    def package(self, version, catalog_version, tamper=False, claude="0.1.0", ag="0.1.0"):
        manifest = {"name": q.BASE, "version": claude, "author": {}, "prompts": [
            {"text": q.PORTAL + "&app=claude&action=switch_official"}]}
        files = {
            "Codex-sidebar.zip": archive(marketplace(version, catalog_version)),
            "Claude.mcpb": archive({"manifest.json": json.dumps(manifest), "server/index.cjs": ""}),
            "Antigravity-App.zip": archive({"plugin.json": json.dumps({"name": q.BASE, "version": ag})}),
            "info.plist": "<plist><dict/></plist>",
            "document.wflow": "<plist><dict/></plist>",
        }
        files = {k: v.encode() if isinstance(v, str) else v for k, v in files.items()}
        pins = {k: q.digest(v) for k, v in files.items()}
        if tamper:
            files["Codex-sidebar.zip"] += b"changed"
        with mock.patch.dict(q.PIN, pins):
            return q.builds(archive(files))

    def test_cache_matches_pinned_package_version(self):
        version = json.loads((Path(__file__).resolve().parents[2] / "package.json").read_text("utf-8"))["version"]
        parts = self.package(version, version)
        self.assertEqual(len(parts["cache"]), 13)
        self.assertTrue(all(path.startswith(q.SIDE + "/" + version + "/") for path in parts["cache"]))

    def test_inconsistent_packages_cannot_select_a_cache_directory(self):
        with mock.patch.dict(q.PIN, {"Codex-sidebar.zip": ""}), self.assertRaisesRegex(q.Blocked, "MISSING_PACKAGE_PIN"):
            q.builds(b"")
        with self.assertRaisesRegex(q.Blocked, "WRONG_PACKAGE"):
            self.package("0.1.0", "0.1.0", tamper=True)
        for version, catalog in [("0.1.0", "mismatch"), ("../other", "../other"), (None, None)]:
            with self.subTest(version=version), self.assertRaises(q.Blocked):
                self.package(version, catalog)
        for client in ("claude", "ag"):
            with self.subTest(client=client), self.assertRaises(q.Blocked):
                self.package("0.1.0", "0.1.0", **{client: "mismatch"})
        with self.assertRaises(q.Blocked):
            self.package("9.9.9", "9.9.9")


@unittest.skipUnless(sys.platform == "darwin", "uses renamex_np")
class SessionTests(unittest.TestCase):
    def setUp(self):
        self.enterContext(contextlib.redirect_stdout(io.StringIO()))
        from types import SimpleNamespace
        original_stat = os.stat
        def fixture_stat(path, *args, **kwargs):
            if path == "/dev/console":
                return SimpleNamespace(st_uid=q.UID)
            return original_stat(path, *args, **kwargs)
        self.enterContext(mock.patch.object(q.os, "stat", side_effect=fixture_stat))
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name).resolve()
        self.kit = self.home / "kit"
        self.kit.mkdir(mode=0o700)
        self.files = {n: {"dir/plugin.json": b"test"} for n in q.targets(self.home, self.kit)}
        self.files["market"].update(marketplace("0.1.0", "0.1.0"))
        self.files["claude"] = {"": b"local package"}
        self.events = {}
        self.session = self.reopen()
        for p in self.session.paths.values():
            p.parent.mkdir(parents=True, exist_ok=True)
        self.cfg = self.session.toml
        self.base = b'# keep me\n[plugins."other@other"]\nenabled=true'
        self.cfg.write_bytes(self.base)
        self.cfg.chmod(0o600)

    def reopen(self):
        return q.Session(self.home, self.kit, self.files, self.events.__setitem__)

    def clean(self):
        self.assertEqual(q.read(self.cfg), self.base)
        self.assertFalse(q.present(self.session.journal))
        for k, p in self.session.paths.items():
            self.assertFalse(q.present(p))
            self.assertFalse(q.present(self.session.stage(k)))

    def test_rollback_after_reopen(self):
        ino = self.cfg.stat().st_ino
        self.session.codex()
        self.assertIn(q.SIDE.encode(), self.cfg.read_bytes())
        self.assertNotIn(self.base[:9], self.session.journal.read_bytes())
        for k in ("ag", "claude", "menu_codex", "menu_claude"):
            self.session.put(k)
        self.reopen().cleanup()
        self.clean()
        self.assertEqual(self.cfg.stat().st_ino, ino)
        self.assertEqual(self.cfg.stat().st_mode & 0o777, 0o600)

    def test_modified_config_is_not_reverted(self):
        self.session.codex()
        original = self.cfg.read_bytes()
        edited = original + b"# concurrent edit\n"
        self.cfg.write_bytes(edited)
        self.session.cleanup()
        self.assertEqual(self.cfg.read_bytes(), edited)
        self.assertIn("config", self.reopen().state)
        self.assertTrue(self.session.paths["cache"].is_dir())

    def test_replaced_config(self):
        self.session.codex()
        p = self.cfg.with_suffix(".replacement")
        p.write_bytes(self.cfg.read_bytes())
        os.replace(p, self.cfg)
        self.session.cleanup()
        self.assertIn("config", self.reopen().state)

    def resave(self, change=lambda b: b):
        self.session.codex()
        replacement = self.cfg.with_suffix(".resave")
        q.write_new(replacement, change(self.cfg.read_bytes()))
        os.replace(replacement, self.cfg)
        self.session.cleanup()
        self.assertIn("config", self.reopen().state)
        return self.cfg.stat().st_ino

    def test_recheck_unchanged_atomic_save(self):
        ino = self.resave()
        self.assertEqual(self.events["config.cleanup"], "CONFIG_REPLACED")
        q.execute(self.reopen())
        self.clean()
        self.assertEqual(self.cfg.stat().st_ino, ino)
        self.assertEqual(self.events["codex.config.resave"], "IDENTICAL_CONTENT")
        self.assertEqual(self.events["codex.config"], "ORIGINAL_BYTES")

    def test_recheck_preserves_same_length_user_change(self):
        self.resave(lambda b: b.replace(b"keep me", b"changed"))
        changed = self.cfg.read_bytes()
        q.execute(self.reopen())
        self.assertEqual(self.cfg.read_bytes(), changed)
        self.assertIn("config", self.reopen().state)

    def test_recheck_preserves_changed_registration(self):
        self.resave(lambda b: b.replace(b"enabled = true", b"enabled = false"))
        changed = self.cfg.read_bytes()
        q.execute(self.reopen())
        self.assertEqual(self.cfg.read_bytes(), changed)
        self.assertIn("config", self.reopen().state)

    def test_recheck_requires_verified_cache(self):
        self.resave()
        prior = self.cfg.read_bytes()
        (self.session.paths["cache"] / "dir/plugin.json").write_bytes(b"modified")
        q.execute(self.reopen())
        self.assertEqual(self.cfg.read_bytes(), prior)
        self.assertIn("cache", self.reopen().state)

    def test_resave_keeps_removal_prompts(self):
        def inspect_and_resave(key, menu):
            replacement = self.cfg.with_suffix(".resave")
            q.write_new(replacement, self.cfg.read_bytes())
            os.replace(replacement, self.cfg)
            return True, menu
        with mock.patch.object(q, "app_check", return_value="1"), \
             mock.patch.object(q, "processes", return_value={}), \
             mock.patch.object(self.session, "inspect", side_effect=inspect_and_resave), \
             mock.patch.object(q, "host_status", return_value=True), \
             mock.patch.object(q, "answer", return_value="YES"):
            self.session.task("codex", True)
        self.clean()
        for item in ("codex.removed", "codex.D1.removed", "codex.E3.history"):
            self.assertEqual(self.events[item], "YES")

    def test_recheck_rejects_replacement_during_verification(self):
        self.resave()
        held = self.cfg.open("rb")
        self.addCleanup(held.close)
        old_bytes = self.cfg.read_bytes()
        resumed = self.reopen()
        def verify_and_replace(key):
            self.session.verify(key)
            if key == "cache":
                p = self.cfg.with_suffix(".other")
                q.write_new(p, b"# user edit\n")
                os.replace(p, self.cfg)
        with mock.patch.object(resumed, "verify", side_effect=verify_and_replace):
            q.execute(resumed)
        self.assertEqual(self.events["config.cleanup"], "CONFIG_RACE")
        self.assertEqual(self.cfg.read_bytes(), b"# user edit\n")
        self.assertEqual(held.read(), old_bytes)
        self.assertIn("config", self.reopen().state)

    def test_occupied_market_and_symlink(self):
        for k in ("market", "ag", "cache", "claude"):
            p = self.session.paths[k]
            p.symlink_to(self.cfg)
            with self.assertRaises(q.Blocked):
                self.session.put(k)
            self.session.cleanup()
            self.assertTrue(p.is_symlink())
            p.unlink()
        self.clean()

    def test_preexisting_registration(self):
        self.cfg.write_bytes(self.base + q.config_block(self.kit, "exists"))
        with self.assertRaises(q.Blocked):
            self.session.codex()
        self.assertFalse(self.session.state)

    def test_never_replace_late_target(self):
        publish = q.publish
        def competitor(src, dest):
            dest.mkdir()
            publish(src, dest)
        with mock.patch.object(q, "publish", competitor), self.assertRaises(OSError):
            self.session.put("ag")
        self.session.cleanup()
        self.assertTrue(self.session.paths["ag"].is_dir())
        self.assertFalse(self.session.state)

    def test_unknown_nested_file(self):
        self.session.put("ag")
        p = self.session.paths["ag"]/"other"
        p.write_bytes(b"retain")
        self.session.cleanup()
        self.assertEqual(p.read_bytes(), b"retain")
        self.assertIn("ag", self.session.state)

    def test_modified_import_archive(self):
        self.session.put("claude")
        p = self.session.paths["claude"]
        p.write_bytes(b"new")
        self.session.cleanup()
        self.assertEqual(p.read_bytes(), b"new")

    def test_mid_stage_interruption(self):
        with mock.patch.object(q, "publish", side_effect=q.Stop), self.assertRaises(q.Stop):
            self.session.put("ag")
        self.assertFalse(self.session.paths["ag"].exists())
        self.reopen().cleanup()
        self.clean()

    def test_ctrl_c_while_viewing(self):
        with mock.patch.object(q, "app_check", return_value="1"), \
             mock.patch.object(q, "processes", return_value={}), \
             mock.patch.object(q, "answer", side_effect=KeyboardInterrupt), \
             self.assertRaises(KeyboardInterrupt):
            self.session.task("codex", True)
        self.clean()

    def test_full_scripted_pass(self):
        with mock.patch.object(q, "app_check", return_value="1"), \
             mock.patch.object(q, "processes", return_value={}), \
             mock.patch.object(q, "host_status", return_value=True), \
             mock.patch.object(q, "answer", return_value="YES"), \
             mock.patch.object(q, "choice", side_effect=["9", "1"]):
            q.execute(self.session)
        self.clean()
        self.assertEqual(self.events["claude.D3.removal"], "REMOVED_BY_USER")
        self.assertEqual(self.events["codex.D2.runtime"], "NOT_OBSERVED")
        for host in q.APPS:
            self.assertIn(host+".E3.history", self.events)

    def test_no_host_no_evidence(self):
        with mock.patch.object(q, "host_status", return_value=False), mock.patch.object(q, "answer", return_value="YES"):
            self.assertFalse(self.session.assess("ag", "observed", ""))
        self.assertEqual(self.events["ag.observed"], "HOST_NOT_CONFIRMED")

    def test_denied_consent(self):
        with mock.patch.object(q, "choice", return_value=""):
            q.execute(self.session)
        self.clean()

    def test_exclusive(self):
        with q.exclusive(self.kit), self.assertRaises(BlockingIOError), q.exclusive(self.kit):
            self.fail("second session should not run")


if __name__ == "__main__":
    with contextlib.redirect_stdout(io.StringIO()):
        unittest.main()
