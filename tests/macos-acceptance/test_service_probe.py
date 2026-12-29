# SPDX-License-Identifier: AGPL-3.0-only
import hashlib
import json
import os
from pathlib import Path
import plistlib
import runpy
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from service_probe import (HOSTS, WATCHED, handler_preflight, cache_entry, changes, pbs_entry,
                           removal_outcome, service_files, snapshot)


class Observations(unittest.TestCase):
    def test_gateway_changes_are_separate_from_the_claude_client_preferences(self):
        with tempfile.TemporaryDirectory() as folder:
            home = Path(folder)
            support = home / "Library/Application Support"
            prefs = support / "Claude/config.json"
            prefs.parent.mkdir(parents=True)
            prefs.write_bytes(b"{}")
            desktop = support / "Claude-3p"
            library = desktop / "configLibrary"
            library.mkdir(parents=True)
            files = [desktop / "claude_desktop_config.json", library / "_meta.json",
                     library / "7dcf4976-a81d-4e4d-9bdc-cd142f5b4f8b.json"]
            for path in files:
                path.write_bytes(b"{}")
            before = snapshot(home)
            prefs.write_bytes(b'{"theme":"dark"}')
            opened = snapshot(home)
            self.assertEqual(changes(before, opened), {"claude.settings": "STAT_CHANGED"})
            for path in files:
                path.write_bytes(b'{"fixture":1}')
            with patch.object(Path, "open", side_effect=AssertionError):
                after = snapshot(home)
            self.assertEqual(changes(opened, after), {key: "STAT_CHANGED" for key in
                             ("claude3p.desktop", "claude3p.meta", "claude3p.gateway")})

    def test_external_profiles_are_observed_even_when_only_file_data_changes(self):
        with tempfile.TemporaryDirectory() as folder:
            home = Path(folder)
            library = home / WATCHED["claude3p.library"]
            library.mkdir(parents=True)
            fixture = library / "private-label.json"
            fixture.write_text("first")
            with patch.object(Path, "open", side_effect=AssertionError):
                before = snapshot(home)
            fixture.write_text("second version")
            after = snapshot(home)
            self.assertEqual(changes(before, after), {"claude3p.library": "STAT_CHANGED"})
            self.assertNotIn("private-label", repr(after))
            self.assertNotIn("second version", repr(after))

    def test_library_disappearing_while_opening_is_unobservable(self):
        with tempfile.TemporaryDirectory() as folder:
            home = Path(folder)
            library = home / WATCHED["claude3p.library"]
            library.mkdir(parents=True)
            with patch("service_probe.os.open", side_effect=FileNotFoundError):
                self.assertEqual(snapshot(home)["claude3p.library"], "unknown")

    def test_external_profile_symlink_is_unobservable(self):
        with tempfile.TemporaryDirectory() as folder:
            home = Path(folder)
            library = home / WATCHED["claude3p.library"]
            library.mkdir(parents=True)
            (library / "redirect.json").symlink_to(home / "absent")
            self.assertEqual(snapshot(home)["claude3p.library"], "unknown")

    def test_redirected_gateway_library_cannot_be_reported_as_unchanged(self):
        with tempfile.TemporaryDirectory() as folder:
            home = Path(folder)
            desktop = home / "Library/Application Support/Claude-3p"
            desktop.mkdir(parents=True)
            (desktop / "configLibrary").symlink_to(home, target_is_directory=True)
            delta = changes(snapshot(home), snapshot(home))
            for key in ("claude3p.library", "claude3p.meta", "claude3p.gateway"):
                self.assertEqual(delta[key], "UNOBSERVED")

    def test_q10_negative_observations_cannot_pass_removal(self):
        for answer in ("2", "0", "", "SKIP", None):
            self.assertEqual(removal_outcome(answer, True, "1"), "NOT_OBSERVED")
        self.assertEqual(removal_outcome("1", False, "1"), "CHECK_FILES")
        self.assertEqual(removal_outcome("1", True, "1"), "GONE")
        self.assertEqual(removal_outcome("1", True, "2"), "STILL_PRESENT")
        self.assertEqual(removal_outcome("1", True, None), "SKIP")

    def test_separate_file_changes_from_missing_permission(self):
        with tempfile.TemporaryDirectory() as folder:
            home = Path(folder)
            a = snapshot(home)
            f = home / WATCHED["codex.settings"]
            f.parent.mkdir()
            f.touch()
            b = snapshot(home)
            self.assertEqual(changes(a, b), {"codex.settings": "CREATED"})
            replacement = f.with_name("other")
            replacement.touch()
            replacement.replace(f)
            c = snapshot(home)
            self.assertEqual(changes(b, c), {"codex.settings": "REPLACED"})
            f.write_bytes(b"example")
            d = snapshot(home)
            self.assertEqual(changes(c, d), {"codex.settings": "STAT_CHANGED"})
            f.unlink()
            self.assertEqual(changes(d, snapshot(home)), {"codex.settings": "REMOVED"})
            with patch.object(Path, "lstat", side_effect=PermissionError):
                inaccessible = snapshot(home)
            self.assertEqual(set(changes(a, inaccessible).values()), {"UNOBSERVED"})

    def test_does_not_read_config_or_follow_redirect(self):
        with tempfile.TemporaryDirectory() as folder:
            home = Path(folder)
            (home / "empty").mkdir()
            (home / ".codex").symlink_to(home / "empty", target_is_directory=True)
            with patch.object(Path, "open", side_effect=AssertionError):
                result = snapshot(home)
            self.assertEqual(result["codex.auth"], "unknown")
            self.assertEqual(result["codex.settings"], "unknown")

    def test_unexpected_registry_format_does_not_mean_removed(self):
        path = Path("/tmp/qa.workflow")
        for row in ('NSBundlePath', 'NSBundlePath = "/tmp/qa.workflow',
                    'NSBundlePath: "/tmp/qa.workflow"', 'PreviousNSBundlePath = "/tmp/qa.workflow";'):
            self.assertEqual(cache_entry(row, path), "UNKNOWN")
        self.assertEqual(cache_entry('NSBundlePath = "/other.workflow";\nNSBundlePath = ?', path), "UNKNOWN")
        self.assertEqual(cache_entry('   NSBundlePath = /tmp/qa.workflow;', path), "FOUND")

    def test_missing_dump_does_not_mean_removed(self):
        path = Path("/tmp/qa.workflow")
        self.assertEqual(cache_entry("", path), "UNKNOWN")
        self.assertEqual(cache_entry(None, path), "UNKNOWN")
        self.assertEqual(cache_entry('NSBundlePath = "/tmp/qa.workflow.old";', path), "NOT_LISTED")
        self.assertEqual(cache_entry('NSBundlePath = "/tmp/qa.workflow";', path), "FOUND")


