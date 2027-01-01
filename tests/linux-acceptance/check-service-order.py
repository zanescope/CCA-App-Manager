# SPDX-License-Identifier: AGPL-3.0-only
"""Isolated Secret Service ordering checks. Run with python3-dbus and python3-gi."""
import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import tempfile

SERVICE = "org.freedesktop.Secret.Service"
NAME = "org.freedesktop.secrets"
OBJECT = "/org/freedesktop/secrets"


def serve(mode, exe, test):
    import dbus.service
    from dbus.mainloop.glib import DBusGMainLoop
    from gi.repository import GLib

    root = Path(os.environ["CCA_TEST_VAULT_PRIVATE_ROOT"])
    if not (root / "test-owner").is_file() or not os.environ["DBUS_SESSION_BUS_ADDRESS"].startswith(
        f"unix:path={root}/bus,"
    ):
        raise RuntimeError("A private fixture bus is required")
    DBusGMainLoop(set_as_default=True)
    bus = dbus.SessionBus(private=True)
    calls = []

    class Fixture(dbus.service.Object):
        @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="ss",
                             out_signature="v", sender_keyword="peer")
        def Get(self, interface, key, peer=None):
            calls.append((str(interface), str(key), peer))
            if mode == "replace":
                bus.release_name(NAME)
                replacement.request_name(NAME)
            if mode == "unsupported":
                raise dbus.exceptions.DBusException("Absent", name="org.freedesktop.DBus.Error.UnknownProperty")
            if mode == "denied":
                raise dbus.exceptions.DBusException("Denied", name="org.freedesktop.DBus.Error.AccessDenied")
            return dbus.Array([], signature="o")

        @dbus.service.method(SERVICE, in_signature="sv", out_signature="vo", sender_keyword="peer")
        def OpenSession(self, algorithm, value, peer=None):
            calls.append(("session", str(algorithm), peer))
            raise dbus.exceptions.DBusException("End of fixture", name="org.freedesktop.DBus.Error.Failed")

    replacement = dbus.SessionBus(private=True)
    objects = [Fixture(conn, OBJECT) for conn in (bus, replacement)]
    bus.request_name(NAME)
    with subprocess.Popen([exe, "--exact", test], stdout=subprocess.PIPE, text=True) as child:
        context = GLib.MainContext.default()
        while child.poll() is None:
            if not context.iteration(False):
                GLib.usleep(1000)
        output = child.communicate()[0]
        if child.returncode or "1 passed; 0 failed; 0 ignored" not in output:
            raise RuntimeError("The private bus client failed")
    assert len(objects) == 2 and not (root / "CCA-Shared-State/linux-vault").exists()
    assert calls and calls[0][:2] == (SERVICE, "Collections"), calls
    if mode in ("denied", "replace"):
        assert len(calls) == 1, calls
    else:
        assert len(calls) == 2 and calls[1][0] == "session", calls
        assert calls[1][1].startswith("dh-") and calls[1][2] == calls[0][2], calls


def main():
    helper = Path(__file__).with_name("check-bus-fallback.py")
    spec = importlib.util.spec_from_file_location("fallback", helper)
    fallback = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(fallback)
    exe = fallback.binary()
    for mode in ("ready", "unsupported", "denied", "replace"):
        with tempfile.TemporaryDirectory(prefix="cca-order-", dir="/tmp") as directory:
            root = Path(directory)
            (root / "test-owner").touch(mode=0o600)
            config = root / "session.conf"
            config.write_text(f"""<busconfig>
              <type>session</type><listen>unix:path={root}/bus</listen>
              <policy context="default">
                <allow send_destination="*"/><allow own="*"/><allow receive_sender="*"/>
              </policy>
            </busconfig>""")
            subprocess.run(
                ["dbus-run-session", "--config-file=" + str(config), "--",
                 sys.executable, str(Path(__file__).resolve()), mode, exe, fallback.TEST],
                check=True, timeout=30,
                env=dict(HOME=directory, XDG_RUNTIME_DIR=directory, XDG_DATA_HOME=directory,
                         CCA_TEST_VAULT_PRIVATE_ROOT=directory, PATH=os.defpath),
            )
            print("Passed", mode)


if __name__ == "__main__":
    if len(sys.argv) == 1:
        main()
    else:
        serve(*sys.argv[1:])
