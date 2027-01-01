# SPDX-License-Identifier: AGPL-3.0-only
"""Run with python3 scripts/test-compact-appimage.py. No AppImages are executed."""
import importlib.util
import os
import struct
import tempfile
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location("compact", Path(__file__).with_name("compact-appimage.py"))
compact = importlib.util.module_from_spec(spec)
spec.loader.exec_module(compact)


spec = importlib.util.spec_from_file_location("verify", Path(__file__).with_name("verify-linux-package-modes.py"))
verify = importlib.util.module_from_spec(spec)
spec.loader.exec_module(verify)


class LinuxPayloadTest(unittest.TestCase):
    def test_wrong_missing_and_duplicate_bundle_types_are_rejected(self):
        for suffix, marker in [(".deb", b"DEB"), (".rpm", b"RPM"), (".AppImage", b"APP")]:
            package = Path("manager" + suffix)
            prefix = b"__TAURI_BUNDLE_TYPE_VAR_"
            verify.check_bundle_type(package, prefix + marker)
            for bad in (b"", prefix + b"UNK", prefix + marker + prefix + marker,
                        prefix + (b"DEB" if marker != b"DEB" else b"APP")):
                with self.assertRaisesRegex(SystemExit, "bundle type"):
                    verify.check_bundle_type(package, bad)

    def test_missing_misplaced_non_executable_and_foreign_webkit_helpers_are_rejected(self):
        package = Path("test.AppImage")
        root = "usr/lib/x86_64-linux-gnu/webkit2gtk-4.1"
        path = root + "/WebKitNetworkProcess"
        elf = bytearray(64)
        elf[:6] = b"\x7fELF\x02\x01"
        struct.pack_into("<H", elf, 18, 62)
        members = {root+"/"+f: "-rwxr-xr-x" for f in ("WebKitWebProcess", "WebKitNetworkProcess")}
        members[root+"/injected-bundle/libwebkit2gtkinjectedbundle.so"] = "-rw-r--r--"
        library = "usr/lib/libwebkit2gtk-4.1.so.0"
        members[library] = "-rw-r--r--"
        contents = {k:bytes(elf) for k in members}
        contents[library] += b"././/lib/x86_64-linux-gnu/webkit2gtk-4.1\0"
        verify.check_webkit(package, members, contents.__getitem__)
        for key in members:
            with self.assertRaises(SystemExit):
                verify.check_webkit(package, {k:v for k,v in members.items() if k != key}, contents.__getitem__)
        for mode in ("-rw-r--r--", "-rwxrwxrwx", "lrwxrwxrwx"):
            with self.assertRaises(SystemExit):
                verify.check_webkit(package, {**members, path:mode}, contents.__getitem__)
        with self.assertRaises(SystemExit):
            verify.check_webkit(package, {k.replace("lib/x86_64-linux-gnu", "lib64"):v for k,v in members.items()},
                                contents.__getitem__)
        struct.pack_into("<H", elf, 18, 183)
        contents[path] = bytes(elf)
        with self.assertRaises(SystemExit):
            verify.check_webkit(package, members, contents.__getitem__)


def image():
    # Minimal synthetic type 2 runtime with four metadata sections and a string table.
    data = bytearray(1080)
    data[:11] = b"\x7fELF\x02\x01\x01\x00AI\x02"
    struct.pack_into("<H", data, 18, 62)
    struct.pack_into("<Q", data, 40, 640)
    struct.pack_into("<HHH", data, 58, 64, 6, 1)
    names = b"\x00.shstrtab\x00.digest_md5\x00.upd_info\x00.sha256_sig\x00.sig_key\x00"
    data[128:128+len(names)] = names
    for i, name in enumerate([b".shstrtab", b".digest_md5", b".upd_info", b".sha256_sig", b".sig_key"], 1):
        base = 640 + 64 * i
        struct.pack_into("<I", data, base, names.index(name))
        struct.pack_into("<QQ", data, base+24, 128 if i == 1 else i * 100, len(names) if i == 1 else 16)
    data[1024:1028] = b"hsqs"
    struct.pack_into("<I", data, 1036, 131072)
    struct.pack_into("<H", data, 1044, 6)
    return data


