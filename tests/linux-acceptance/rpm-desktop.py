# SPDX-License-Identifier: AGPL-3.0-only
"""Inspect an installed RPM in the private session created by check-fedora-rpm.sh."""
from collections import deque
import importlib.util
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import time

import dbus
from gi.repository import Gio

DESKTOP = Path("/usr/share/applications/CCA-App-Manager.desktop")
PROGRAM = Path("/usr/bin/cca-app-manager")
LINK = "cca://switch-mode?app=codex&mode=official"
ACCESSIBLE = "org.a11y.atspi.Accessible"
CLIENTS = ("Codex", "Claude", "Antigravity")


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def check_session(backend):
    require(os.geteuid() != 0 and os.environ["HOME"] == "/home/ccaqa", "Expected test user")
    require({name for _, name in socket.if_nameindex()} == {"lo"}, "Expected offline namespace")
    mounts = [line.split() for line in Path("/proc/self/mounts").read_text().splitlines()]
    for directory in ("/home", "/tmp", "/run", "/mnt"):
        require(any(row[1] == directory and row[2] == "tmpfs" for row in mounts),
                "Private mount missing")
    require(any(row[1] == "/proc" and {"hidepid=2", "hidepid=invisible"}.intersection(row[3].split(","))
                for row in mounts), "Expected restricted procfs")
    require(os.environ["XDG_DATA_HOME"] == "/home/ccaqa/share", "Wrong test data path")
    require(os.environ["GDK_BACKEND"] == backend, "Wrong GDK backend")
    if backend == "wayland":
        require("DISPLAY" not in os.environ and os.environ["WAYLAND_DISPLAY"] == "wayland-qa",
                "Wayland must not fall back to X11")
    else:
        require(backend == "x11" and os.environ["DISPLAY"] == ":89", "Expected private X11")


def handler(scheme):
    app = Gio.AppInfo.get_default_for_uri_scheme(scheme)
    return app.get_id() if app else None


def manager_pids():
    pids = set()
    for exe in Path("/proc").glob("[0-9]*/exe"):
        try:
            if exe.readlink() == PROGRAM:
                pids.add(int(exe.parent.name))
        except (FileNotFoundError, PermissionError):
            continue
    return pids


def surface(bus, label=None, match_text=False):
    pending = deque([("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root")])
    seen, frames, names = set(), set(), set()
    fields = []
    while pending and len(seen) < 512:
        name, path = pending.popleft()
        if not name or (name, path) in seen:
            continue
        seen.add((name, path))
        obj = bus.get_object(name, path, introspect=False)
        try:
            if obj.GetRoleName(dbus_interface=ACCESSIBLE, timeout=2) == "frame":
                frames.add((name, path))
            title = obj.Get(ACCESSIBLE, "Name", dbus_interface="org.freedesktop.DBus.Properties",
                            timeout=2)
            if title:
                names.add(str(title))
            elif match_text:
                interfaces = obj.GetInterfaces(dbus_interface=ACCESSIBLE, timeout=2)
                if ("org.a11y.atspi.Text" in interfaces and
                        "org.a11y.atspi.EditableText" not in interfaces):
                    text = obj.GetText(0, 256, dbus_interface="org.a11y.atspi.Text", timeout=2)
                    for expected in ("Codex Desktop", "Claude Desktop", "官方订阅"):
                        if expected in text:
                            names.add(expected)
            if label == "fixture-login-field":
                if visible_fixture_entry(bus, obj, name):
                    fields.append(obj)
            elif title == label:
                return obj
            pending.extend(obj.GetChildren(dbus_interface=ACCESSIBLE, timeout=2))
        except dbus.DBusException:
            # A disappearing node is inconclusive. Require another complete sample.
            return None if label else (set(), set())
    require(not pending, "Accessibility traversal exceeded the expected tree size")
    if label == "fixture-login-field":
        require(len(fields) <= 1, "Ambiguous test prompt")
        return fields[0] if fields else None
    return None if label else (frames, names)


