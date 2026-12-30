#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Rebuild a fresh, unsigned Tauri AppImage using the same runtime and appimagetool."""
import hashlib
import os
from pathlib import Path
import shutil
import stat
import struct
import subprocess
import sys
import tempfile
from typing import NamedTuple

# Tauri's cached x86_64 linuxdeploy plugin, including appimagetool 11d54c9.
# Never execute a different unpacked tool just because it has the same name.
PLUGIN_SHA256 = "31e9f25d8f6169cd27cf443facf36232f95a47dd890b007adcda375cacc1b098"
BLOCK = 512 * 1024
LEVEL = 19


class Unsupported(Exception):
    """Leave builds outside the tested layout intact."""


class Runtime(NamedTuple):
    raw: bytes
    identity: bytes
    block: int


def read_runtime(path):
    with path.open("rb") as f:
        header = f.read(64)
        if (len(header) != 64 or header[:11] != b"\x7fELF\x02\x01\x01\x00AI\x02"
                or struct.unpack_from("<H", header, 18)[0] != 62):
            raise Unsupported("expected a type 2 x86_64 AppImage")
        start = struct.unpack_from("<Q", header, 40)[0]
        width, count, names = struct.unpack_from("<HHH", header, 58)
        offset = start + count * width
        if start < 64 or width != 64 or not 0 < names < count or offset > 4 * 1024 * 1024:
            raise Unsupported("unrecognized ELF layout")
        raw = header + f.read(offset - 64)
        sb = f.read(24)
        if len(sb) != 24 or sb[:4] != b"hsqs" or sb[20:22] != b"\x06\x00":
            raise Unsupported("expected a Zstd SquashFS")
    return raw, struct.unpack_from("<I", sb, 12)[0]


def inspect_runtime(path):
    raw, block = read_runtime(path)
    table = struct.unpack_from("<Q", raw, 40)[0]
    count, names = struct.unpack_from("<HH", raw, 60)

    def section(index):
        p = table + index * 64
        pos, size = struct.unpack_from("<QQ", raw, p + 24)
        if not size or pos < 64 or pos + size > table:
            raise Unsupported("invalid runtime section")
        return pos, raw[pos:pos + size]

    strings = section(names)[1]
    needed = {b".digest_md5", b".sig_key", b".sha256_sig", b".upd_info"}
    digest_offset = None
    for index in range(count):
        name = struct.unpack_from("<I", raw, table + index * 64)[0]
        label = strings[name:].partition(b"\0")[0]
        if label not in needed:
            continue
        needed.remove(label)
        pos, data = section(index)
        if label == b".digest_md5" and len(data) == 16:
            digest_offset = pos
        elif any(data):
            raise Unsupported("signed or update-enabled image")
    if needed or digest_offset is None:
        raise Unsupported("unknown AppImage metadata")
    # Only appimagetool's payload-dependent digest may change.
    identity = raw[:digest_offset] + bytes(16) + raw[digest_offset + 16:]
    return Runtime(raw, identity, block)


def sha(path):
    digest = hashlib.sha256()
    with path.open("rb") as f:
        for buf in iter(lambda: f.read(1024 * 1024), b""):
            digest.update(buf)
    return digest.digest()


def inventory(root):
    result = {}
    links = {}
    for p in [root, *root.rglob("*")]:
        st = p.lstat()
        mode = st.st_mode
        name = p.relative_to(root).as_posix()
        attrs = {key: os.getxattr(p, key, follow_symlinks=False)
                 for key in os.listxattr(p, follow_symlinks=False)}
        if stat.S_ISLNK(mode):
            target = os.readlink(p)
            if os.path.isabs(target) or not p.resolve().is_relative_to(root):
                raise Unsupported("external symbolic link")
            value = target
        elif stat.S_ISREG(mode):
            if st.st_nlink > 1:
                links.setdefault((st.st_dev, st.st_ino), set()).add(name)
            value = (st.st_size, sha(p))
        elif stat.S_ISDIR(mode):
            value = None
        else:
            raise Unsupported("special file in AppDir")
        result[name] = (mode, attrs, value)
    return result, {frozenset(group) for group in links.values()}