class Workflows(unittest.TestCase):
    @staticmethod
    def render(host):
        src = Path(__file__).resolve().parents[2] / "src-tauri/src/portal_package/mac_services"
        url = f"cca://portal?flavor=example&portal=example-portal&app={host}&action=switch_official"
        params = dict(title="CCA-App-Manager", url=url.replace("&", "&amp;"), bundle_id=HOSTS[host])
        info, flow = ((src / p).read_text().format(**params).encode()
                      for p in ("info.plist", "document.wflow"))
        return info, flow, url

    def test_crossed_workflows_and_unexpected_actions_are_blocked(self):
        c, cf, url = self.render("codex")
        a, af, wrong = self.render("claude")
        for args in [(a, cf, url), (c, af, url), (c, cf, wrong),
                     (c, cf.replace(b"switch_official", b"switch_saved_provider"), url)]:
            with self.assertRaises(ValueError):
                service_files("codex", *args)
        self.assertIn("Contents/Info.plist", service_files("codex", c, cf, url))
        self.assertIn("Contents/document.wflow", service_files("claude", a, af, wrong))

    @unittest.skipUnless(sys.platform == "darwin", "macOS Services")
    def test_native_parser_receives_only_the_intended_host_without_registration(self):
        with tempfile.TemporaryDirectory() as folder:
            for host in HOSTS:
                info, workflow, url = self.render(host)
                root = Path(folder) / (host + ".workflow")
                (root / "Contents").mkdir(parents=True)
                for k, v in service_files(host, info, workflow, url).items():
                    (root / k).write_bytes(v)
                probe = subprocess.run(["/System/Library/CoreServices/pbs", "-read_bundle", root],
                                       check=True, capture_output=True, timeout=8, text=True)
                output = probe.stdout + probe.stderr
                self.assertTrue(pbs_entry(output, host))
                for other in HOSTS.keys() - {host}:
                    self.assertFalse(pbs_entry(output, other))