def visible_fixture_entry(bus, obj, name):
    # GCR also exposes a hidden confirmation field. Its text length can
    # change even though it is not the field used by the unlock prompt.
    if obj.GetRoleName(dbus_interface=ACCESSIBLE, timeout=2) != "password text":
        return False
    from gi.repository import Atspi
    states = obj.GetState(dbus_interface=ACCESSIBLE, timeout=2)
    for state in (Atspi.StateType.SHOWING, Atspi.StateType.VISIBLE, Atspi.StateType.ENABLED):
        if not states[int(state) // 32] & (1 << (int(state) % 32)):
            return False
    daemon = bus.get_object("org.freedesktop.DBus", "/org/freedesktop/DBus", introspect=False)
    pid = daemon.GetConnectionUnixProcessID(name, dbus_interface="org.freedesktop.DBus", timeout=2)
    require(Path(f"/proc/{pid}/exe").readlink() == Path("/usr/libexec/gcr-prompter"),
            "Unexpected dialog owner in private test session")
    return True


def wait_window(bus, stage, original=None):
    deadline = time.monotonic() + 90
    previous = None
    while time.monotonic() < deadline:
        time.sleep(0.35)
        pids = manager_pids()
        frames, names = surface(bus, match_text=stage != "main")
        if len(pids) != 1 or len(frames) != 1:
            previous = None
            continue
        window = (next(iter(pids)), next(iter(frames)))
        clients = all(any(client in name for name in names) for client in CLIENTS)
        request = {"外部连接请求", "取消请求"}.issubset(names)
        if stage == "main":
            ready = clients and not request
        elif stage == "request":
            ready = clients and request and {"Codex Desktop", "官方订阅"} <= names
        else:
            other = "Codex Desktop" if stage == "Claude Desktop" else "Claude Desktop"
            ready = not clients and stage in names and other not in names and "刷新状态" in names
        if not ready:
            previous = None
            continue
        if original is not None:
            require(window == original, "The activation replaced the process or window")
        if previous == window and manager_pids() == pids:
            return window
        previous = window
    raise RuntimeError(f"Timed out waiting for the {stage} window")


def account_link(client):
    # Only public identifiers are accepted. Never copy a flavor file to the guest.
    data = json.load(sys.stdin)
    require(set(data) == {"flavorId", "portalId"}, "Only the two public IDs are allowed")
    for value in data.values():
        require(re.fullmatch(r"[A-Za-z0-9._-]+", value), "Invalid portal ID")
    return (f"cca-portal://portal?flavor={data['flavorId']}&portal={data['portalId']}"
            f"&app={client}&action=account_status")


def run(track, backend, case):
    require(track in ("default", "configured"), "Unknown configuration")
    check_session(backend)
    require(not manager_pids(), "A manager is already running")
    require(handler("cca") == DESKTOP.name, "Missing default handler for cca")
    expected = DESKTOP.name if track == "configured" else None
    require(handler("cca-portal") == expected, "Wrong portal registration")
    vault = keyring = None
    if case in ("vault-local", "vault-lock", "vault-reconnect", "vault-in-place"):
        spec = importlib.util.spec_from_file_location("rpm_vault", Path(__file__).with_name("rpm_vault.py"))
        vault = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(vault)
        if case != "vault-local":
            keyring = vault.Keyring()
    registry = dbus.SessionBus().get_object("org.a11y.Bus", "/org/a11y/bus", introspect=False)
    address = registry.GetAddress(dbus_interface="org.a11y.Bus", timeout=5)
    bus = dbus.bus.BusConnection(str(address))
    try:
        first = None
        if case == "forward" or vault:
            subprocess.run(["gio", "launch", str(DESKTOP)], check=True, timeout=15)
            first = wait_window(bus, "main")
        if vault:
            if case == "vault-reconnect":
                keyring.simulate_restart()
            vault.run(lambda label: surface(bus, label), keyring, in_place=case == "vault-in-place")
            require(manager_pids() == {first[0]}, "Manager did not survive the vault test")
        elif case in ("forward", "cold"):
            require(Gio.AppInfo.launch_default_for_uri(LINK, None), "GIO rejected the request")
            wait_window(bus, "request", first)
        else:
            require(track == "configured" and case in ("portal-claude", "portal-codex"),
                    "The standalone portal needs a configured build")
            link = account_link(case.split("-")[1])
            require(Gio.AppInfo.launch_default_for_uri(link, None), "GIO rejected the portal")
            wait_window(bus, "Claude Desktop" if case == "portal-claude" else "Codex Desktop")
    finally:
        bus.close()
    print(json.dumps({"track": track, "backend": backend, "case": case, "passed": True}))


if __name__ == "__main__":
    run(*sys.argv[1:])