def unpack(path, offset, dest, *, package=True):
    cmd = ["unsquashfs", "-processors", "2", "-offset", str(offset)]
    if package:
        listing = subprocess.check_output([*cmd, "-lln", path])
        if not listing or any(line.split(maxsplit=2)[1] != b"0/0" for line in listing.splitlines()):
            raise Unsupported("non-root package ownership")
    subprocess.run([*cmd, "-no-progress", "-d", dest, path], check=True, stdout=subprocess.DEVNULL)


def check_source(path, initial):
    current = path.lstat()
    if (not stat.S_ISREG(current.st_mode) or current.st_nlink != 1 or
            (current.st_dev, current.st_ino, current.st_size, current.st_mtime_ns, current.st_ctime_ns) !=
            (initial.st_dev, initial.st_ino, initial.st_size, initial.st_mtime_ns, initial.st_ctime_ns)):
        raise Unsupported("image changed during packaging")
    if any(os.path.lexists(str(path) + suffix) for suffix in (".sig", ".asc", ".zsync", ".tar.gz", ".tar.gz.sig")):
        raise Unsupported("associated signature or update file present")


def publish(path, candidate, initial):
    candidate.chmod(stat.S_IMODE(initial.st_mode))
    check_source(path, initial)
    if candidate.stat().st_size >= initial.st_size:
        raise Unsupported("no size benefit")
    os.replace(candidate, path)


def compact(path):
    initial = path.lstat()
    check_source(path, initial)
    if os.listxattr(path) or initial.st_uid != os.geteuid() or initial.st_mode & 0o7000:
        raise Unsupported("nonstandard image metadata")
    original = inspect_runtime(path)
    if original.block >= BLOCK:
        raise Unsupported("already compact")
    cache = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache")
    plugin = cache / "tauri/linuxdeploy-plugin-appimage.AppImage"
    if not plugin.is_file() or not shutil.which("unsquashfs"):
        raise Unsupported("missing cached plugin or unsquashfs")
    with tempfile.TemporaryDirectory(dir=path.parent, prefix=".cca-image-") as directory:
        temp = Path(directory)
        if shutil.disk_usage(temp).free < initial.st_size * 10:
            raise Unsupported("insufficient space for isolated verification")
        tool = temp / "plugin"
        shutil.copyfile(plugin, tool)
        if sha(tool).hex() != PLUGIN_SHA256:
            raise Unsupported("unreviewed linuxdeploy plugin")
        unpack(tool, len(read_runtime(tool)[0]), temp / "tools", package=False)
        app = temp / "app"
        unpack(path, len(original.raw), app)
        before = inventory(app)
        if not (app / "usr/bin/cca-app-manager").is_file() or not (app / "AppRun").is_file():
            raise Unsupported("unexpected application layout")
        runtime = temp / "runtime"
        runtime.write_bytes(original.raw)
        candidate = temp / "candidate.AppImage"
        args = [temp / "tools/appimagetool-prefix/AppRun", "--runtime-file", runtime, "--comp", "zstd"]
        for arg in ("-b", str(BLOCK), "-Xcompression-level", str(LEVEL), "-processors", "2"):
            args.append("--mksquashfs-opt=" + arg)
        subprocess.run([*args, app, candidate], cwd=temp, env=dict(os.environ, ARCH="x86_64"),
                       check=True, stdout=subprocess.DEVNULL)
        after = inspect_runtime(candidate)
        if after.identity != original.identity or after.block != BLOCK:
            raise RuntimeError("AppImage runtime or compression mismatch")
        unpack(candidate, len(after.raw), temp / "check")
        if before != inventory(temp / "check"):
            raise RuntimeError("AppImage member bytes, metadata or links changed")
        publish(path, candidate, initial)
    print(f"AppImage verified: {initial.st_size} -> {path.stat().st_size} bytes")


if __name__ == "__main__":
    try:
        compact(Path(sys.argv[1]).absolute())
    except Unsupported as error:
        print(f"Original AppImage retained ({error})", file=sys.stderr)