class CompactTests(unittest.TestCase):
    def test_signed_update_other_arch_or_unknown_runtime_stays_untouched(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "test.AppImage"
            for index in [0, 8, 18, 40, 58, 62, 300, 400, 500, 1024, 1044]:
                sample = image()
                sample[index] ^= 1
                path.write_bytes(sample)
                with self.assertRaises(compact.Unsupported):
                    compact.inspect_runtime(path)
                self.assertEqual(path.read_bytes(), sample)

    def test_runtime_must_match_except_appimagetool_digest(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "test.AppImage"
            sample = image()
            path.write_bytes(sample)
            before = compact.inspect_runtime(path)
            sample[200] = 1
            path.write_bytes(sample)
            self.assertEqual(before.identity, compact.inspect_runtime(path).identity)
            sample[110] = 2
            path.write_bytes(sample)
            self.assertNotEqual(before.identity, compact.inspect_runtime(path).identity)

    def test_tree_includes_file_bytes_mode_directories_and_link_targets(self):
        with tempfile.TemporaryDirectory() as folder:
            base = Path(folder)
            first = base / "program"
            first.write_bytes(b"before")
            first.chmod(0o644)
            before = compact.inventory(base)
            first.write_bytes(b"change")
            self.assertNotEqual(before, compact.inventory(base))
            first.write_bytes(b"before")
            first.chmod(0o755)
            self.assertNotEqual(before, compact.inventory(base))
            (base / "empty").mkdir()
            (base / "link").symlink_to("program")
            linked = compact.inventory(base)
            (base / "link").unlink()
            (base / "link").symlink_to("empty")
            self.assertNotEqual(linked, compact.inventory(base))
            (base / "link").unlink()
            (base / "link").symlink_to("../outside")
            with self.assertRaises(compact.Unsupported):
                compact.inventory(base)

    def test_late_replacement_or_signature_prevents_publish(self):
        with tempfile.TemporaryDirectory() as folder:
            target = Path(folder) / "original.AppImage"
            candidate = Path(folder) / "candidate.AppImage"
            target.write_bytes(b"original")
            candidate.write_bytes(b"small")
            stamp = target.stat()
            target.with_suffix(".AppImage.sig").touch()
            with self.assertRaises(compact.Unsupported):
                compact.publish(target, candidate, stamp)
            self.assertEqual(target.read_bytes(), b"original")
            target.with_suffix(".AppImage.sig").unlink()
            target.write_bytes(b"other")
            with self.assertRaises(compact.Unsupported):
                compact.publish(target, candidate, stamp)
            self.assertEqual(target.read_bytes(), b"other")

    def test_only_a_strictly_smaller_artifact_can_replace_a_single_regular_file(self):
        with tempfile.TemporaryDirectory() as folder:
            target = Path(folder) / "original.AppImage"
            target.write_bytes(b"old")
            target.chmod(0o755)
            candidate = Path(folder) / "candidate.AppImage"
            candidate.write_bytes(b"same-or-larger")
            with self.assertRaises(compact.Unsupported):
                compact.publish(target, candidate, target.stat())
            self.assertEqual(target.read_bytes(), b"old")
            candidate.write_bytes(b"ok")
            alias = target.with_suffix(".alias")
            os.link(target, alias)
            with self.assertRaises(compact.Unsupported):
                compact.publish(target, candidate, target.stat())
            alias.unlink()
            compact.publish(target, candidate, target.stat())
            self.assertEqual(target.read_bytes(), b"ok")
            self.assertEqual(target.stat().st_mode & 0o777, 0o755)


if __name__ == "__main__":
    unittest.main()
