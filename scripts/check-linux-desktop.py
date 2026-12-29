"""Check a locally built AppImage, a fresh keyring, and protocol forwarding on Linux."""
import argparse
import json
import os
from pathlib import Path
import selectors
import subprocess
import sys
import tempfile
import time


def check(image, binary):
    # Never share the caller's session bus, account data or display with this fixture.
    with tempfile.TemporaryDirectory(prefix="cca-desktop-") as folder:
        root = Path(folder)
        for part in ["run", "share", "config", "cache"]:
            (root / part).mkdir(mode=0o700)
        data = root / "share"
        (data / "fixture-owner").touch(mode=0o600)
        env = dict(os.environ, HOME=folder, XDG_RUNTIME_DIR=str(root / "run"),
                   XDG_DATA_HOME=str(data), XDG_CONFIG_HOME=str(root / "config"),
                   XDG_CACHE_HOME=str(root / "cache"))
        for name in ["DISPLAY", "WAYLAND_DISPLAY", "GNOME_KEYRING_CONTROL",
                     "DBUS_SESSION_BUS_ADDRESS", "SSH_AUTH_SOCK", "APPIMAGE_EXTRACT_AND_RUN"]:
            env.pop(name, None)
        process = subprocess.Popen([image, "--appimage-mount"], stdin=subprocess.PIPE,
                                   stdout=subprocess.PIPE, env=env)
        mount = None
        try:
            with selectors.DefaultSelector() as watcher:
                watcher.register(process.stdout, selectors.EVENT_READ)
                if not watcher.select(20):
                    raise RuntimeError("AppImage did not mount")
                path = Path(os.fsdecode(process.stdout.readline()).strip())
            if not path.is_absolute() or not path.is_mount() or not os.statvfs(path).f_flag & os.ST_RDONLY:
                raise RuntimeError("Expected a read-only AppImage mount")
            mount = path
            script = """
set -eu
printf 'isolated-fixture' | gnome-keyring-daemon --unlock --components=secrets --control-directory="$XDG_RUNTIME_DIR/fixture" >/dev/null
gdbus wait --session --timeout 8 org.freedesktop.secrets
"$1" "$2" "$3"
"""
            subprocess.run(["dbus-run-session", "--", "sh", "-ec", script, "fixture",
                            binary, data, mount], env=env, check=True, timeout=45)
        finally:
            if process.poll() is None:
                process.terminate()
            process.wait(timeout=15)
            if mount is not None:
                for _ in range(60):
                    if not mount.is_mount():
                        break
                    time.sleep(0.1)
                if mount.is_mount():
                    raise RuntimeError("AppImage did not detach")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("appimage", type=Path, help="trusted locally compiled CCA-App-Manager AppImage")
    args = parser.parse_args()
    if sys.platform != "linux":
        parser.error("requires Linux")
    cargo = subprocess.run(["cargo", "metadata", "--format-version", "1", "--no-deps",
                            "--locked"], capture_output=True, check=True)
    target = Path(json.loads(cargo.stdout)["target_directory"])
    subprocess.run(["cargo", "build", "--locked", "-p", "workbench", "--example",
                    "linux_desktop_check"], check=True)
    check(args.appimage.resolve(strict=True), target / "debug/examples/linux_desktop_check")
    subprocess.run(["dbus-run-session", "--", "cargo", "test", "--locked", "-p",
                    "cca-app-manager", "--test", "desktop_protocol_delivery", "--",
                    "--check-linux-activation"], check=True)
