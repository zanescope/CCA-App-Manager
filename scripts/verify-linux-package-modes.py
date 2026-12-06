"""Verify permissions and desktop activation in packaged Linux releases."""

import argparse
from configparser import ConfigParser
import gzip
import lzma
from pathlib import Path
import stat
import struct
import subprocess
import tarfile


def deb_modes(package, archive):
    modes = {}
    desktop_contents = {}
    with subprocess.Popen(
        ["dpkg-deb", archive, str(package)], stdout=subprocess.PIPE
    ) as process:
        with tarfile.open(fileobj=process.stdout, mode="r|*") as stream:
            for entry in stream:
                if not (entry.isfile() or entry.isdir()):
                    continue
                rel = entry.name.removeprefix("./").rstrip("/")
                modes[rel] = (entry.isdir(), entry.mode)
                if (
                    archive == "--fsys-tarfile"
                    and entry.isfile()
                    and rel.startswith("usr/share/applications/")
                    and rel.endswith(".desktop")
                ):
                    extracted = stream.extractfile(entry)
                    if extracted is not None:
                        desktop_contents[rel] = extracted.read().decode("utf-8")
        if process.wait():
            raise subprocess.CalledProcessError(process.returncode, process.args)
    return modes, desktop_contents


def rpm_cpio_payload(package):
    blob = package.read_bytes()
    if len(blob) < 96 + 16 or blob[:4] != b"\xed\xab\xee\xdb":
        raise SystemExit(f"{package}: invalid RPM lead magic")
    sig_off = 96
    if blob[sig_off : sig_off + 4] != b"\x8e\xad\xe8\x01":
        raise SystemExit(f"{package}: invalid RPM signature header magic")
    sig_nindex, sig_hsize = struct.unpack(">II", blob[sig_off + 8 : sig_off + 16])
    sig_end = sig_off + 16 + sig_nindex * 16 + sig_hsize
    main_off = (sig_end + 7) & ~7
    if main_off + 16 > len(blob) or blob[main_off : main_off + 4] != b"\x8e\xad\xe8\x01":
        raise SystemExit(f"{package}: invalid RPM main header magic")
    main_nindex, main_hsize = struct.unpack(">II", blob[main_off + 8 : main_off + 16])
    payload_off = main_off + 16 + main_nindex * 16 + main_hsize
    payload = blob[payload_off:]
    if payload.startswith(b"\x1f\x8b"):
        return gzip.decompress(payload)
    if payload.startswith(b"\xfd7zXZ\x00"):
        return lzma.decompress(payload)
    if payload.startswith(b"\x28\xb5\x2f\xfd"):
        return subprocess.check_output(["zstd", "-dc"], input=payload)
    if payload.startswith((b"070701", b"070702")):
        return payload
    raise SystemExit(f"{package}: unsupported RPM payload compression magic {payload[:8].hex()}")


def rpm_desktop_contents(package, desktop_path):
    raw = rpm_cpio_payload(package)
    offset = 0
    target = desktop_path.lstrip("/")
    while offset + 110 <= len(raw):
        magic = raw[offset : offset + 6]
        if magic not in (b"070701", b"070702"):
            break
        namesize = int(raw[offset + 94 : offset + 102], 16)
        filesize = int(raw[offset + 54 : offset + 62], 16)
        name_start = offset + 110
        name_end = name_start + namesize
        name = raw[name_start:name_end].rstrip(b"\x00").decode("utf-8", errors="replace")
        if name == "TRAILER!!!":
            break
        data_start = (name_end + 3) & ~3
        data_end = data_start + filesize
        normalized = name.removeprefix("./").lstrip("/")
        if normalized == target:
            return raw[data_start:data_end].decode("utf-8")
        offset = (data_end + 3) & ~3
    raise SystemExit(f"{package}: unable to extract desktop entry {desktop_path} from RPM payload")


def verify_desktop_entry(package, desktop_contents, with_portal):
    desktop = ConfigParser(interpolation=None)
    desktop.read_string(desktop_contents)
    entry = desktop["Desktop Entry"]
    schemes = ["x-scheme-handler/cca"]
    if with_portal:
        schemes.append("x-scheme-handler/cca-portal")
    actual = sorted(filter(None, entry.get("MimeType", "").split(";")))
    if entry.get("Exec") != "cca-app-manager %u" or actual != schemes:
        raise SystemExit(f"{package}: expected Exec='cca-app-manager %u' and schemes {schemes}, got Exec={entry.get('Exec')!r}, MimeType={actual!r}")


