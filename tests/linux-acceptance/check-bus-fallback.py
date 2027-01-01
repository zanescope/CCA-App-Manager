# SPDX-License-Identifier: AGPL-3.0-only
"""Run on Linux, from a checkout with dbus-run-session and the Rust toolchain."""
import json
from pathlib import Path
import os
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
TEST = "consent_distinguishes_absence_from_interrupted_service"


def binary():
    output = subprocess.check_output(
        ["cargo", "test", "--locked", "-p", "connections", "--test", "linux_store",
         "--no-run", "--message-format=json"], cwd=ROOT, text=True,
    )
    binaries = [row["executable"] for row in map(json.loads, output.splitlines())
                if row["reason"] == "compiler-artifact" and row.get("executable")
                and row["target"]["name"] == "linux_store"]
    exe, = binaries
    return exe


def run(exe, registered):
    with tempfile.TemporaryDirectory(prefix="cca-bus-", dir="/tmp") as name:
        root = Path(name)
        (root / "test-owner").touch(mode=0o600)
        services = root / "services"
        services.mkdir()
        # One bus has no provider. The other advertises a provider whose
        # activation fails. Neither bus can activate host D-Bus services.
        if registered:
            (services / "org.freedesktop.secrets.service").write_text(
                "[D-BUS Service]\nName=org.freedesktop.secrets\nExec=/bin/false\n"
            )
        path = root / ("bus" if registered else "empty")
        config = root / "session.conf"
        config.write_text(f"""<busconfig>
          <type>session</type><listen>unix:path={path}</listen>
          <servicedir>{services}</servicedir>
          <policy context="default">
            <allow send_destination="*"/><allow own="*"/><allow receive_sender="*"/>
          </policy>
        </busconfig>""")
        env = dict(HOME=name, XDG_RUNTIME_DIR=name, XDG_DATA_HOME=name,
                   CCA_TEST_VAULT_PRIVATE_ROOT=name, PATH=os.defpath)
        output = subprocess.check_output(
            ["dbus-run-session", "--config-file=" + str(config), "--", exe, "--exact", TEST],
            env=env, text=True, timeout=30,
        )
        if "1 passed; 0 failed; 0 ignored" not in output:
            raise RuntimeError("The isolated Linux vault test did not run")
        vault = root / "CCA-Shared-State/linux-vault"
        if registered and vault.exists():
            raise RuntimeError("Service activation failure incorrectly enabled local storage")
        if not registered and not (vault / "enabled").is_file():
            raise RuntimeError("No-service fallback is unavailable")


if __name__ == "__main__":
    test_binary = binary()
    for has_provider in (False, True):
        run(test_binary, has_provider)
    print("No provider and failed activation were handled separately")
