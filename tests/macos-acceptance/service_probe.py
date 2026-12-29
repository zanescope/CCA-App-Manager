# SPDX-License-Identifier: AGPL-3.0-only
"""Evidence helpers for isolated macOS Services checks. No credentials or UI access."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import stat
import subprocess

# Keep the preview URL and the checked export identity in sync.
PORTAL = os.getenv("CCA_MAC_PORTAL", "cca://portal?flavor=example&portal=example-portal")
parts = re.fullmatch(r"([a-z][a-z0-9+.-]{0,63})://portal\?flavor=([A-Za-z0-9_-]{1,64})&portal=([A-Za-z0-9_-]{1,64})", PORTAL)
if not parts:
    raise ValueError("Invalid CCA_MAC_PORTAL")
SCHEME, FLAVOR_ID, PORTAL_ID = parts.groups()
BASE = "cca-portal-" + hashlib.sha256((FLAVOR_ID + "\0" + PORTAL_ID).encode()).hexdigest()[:24]
BUNDLE_ID = os.getenv("CCA_MAC_BUNDLE_ID", "com.example.workbench")
EXECUTABLE = os.getenv("CCA_MAC_EXECUTABLE", "cca-app-manager")
if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_. -]*", EXECUTABLE):
    raise ValueError("Invalid CCA_MAC_EXECUTABLE")

HOSTS = {"codex": "com.openai.codex", "claude": "com.anthropic.claudefordesktop"}
# These are the Mac switch engine's targets. Claude/config.json is a separate
# client preference file and can be replaced when the client opens.
DESKTOP_3P = "Library/Application Support/Claude-3p/"
LIBRARY_3P = DESKTOP_3P + "configLibrary"
WATCHED = {
    "codex.settings": ".codex/config.toml",
    "codex.auth": ".codex/auth.json",
    "code.settings": ".claude/settings.json",
    "code.preferences": ".claude.json",
    "claude.desktop": "Library/Application Support/Claude/claude_desktop_config.json",
    "claude.settings": "Library/Application Support/Claude/config.json",
    "claude3p.desktop": DESKTOP_3P + "claude_desktop_config.json",
    "claude3p.library": LIBRARY_3P,
    "claude3p.meta": LIBRARY_3P + "/_meta.json",
    "claude3p.gateway": LIBRARY_3P + "/7dcf4976-a81d-4e4d-9bdc-cd142f5b4f8b.json",
    "workbench.dir": "Library/Application Support/CCA-App-Manager",
    "ag.plugins": ".gemini/config/plugins",
}


def external_profile_stamp(library, expected):
    """Detect edits in place without reading profile contents or reporting filenames."""
    separately_watched = {Path(WATCHED[k]).name for k in ("claude3p.meta", "claude3p.gateway")}
    fd = None
    try:
        fd = os.open(library, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        current = os.fstat(fd)
        if not os.path.samestat(expected, current):
            raise OSError("profile directory changed")
        rows = []
        for name in sorted(os.listdir(fd)):
            if name in separately_watched or not name.lower().endswith(".json"):
                continue
            entry = os.stat(name, dir_fd=fd, follow_symlinks=False)
            if not stat.S_ISREG(entry.st_mode):
                raise OSError("unexpected profile")
            rows.append((os.fsencode(name), entry.st_dev, entry.st_ino, entry.st_size,
                         entry.st_mtime_ns, entry.st_ctime_ns))
        if os.fstat(fd).st_mtime_ns != expected.st_mtime_ns:
            raise OSError("profile directory edited")
        return hashlib.sha256(repr(rows).encode()).hexdigest()
    except FileNotFoundError as error:
        # A disappearing entry is not evidence of an empty or absent library.
        raise OSError("profile moved") from error
    finally:
        if fd is not None:
            os.close(fd)


def snapshot(home):
    """Inspect only inode metadata. Do not follow a symlink in any component."""
    result = {}
    for key, rel in WATCHED.items():
        p = Path(home)
        try:
            for name in Path(rel).parts:
                p = p / name
                st = p.lstat()
                if stat.S_ISLNK(st.st_mode):
                    raise OSError("redirect")
            result[key] = (st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns)
            if key == "claude3p.library":
                result[key] += (external_profile_stamp(p, st),)
        except FileNotFoundError:
            result[key] = None
        except OSError:
            result[key] = "unknown"
    return result


def changes(before, after):
    """Keep unobservable paths separate from changes. Only return symbolic labels."""
    result = {}
    for key in before:
        a, b = before[key], after[key]
        if "unknown" in (a, b):
            result[key] = "UNOBSERVED"
        elif a != b:
            if a is None:
                result[key] = "CREATED"
            elif b is None:
                result[key] = "REMOVED"
            elif a[:2] != b[:2]:
                result[key] = "REPLACED"
            else:
                result[key] = "STAT_CHANGED"
    return result


def removal_outcome(visible, removed, answer=None):
    # Q10 recorded one generic removal answer even when neither host showed a menu.
    if not removed:
        return "CHECK_FILES"
    if visible != "1":
        return "NOT_OBSERVED"
    return {"1": "GONE", "2": "STILL_PRESENT", "0": "ABNORMAL"}.get(answer, "SKIP")


def service_files(host, info, workflow, url):
    """Validate both host bindings and the single approved preview before staging."""
    bid = HOSTS[host]
    services = plistlib.loads(info)["NSServices"]
    wf = plistlib.loads(workflow)
    meta = wf["workflowMetaData"]
    script = 'on run {input, parameters}\n    open location "' + url + '"\n    return {}\nend run'
    if not (len(services) == 1
            and services[0]["NSMessage"] == "runWorkflowAsService"
            and services[0]["NSRequiredContext"] == {"NSApplicationIdentifier": bid}
            and meta["applicationBundleID"] == meta["serviceApplicationBundleID"] == bid
            and meta["workflowTypeIdentifier"] == "com.apple.Automator.servicesMenu"
            and len(wf["actions"]) == 1
            and wf["actions"][0]["action"]["ActionBundlePath"] == "/System/Library/Automator/Run AppleScript.action"
            and wf["actions"][0]["action"]["BundleIdentifier"] == "com.apple.Automator.RunScript"
            and wf["actions"][0]["action"]["ActionParameters"]["source"].strip() == script):
        raise ValueError("WRONG_SERVICE")
    return {"Contents/Info.plist": info, "Contents/document.wflow": workflow}


def pbs_entry(parsed, host):
    # pbs may print NSString characters as four-digit Unicode escapes.
    labels = re.findall(r'\bdefault\s*=\s*"([^"]*)"\s*;', parsed)
    if len(labels) != 1:
        return False
    label = re.sub(r"\\U([a-fA-F0-9]{4})", lambda m: chr(int(m[1], 16)), labels[0])
    return (parsed.count("NSMessage = runWorkflowAsService;") == 1
            and parsed.count("NSApplicationIdentifier = ") == 1
            and 'NSApplicationIdentifier = "' + HOSTS[host] + '";' in parsed
            and label == "CCA-App-Manager · 预览切回官方")


def cache_entry(dump, path):
    """pbs -dump can be empty or change format. Absence alone is inconclusive."""
    if not dump:
        return "UNKNOWN"
    known = False
    invalid = False
    for line in dump.splitlines():
        if "NSBundlePath" not in line:
            continue
        match = re.fullmatch(r'\s*NSBundlePath\s*=\s*(?:"(/[^"]+)"|(/[^\s";]+));\s*', line)
        if not match:
            invalid = True
            continue
        if (match[1] or match[2]) == os.fspath(path):
            return "FOUND"
        known = True
    return "NOT_LISTED" if known and not invalid else "UNKNOWN"


def _default_manager():
    # Resolve only. Never open a URL, register a bundle or change a preference.
    query = """
    ObjC.import('AppKit');
    const url = $.NSURL.URLWithString(%s);
    const app = $.NSWorkspace.sharedWorkspace.URLForApplicationToOpenURL(url);
    JSON.stringify(app.isNil() ? null : ObjC.unwrap(app.path))
    """ % json.dumps(SCHEME + "://portal")
    out = subprocess.run(["/usr/bin/osascript", "-l", "JavaScript", "-e", query],
                         check=True, capture_output=True, text=True, timeout=8)
    return json.loads(out.stdout)


def handler_preflight(app, executable_sha256):
    """Require the reviewed build and the exact copy selected by Launch Services."""
    path = _default_manager()
    issues = []
    if path is None:
        issues.append("NO_HANDLER")
    elif not os.path.samefile(app, path):
        issues.append("OTHER_COPY")
    contents = app / "Contents"
    info = plistlib.loads((contents / "Info.plist").read_bytes())
    if info.get("CFBundleIdentifier") != BUNDLE_ID:
        issues.append("OTHER_PRODUCT")
    registrations = info.get("CFBundleURLTypes", [])
    if len(registrations) != 1 or registrations[0].get("CFBundleURLSchemes") != [SCHEME]:
        issues.append("WRONG_SCHEME")
    # Different test builds can share the same display name, ID and version.
    exe = contents / "MacOS" / EXECUTABLE
    if (info.get("CFBundleExecutable") != exe.name or exe.is_symlink() or not exe.is_file()
            or hashlib.sha256(exe.read_bytes()).hexdigest() != executable_sha256):
        issues.append("OTHER_BUILD")
    if not issues:
        subprocess.run(["/usr/bin/codesign", "--verify", "--deep", "--strict", app],
                       check=True, capture_output=True, timeout=60)
    return issues


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="只读核对 CCA-App-Manager与系统默认处理器，不打开应用。")
    parser.add_argument("--manager", type=Path, required=True)
    parser.add_argument("--executable-sha256", required=True, help="来自已核对镜像的主程序 SHA-256")
    args = parser.parse_args()
    try:
        errors = handler_preflight(args.manager, args.executable_sha256)
    except (OSError, ValueError, TypeError, AttributeError, plistlib.InvalidFileException,
            subprocess.SubprocessError) as exc:
        parser.exit(2, "PREFLIGHT_ERROR " + type(exc).__name__ + "\n")
    print(" ".join(errors) if errors else "HANDLER_MATCH")
    raise SystemExit(int(bool(errors)))
