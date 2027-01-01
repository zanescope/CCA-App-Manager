# SPDX-License-Identifier: AGPL-3.0-only
"""Exercise the RPM's consent UI using only a disposable test keyring and HOME."""
import os
from pathlib import Path
import secrets
import stat
import subprocess
import time

import dbus
import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi

ENABLE = "启用本机加密凭据库"
CONSENT = "我确认在本机启用加密凭据库"
UNLOCK = "解锁系统钥匙串"
SECRET_BUS = "org.freedesktop.secrets"
SERVICE = "org.freedesktop.Secret.Service"


def wait(condition, message):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        if result := condition():
            return result
        time.sleep(0.3)
    raise RuntimeError(message)


def run(control, locked_fixture, *, in_place):
    root = Path(os.environ["XDG_DATA_HOME"]) / "CCA-Shared-State"
    vault = root / "linux-vault"
    if vault.exists() or root.is_symlink() or root.resolve() != root:
        raise RuntimeError("Expected fresh test data")

    def enabled(label):
        obj = control(label)
        if obj:
            states = obj.GetState(dbus_interface="org.a11y.atspi.Accessible", timeout=3)
            return bool(states[0] & (1 << int(Atspi.StateType.ENABLED)))
        return None

    def click(label):
        wait(lambda: enabled(label), f"Missing enabled control: {label}")
        if label in ("Cancel", "Unlock") and not locked_fixture.session.name_has_owner(
                "org.gnome.keyring.SystemPrompter"):
            raise RuntimeError("Expected the private GNOME prompt")
        if not control(label).DoAction(0, dbus_interface="org.a11y.atspi.Action", timeout=3):
            raise RuntimeError(f"Could not activate {label}")

        if label in ("Cancel", "Unlock"):
            # GCR tears down its GTK tree asynchronously. Wait for the
            # private prompt service to release its name before scanning
            # accessibility nodes again. The keyring itself stays alive.
            wait(lambda: not locked_fixture.session.name_has_owner(
                "org.gnome.keyring.SystemPrompter"), "Test prompt did not exit")

    click("高级工具")
    click("日志与隐私")
    wait(lambda: enabled(ENABLE) is False, "Local storage must require consent")
    if locked_fixture:
        click(UNLOCK)
        click("Cancel")
        wait(lambda: enabled(UNLOCK), "Unlock did not finish after cancellation")
        if not locked_fixture.locked():
            raise RuntimeError("Cancellation did not preserve the lock")

    click(CONSENT)
    wait(lambda: enabled(ENABLE), "Consent did not enable the action")
    if vault.exists():
        raise RuntimeError("Consent checkbox wrote to disk")

    if locked_fixture:
        click(ENABLE)
        time.sleep(1)
        wait(lambda: enabled(ENABLE), "Local action did not finish")
        if vault.exists() or not locked_fixture.locked():
            raise RuntimeError("Locked system store silently changed")
        if in_place:
            # Only this test's disposable collection and its synthetic value.
            # Do not log field contents or use the host keyboard or clipboard.
            click(UNLOCK)
            entry = wait(lambda: control("fixture-login-field"), "No visible GCR entry")
            if not locked_fixture.locked():
                raise RuntimeError("Collection changed before dialog submission")
            text = locked_fixture.value.decode("ascii")
            if not entry.InsertText(0, text, len(text),
                                    dbus_interface="org.a11y.atspi.EditableText", timeout=3):
                raise RuntimeError("Could not enter the private fixture")
            click("Unlock")
            wait(lambda: not locked_fixture.locked(), "Collection stayed locked")
            wait(lambda: enabled(UNLOCK) and not control("Cancel"), "Dialog did not finish")
            if locked_fixture.child.poll() is not None or vault.exists() or locked_fixture.locked():
                raise RuntimeError("In-place unlock changed provider or storage")
            return
        locked_fixture.restart()
        click(UNLOCK)
        time.sleep(1)
        wait(lambda: enabled(UNLOCK), "The manager did not recover after unlock")
        if locked_fixture.locked() or vault.exists() or control("Cancel"):
            raise RuntimeError("Unexpected prompt or local fallback after restart")
        return

    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    root.chmod(0o500)
    try:
        click(ENABLE)
        time.sleep(1)
        wait(lambda: enabled(ENABLE), "Permission failure did not allow retry")
        if vault.exists():
            raise RuntimeError("Wrote to the inaccessible test directory")
    finally:
        root.chmod(0o700)
    click(ENABLE)
    wait(lambda: (vault / "enabled").is_file() and control(ENABLE) is None,
         "Local vault did not activate after retry")
    for path in (vault / "key", vault / "enabled"):
        info = path.lstat()
        if (not stat.S_ISREG(info.st_mode) or stat.S_IMODE(info.st_mode) != 0o600
                or info.st_uid != os.geteuid() or not info.st_size):
            raise RuntimeError("Invalid private file type, ownership, size or permissions")


