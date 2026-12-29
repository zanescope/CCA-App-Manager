# SPDX-License-Identifier: AGPL-3.0-only
"""Mac B4/D3/D5. Test the pinned renderer component and R5 fix 11/12 exports.

Use Node 24, playwright-core plus marked 15 in a temporary dependency directory.
Pass three absolute paths: the delivery's plugins folder, the dependency folder
containing node_modules and the matching Playwright chrome-headless-shell.
No installed browser, desktop app, protocol handler or user's profile is used.
"""

import hashlib
import io
import mmap
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
from zipfile import ZipFile

RENDERER = Path("/Applications/Antigravity.app/Contents/Resources/bin/language_server")
ASSETS = (
    "index.html", "main.js", "prism_bundle.js", "compiled_tailwind.css",
    "jetbox.css", "i18n/en.json", "i18n/zh-CN.json", "i18n/zh-TW.json",
)
RENDERERS = {
    "1a8b5a0dfe263476c53e7bf7cef9bd3eb746aeaa9ead08ad1161218530e7c98f": "2.43.0",
    "14a5a24b87e11850cd083c9bc200487d0d13e391a625aa5ef3a486bacdfdfef0": "2.43.1",
}
CLAUDE_SHA = os.getenv("CCA_MAC_OFFLINE_CLAUDE_SHA256", "d4b533b76f3958c7cd4a1447b4c836c56fbce9eff73e4f03e2ecfb56d2a1c652")
CODEX_SHA = os.getenv("CCA_MAC_OFFLINE_CODEX_SHA256", "6d6c1e34a88e6770c9cdea96725ee0a4185cd43c3ba283deb11abb5f7851d8de")


def verify(data, digest):
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError("Unreviewed input. Check the client version and release first.")


def put(target, data):
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_bytes(data)


def stage_language(folder):
    # The App stores its static assets in an embedded ZIP. No host execution.
    with RENDERER.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as buf:
        end = buf.rfind(b"PK\x05\x06")
        if end < 0:
            raise ValueError("Missing renderer archive")
        size, offset, comment = struct.unpack_from("<IIH", buf, end + 12)
        with ZipFile(io.BytesIO(buf[end-size-offset:end+22+comment])) as archive:
            files = {name: archive.read(name) for name in ASSETS}
    version = RENDERERS.get(hashlib.sha256(b"".join(files.values())).hexdigest())
    if version is None:
        raise ValueError("Unknown renderer. Review the language bindings before testing.")
    for name, content in files.items():
        put(folder / name, content)
    return version


def stage_plugin(archive, digest, folder, names):
    data = archive.read_bytes()
    verify(data, digest)
    with ZipFile(io.BytesIO(data)) as z:
        for name in names:
            entry, = (s for s in z.namelist() if s == name or s.endswith("/" + name))
            put(folder / name, z.read(entry))


def main(plugins, deps, shell):
    if not all(p.is_absolute() for p in (plugins, deps, shell)):
        raise ValueError("Absolute paths required")
    node = shutil.which("node")
    if not node or shell.name != "chrome-headless-shell" or not shell.is_file():
        raise ValueError("Node 24 and a Playwright headless shell are required")
    with tempfile.TemporaryDirectory(prefix="cca-offline-") as temp:
        work = Path(temp)
        version = stage_language(work / "assets")
        stage_plugin(plugins / "Claude.mcpb", CLAUDE_SHA, work / "claude",
                     ["manifest.json", "server/index.cjs"])
        stage_plugin(plugins / "Codex-sidebar.zip", CODEX_SHA, work / "codex",
                     ["view.html", "navigation.cjs", "catalog.json", "catalog.cjs"])
        driver = Path(__file__).with_name("offline-components.mjs")
        shutil.copyfile(driver, work / driver.name)
        (work / "node_modules").symlink_to(deps / "node_modules", target_is_directory=True)
        env = {"HOME": temp, "TMPDIR": temp, "PATH": "/usr/bin:/bin",
               "CCA_BROWSER_BIN": str(shell), "CCA_RENDERER_VERSION": version, "XDG_CACHE_HOME": temp}
        for key in ("CCA_MAC_PORTAL", "CCA_MAC_PORTAL_ORIGIN"):
            if key in os.environ:
                env[key] = os.environ[key]
        subprocess.run([node, driver.name], cwd=work, env=env, check=True)


if __name__ == "__main__":
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    main(*(Path(arg) for arg in sys.argv[1:]))
