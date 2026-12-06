"""Verify permissions and desktop activation in packaged Linux releases."""

import argparse
from configparser import ConfigParser
from pathlib import Path
import stat
import subprocess
import tarfile


def deb_modes(package, archive):
    with subprocess.Popen(
        ["dpkg-deb", archive, str(package)], stdout=subprocess.PIPE
    ) as process:
        with tarfile.open(fileobj=process.stdout, mode="r|*") as stream:
            modes = {
                entry.name.removeprefix("./").rstrip("/"): (entry.isdir(), entry.mode)
                for entry in stream
                if entry.isfile() or entry.isdir()
            }
        if process.wait():
            raise subprocess.CalledProcessError(process.returncode, process.args)
    return modes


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

    desktop = ConfigParser(interpolation=None)
    desktop_contents = subprocess.check_output(
        [*squashfs, "-cat", str(package), desktops[0]], text=True
    )
    desktop.read_string(desktop_contents)
    entry = desktop["Desktop Entry"]
    schemes = ["x-scheme-handler/cca"]
    if with_portal:
        schemes.append("x-scheme-handler/cca-portal")
    actual = sorted(filter(None, entry.get("MimeType", "").split(";")))
    if entry.get("Exec") != "cca-app-manager %u" or actual != schemes:
        raise SystemExit(f"{package}: expected a single URL argument and schemes {schemes}")
    print(f"{package}: executable, desktop entry, icons, directory modes and protocol schemes verified")


def verify(package, with_portal=False):
    if package.suffix == ".AppImage":
        verify_appimage(package, with_portal)
        return
    if package.suffix == ".deb":
        modes = deb_modes(package, "--fsys-tarfile")
        controls = deb_modes(package, "--ctrl-tarfile")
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
    print(f"{package}: executable, desktop entry, icons and directory modes verified")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("packages", type=Path, nargs="+")
    parser.add_argument("--with-portal", action="store_true", help="expect cca-portal in AppImage metadata")
    args = parser.parse_args()
    for bundle in args.packages:
        verify(bundle, args.with_portal)