class Keyring:
    """A persistent collection in this test's tmpfs, never the logged-in desktop."""
    def __init__(self):
        self.value = secrets.token_hex(24).encode()
        self.session = dbus.SessionBus()
        self.child = None
        self.owner = None
        service = self.restart()
        path = service.ReadAlias("default", dbus_interface=SERVICE)
        if path == "/" or path == service.ReadAlias("session", dbus_interface=SERVICE):
            raise RuntimeError("No persistent collection")
        self.path = path
        if self.locked():
            raise RuntimeError("New keyring is already locked")
        service.Lock(dbus.Array([dbus.ObjectPath(path)], signature="o"), dbus_interface=SERVICE)
        wait(self.locked, "Could not lock the fixture")

    def service_owner(self):
        if not self.session.name_has_owner(SECRET_BUS):
            return None
        bus = self.session.get_object("org.freedesktop.DBus", "/org/freedesktop/DBus",
                                      introspect=False)
        return int(bus.GetConnectionUnixProcessID(SECRET_BUS, dbus_interface="org.freedesktop.DBus"))

    def stop_child(self):
        if self.child.poll() is not None or self.service_owner() != self.child.pid:
            raise RuntimeError("The test keyring lost ownership before the requested stop")
        self.child.terminate()
        self.child.wait(timeout=10)

    def simulate_restart(self):
        # Reproduce the private bus activating a new, locked service after loss.
        self.stop_child()
        self.session.start_service_by_name(SECRET_BUS)
        self.owner = wait(self.service_owner, "D-Bus did not activate a replacement")
        if self.owner == self.child.pid or not self.locked():
            raise RuntimeError("Expected a different, locked system service")

    def restart(self):
        replace = []
        if self.child:
            if self.owner == self.child.pid:
                self.stop_child()
            else:
                # Only the isolated GNOME service just started by this fixture.
                if (self.service_owner() != self.owner or
                        Path(f"/proc/{self.owner}/exe").readlink() != Path("/usr/bin/gnome-keyring-daemon")):
                    raise RuntimeError("Unexpected test service owner")
                replace = ["--replace"]
        elif self.service_owner() is not None:
            raise RuntimeError("Expected a new, empty test session")
        directory = os.environ["XDG_RUNTIME_DIR"] + "/keyring"
        self.child = subprocess.Popen(
            ["gnome-keyring-daemon", *replace, "--foreground", "--unlock", "--components=secrets",
             "--control-directory=" + directory],
            stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
        )
        self.child.stdin.write(self.value)
        self.child.stdin.close()
        self.owner = self.child.pid
        wait(lambda: self.service_owner() == self.owner, "New keyring did not own the private bus")
        service = self.session.get_object(SECRET_BUS, "/org/freedesktop/secrets", introspect=False)
        wait(lambda: service.ReadAlias("default", dbus_interface=SERVICE) != "/",
             "Keyring not loaded")
        if hasattr(self, "path"):
            wait(lambda: not self.locked(), "Previous test collection did not reopen")
        return service

    def locked(self):
        if self.service_owner() != self.owner:
            raise RuntimeError("Test service owner changed unexpectedly")
        collection = self.session.get_object(SECRET_BUS, self.path, introspect=False)
        return bool(collection.Get("org.freedesktop.Secret.Collection", "Locked",
                                   dbus_interface="org.freedesktop.DBus.Properties"))