class HandlerPreflight(unittest.TestCase):
    def test_custom_build_uses_its_own_preview_identity(self):
        path = str(Path(__file__).with_name("service_probe.py"))
        with patch.dict(os.environ, CCA_MAC_PORTAL="example://portal?flavor=Test&portal=Demo",
                        CCA_MAC_BUNDLE_ID="com.example.test", CCA_MAC_EXECUTABLE="Fixture"):
            config = runpy.run_path(path)
        self.assertEqual(config["SCHEME"], "example")
        self.assertEqual(config["BUNDLE_ID"], "com.example.test")
        self.assertEqual(config["EXECUTABLE"], "Fixture")
        expected = hashlib.sha256(b"Test\0Demo").hexdigest()[:24]
        self.assertEqual(config["BASE"], "cca-portal-" + expected)
        with patch.dict(os.environ, CCA_MAC_PORTAL='example://portal?flavor=Test&portal=Demo"'):
            with self.assertRaises(ValueError):
                runpy.run_path(path)

    def test_service_probe_accepts_only_the_neutral_menu_for_the_bound_host(self):
        sample = ('NSMessage = runWorkflowAsService;\nNSApplicationIdentifier = "com.openai.codex";\n'
                  'default = "CCA-App-Manager · 预览切回官方";')
        self.assertTrue(pbs_entry(sample, "codex"))
        self.assertFalse(pbs_entry(sample, "claude"))
        self.assertFalse(pbs_entry(sample.replace("CCA-App-Manager", "Other"), "codex"))
        self.assertFalse(pbs_entry(sample.replace("预览切回官方", "无关操作"), "codex"))
        self.assertFalse(pbs_entry(sample + '\ndefault = "Other";', "codex"))
        escaped = "".join(ch if ch.isascii() else f"\\U{ord(ch):04x}" for ch in sample)
        self.assertTrue(pbs_entry(escaped, "codex"))
        self.assertTrue(pbs_entry(escaped.replace("\\U00b7", "\\U00B7"), "codex"))

    def test_same_version_is_not_evidence_of_the_right_build_or_default(self):
        with tempfile.TemporaryDirectory() as folder:
            app = Path(folder) / "Manager.app"
            other = Path(folder) / "Other.app"
            other.mkdir()
            exe = app / "Contents/MacOS/cca-app-manager"
            exe.parent.mkdir(parents=True)
            exe.write_bytes(b"reviewed")
            digest = hashlib.sha256(b"reviewed").hexdigest()
            manifest = Path(__file__).resolve().parents[2] / "src-tauri/tauri.conf.json"
            version = json.loads(manifest.read_text(encoding="utf-8"))["version"]
            info = {"CFBundleIdentifier": "com.example.workbench", "CFBundleExecutable": exe.name,
                    "CFBundleShortVersionString": version}
            plist = app / "Contents/Info.plist"
            with patch("service_probe._default_manager") as handler, patch("service_probe.subprocess.run") as verify:
                handler.return_value = str(app)
                for schemes in [[], ["other"], ["cca", "other"], ["cca", "cca"]]:
                    info["CFBundleURLTypes"] = [{"CFBundleURLSchemes": schemes}]
                    plist.write_bytes(plistlib.dumps(info))
                    self.assertEqual(handler_preflight(app, digest), ["WRONG_SCHEME"])
                info["CFBundleURLTypes"] = [{"CFBundleURLSchemes": ["cca"]}]
                plist.write_bytes(plistlib.dumps(info))
                self.assertEqual(handler_preflight(app, "0" * 64), ["OTHER_BUILD"])
                handler.return_value = None
                self.assertEqual(handler_preflight(app, digest), ["NO_HANDLER"])
                handler.return_value = str(other)
                self.assertEqual(handler_preflight(app, digest), ["OTHER_COPY"])
                verify.assert_not_called()
                handler.return_value = str(app)
                self.assertEqual(handler_preflight(app, digest), [])
                self.assertEqual(verify.call_args.args[0], ["/usr/bin/codesign", "--verify", "--deep", "--strict", app])
                verify.side_effect = subprocess.CalledProcessError(1, "codesign")
                with self.assertRaises(subprocess.CalledProcessError):
                    handler_preflight(app, digest)