def rpm_modes(package):
    listing = subprocess.check_output(
        ["rpm", "-qp", "--queryformat", r"[%{FILEMODES:octal}\t%{FILENAMES}\n]", str(package)],
        text=True,
    )
    modes = {}
    for line in listing.splitlines():
        octal, filename = line.split("\t", 1)
        mode = int(octal, 8)
        if stat.S_ISREG(mode) or stat.S_ISDIR(mode):
            modes[filename.lstrip("/")] = (stat.S_ISDIR(mode), stat.S_IMODE(mode))
    return modes


def check_mode(package, path, actual, expected):
    if actual != expected:
        formatted = f"{actual:04o}" if actual is not None else "missing"
        raise SystemExit(f"{package}: {path or '.'} has mode {formatted}, expected {expected:04o}")


def file_mode(modes, path):
    directory, mode = modes.get(path, (True, None))
    return None if directory else mode


def verify_appimage(package, with_portal):
    offset = subprocess.check_output(
        [str(package.resolve()), "--appimage-offset"], text=True
    ).strip()
    if not offset.isdecimal() or not 0 < int(offset) < package.stat().st_size:
        raise SystemExit(f"{package}: invalid SquashFS offset")
    squashfs = ["unsquashfs", "-offset", offset]
    listing = subprocess.check_output([*squashfs, "-lln", str(package)], text=True)
    modes = {}
    for line in listing.splitlines():
        fields = line.split(maxsplit=5)
        if len(fields) == 6 and fields[0].startswith(("-", "d")):
            modes[fields[5].removeprefix("squashfs-root/")] = fields[0]

    desktops = [
        path for path in modes
        if path.startswith("usr/share/applications/") and path.endswith(".desktop")
    ]
    icons = [
        path for path in modes
        if path.startswith("usr/share/icons/") and path.endswith("/cca-app-manager.png")
    ]
    if len(desktops) != 1 or not icons:
        raise SystemExit(f"{package}: expected one desktop entry and application icons")
    expected_modes = {"AppRun": "-rwxr-xr-x", "usr/bin/cca-app-manager": "-rwxr-xr-x"}
    expected_modes.update(dict.fromkeys([*desktops, *icons], "-rw-r--r--"))
    parents = {parent.as_posix() for path in expected_modes for parent in Path(path).parents}
    for parent in parents:
        expected_modes["squashfs-root" if parent == "." else parent] = "drwxr-xr-x"
    for path, expected in expected_modes.items():
        mode = modes.get(path, "missing")
        if mode != expected:
            raise SystemExit(f"{package}: {path} has mode {mode}, expected {expected}")

    desktop_contents = subprocess.check_output(
        [*squashfs, "-cat", str(package), desktops[0]], text=True
    )
    verify_desktop_entry(package, desktop_contents, with_portal)
    print(f"{package}: executable, desktop entry, icons, directory modes and protocol schemes verified")


def verify(package, with_portal=False):
    if package.suffix == ".AppImage":
        verify_appimage(package, with_portal)
        return
    desktop_contents_map = {}
    if package.suffix == ".deb":
        modes, desktop_contents_map = deb_modes(package, "--fsys-tarfile")
        controls, _ = deb_modes(package, "--ctrl-tarfile")
        for path in ("control", "md5sums"):
            check_mode(package, path, file_mode(controls, path), 0o644)
    elif package.suffix == ".rpm":
        modes = rpm_modes(package)
    else:
        raise SystemExit(f"Unsupported package: {package}")

    binary = "usr/bin/cca-app-manager"
    check_mode(package, binary, file_mode(modes, binary), 0o755)
    desktop_entries = [
        path
        for path, (directory, _) in modes.items()
        if not directory and path.startswith("usr/share/applications/") and path.endswith(".desktop")
    ]
    if len(desktop_entries) != 1:
        raise SystemExit(f"{package}: expected one installed desktop entry")
    for path, (directory, mode) in modes.items():
        if directory:
            check_mode(package, path, mode, 0o755)
        elif path in desktop_entries or path.startswith("usr/share/icons/"):
            check_mode(package, path, mode, 0o644)
    desktop_path = desktop_entries[0]
    desktop_contents = (
        desktop_contents_map[desktop_path]
        if package.suffix == ".deb"
        else rpm_desktop_contents(package, desktop_path)
    )
    verify_desktop_entry(package, desktop_contents, with_portal)
    print(f"{package}: executable, desktop entry, icons, directory modes and protocol schemes verified")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("packages", type=Path, nargs="+")
    parser.add_argument("--with-portal", action="store_true", help="expect cca-portal in AppImage metadata")
    args = parser.parse_args()
    for bundle in args.packages:
        verify(bundle, args.with_portal)
