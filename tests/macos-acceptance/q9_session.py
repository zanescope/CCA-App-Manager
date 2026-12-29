"""R5 fix 8 · one interactive macOS plugin pass. Python 3.11, no network or UI control."""
import contextlib
import ctypes
import datetime
import fcntl
import hashlib
import io
import json
import os
import plistlib
import pwd
import re
import secrets
import signal
import stat
import subprocess
import sys
import tomllib
import zipfile
from pathlib import Path

# This file also runs as a standalone zipapp without service_probe.
# Keep the preview URL and the checked export identity in sync.
PORTAL = os.getenv("CCA_MAC_PORTAL", "cca://portal?flavor=example&portal=example-portal")
parts = re.fullmatch(r"([a-z][a-z0-9+.-]{0,63})://portal\?flavor=([A-Za-z0-9_-]{1,64})&portal=([A-Za-z0-9_-]{1,64})", PORTAL)
if not parts:
    raise ValueError("Invalid CCA_MAC_PORTAL")
SCHEME, FLAVOR_ID, PORTAL_ID = parts.groups()
BASE = "cca-portal-" + hashlib.sha256((FLAVOR_ID + "\0" + PORTAL_ID).encode()).hexdigest()[:24]
SIDE = BASE + "-sidebar"
QNAME = "cca-r58-q9"
# Defaults identify the original acceptance samples. For a new export supply
# the independently reviewed SHA-256 of each package via CCA_MAC_Q9_*_SHA256.
PIN = {
    "Codex-sidebar.zip": os.getenv("CCA_MAC_Q9_CODEX_SHA256", "3f83fb6beb3224bc38a49dc7bdcd8c10a7af7e34fa7a7386a77ac6c8e19cc791"),
    "Claude.mcpb": os.getenv("CCA_MAC_Q9_CLAUDE_SHA256", "02da3f275f4564b986e9e93da34bd9330a8b1969fa01dbb04aec8daa9f727d5d"),
    "Antigravity-App.zip": os.getenv("CCA_MAC_Q9_ANTIGRAVITY_SHA256", "b19b6513f7525b9dc4c567f6ac5b82f24403b3a2a28d32d29713179136a480ae"),
    "info.plist": "e5a4b597ca602262668a0c012dc6c085c2fb0ddeca8a9c0ae1f7908f76046d85",
    "document.wflow": "6cb15a419187ea58fa16aa1312bc835c9908527467fdb4f2d5b43b05bfeeebb2",
}
APPS = {
    "codex": ("ChatGPT", "com.openai.codex", "2DC432GLL2"),
    "claude": ("Claude", "com.anthropic.claudefordesktop", "Q6L2SF6YDW"),
    "ag": ("Antigravity", "com.google.antigravity", "EQHXZ8M8AV"),
}
UID = os.getuid()
SAFE_ENV = {"PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "LC_ALL": "C"}
SKIP = "SKIP"


class Blocked(Exception):
    pass


class Stop(Exception):
    pass


def require(ok, code="UNSAFE_TARGET"):
    if not ok:
        raise Blocked(code)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def present(p):
    return os.path.lexists(p)


def check_dir(p):
    st = p.lstat()
    require(stat.S_ISDIR(st.st_mode) and p.resolve(strict=True) == p and
            st.st_uid == UID and not st.st_mode & 0o022, "DIRECTORY_GUARD")
    return st


def write_new(p, data):
    fd = os.open(p, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "wb") as f:
        f.write(data)
        f.flush()
        os.fsync(fd)


@contextlib.contextmanager
def regular(p, edit=False):
    check_dir(p.parent)
    flags = os.O_RDWR | os.O_APPEND if edit else os.O_RDONLY
    fd = os.open(p, flags | os.O_NOFOLLOW | os.O_NONBLOCK)
    try:
        st = os.fstat(fd)
        require(stat.S_ISREG(st.st_mode) and st.st_nlink == 1 and st.st_uid == UID
                and st.st_size < 2**21 and not st.st_mode & 0o022, "FILE_GUARD")
        if edit:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        require(os.path.samestat(st, p.lstat()), "FILE_CHANGED")
        yield fd
    finally:
        os.close(fd)


def raw(fd):
    data = os.pread(fd, 2**21, 0)
    require(len(data) == os.fstat(fd).st_size and len(data) < 2**21, "FILE_CHANGED")
    return data


def read(p):
    with regular(p) as fd:
        return raw(fd)


def unpack(data):
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        return {k: z.read(k) for k in z.namelist()}


def gateway(original):
    """No hook, account, remote connector or tool. Keep the two MCPB files verbatim."""
    manifest = json.loads(original["manifest.json"])
    prompt = manifest["prompts"][0]
    plugin = dict(name=QNAME, version=manifest["version"],
                  description="CCA-App-Manager Q9 · 网关模式公开服务目录，仅供本地验收。",
                  author=manifest["author"],
                  mcpServers={"cca-r58": {"command": "node", "args": [
                      "$" + "{CLAUDE_PLUGIN_ROOT}/r58/server/index.cjs"]}})
    skill = ("---\nname: cca-portal\ndescription: CCA-App-Manager Q9 服务目录，由用户手动选择。\n"
             "disable-model-invocation: true\n---\n\n" + prompt["text"])
    entries = {".claude-plugin/plugin.json": json.dumps(plugin, ensure_ascii=False).encode(),
               "skills/cca-portal/SKILL.md": skill.encode(),
               **{"r58/" + k: v for k, v in original.items()}}
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w") as z:
        for k, v in entries.items():
            info = zipfile.ZipInfo(k, (2026, 12, 23, 0, 0, 0))
            info.external_attr = 0o100644 << 16
            z.writestr(info, v)
    return out.getvalue()


def codex_cache_version(market):
    # The enclosing archive has already passed the digest check. Its cache
    # identity follows the shipped plugin, even when testing a historical ZIP.
    prefix = "plugins/" + SIDE + "/"
    manifest = json.loads(market[prefix + ".codex-plugin/plugin.json"])
    catalog = json.loads(market[prefix + "server/catalog.json"])
    version = manifest.get("version")
    require(isinstance(version, str) and len(version) < 40 and
            re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version) and
            manifest.get("name") == catalog.get("name") == SIDE and
            catalog.get("version") == version, "WRONG_PACKAGE")
    return version


def builds(folder):
    if isinstance(folder, bytes):
        with zipfile.ZipFile(io.BytesIO(folder)) as z:
            b = {k: z.read(k) for k in PIN}
    else:
        b = {k: read(folder/k) for k in PIN}
    require({k: digest(v) for k, v in b.items()} == PIN, "WRONG_PACKAGE")
    market = unpack(b["Codex-sidebar.zip"])
    prefix = "plugins/" + SIDE + "/"
    version = codex_cache_version(market)
    cached = {SIDE + "/" + version + "/" + k[len(prefix):]: v
              for k, v in market.items() if k.startswith(prefix)}
    cl = unpack(b["Claude.mcpb"])
    ag = unpack(b["Antigravity-App.zip"])
    require(len(cached) == 13 and json.loads(ag["plugin.json"])["name"] == BASE)
    parts = {"market": market, "cache": cached, "claude": {"": gateway(cl)}, "ag": ag}
    for host in ("codex", "claude"):
        url = PORTAL + "&app=" + host + "&action=switch_official"
        require(url in (market[prefix+"server/catalog.json"].decode() if host == "codex"
                        else json.loads(cl["manifest.json"])["prompts"][0]["text"]))
        args = dict(title="CCA-App-Manager", bundle_id=APPS[host][1], url=url.replace("&", "&amp;"))
        svc = {"Contents/" + k: b[k].decode().format(**args).encode()
               for k in ("info.plist", "document.wflow")}
        for data in svc.values():
            plistlib.loads(data)
        parts["menu_" + host] = svc
    return parts


def targets(home, kit):
    return {
        "market": kit / "market",
        "cache": home / ".codex/plugins/cache" / SIDE,
        "ag": home / ".gemini/config/plugins" / BASE,
        "claude": home / "CCA-App-Manager-Q9.zip",
        **{"menu_" + h: home / "Library/Services" / (BASE + "-" + h + "-official.workflow")
           for h in ("codex", "claude")},
    }


def stamp(st):
    return [st.st_dev, st.st_ino, getattr(st, "st_birthtime", None)]


def publish(src, dst):
    # macOS renamex_np with RENAME_EXCL, even an existing empty target wins.
    fn = ctypes.CDLL(None, use_errno=True).renamex_np
    fn.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint]
    fn.restype = ctypes.c_int
    if fn(os.fsencode(src), os.fsencode(dst), 0x4) != 0:
        raise OSError(ctypes.get_errno(), "RENAME_EXCL")


def tree_files(root, allow, base=""):
    found = {}
    for item in root.iterdir():
        name = item.name
        is_dir = stat.S_ISDIR(item.lstat().st_mode)
        require(base + name + ("/" if is_dir else "") in allow, "UNRECOGNIZED_CONTENT")
        if is_dir:
            check_dir(item)
            found[name + "/"] = None
            found.update({name + "/" + k: v for k, v in tree_files(item, allow, base+name+"/").items()})
        else:
            found[name] = digest(read(item))
    return found


def expected(files):
    out = {k: digest(v) for k, v in files.items()}
    for k in files:
        for p in Path(k).parents:
            if p != Path("."):
                out[str(p) + "/"] = None
    return out


def remove_owned(root, files, identity, complete):
    if not present(root):
        return
    check_dir(root.parent)
    require(stamp(root.lstat()) == identity, "REPLACED")
    if "" in files:
        require(read(root) == files[""], "CHANGED")
        root.unlink()
        return
    check_dir(root)
    want = expected(files)
    have = tree_files(root, want)
    require(have == want if complete else have.items() <= want.items(), "CHANGED")
    for k, data in files.items():
        p = root/k
        if present(p):
            require(read(p) == data, "CHANGED")
            p.unlink()
    for k in sorted((k for k in want if k.endswith("/")), key=len, reverse=True):
        if present(root/k):
            (root/k).rmdir()
    root.rmdir()


def run(cmd, timeout=8):
    return subprocess.run(cmd, stdin=subprocess.DEVNULL, capture_output=True, timeout=timeout,
                          cwd="/", env=SAFE_ENV, check=True).stdout.decode(errors="replace")


def processes():
    return {int(row[0]): (int(row[1]), row[2]) for line in
            run(["/bin/ps", "-U", str(UID), "-o", "pid=,ppid=,comm="]).splitlines()
            if len(row := line.strip().split(None, 2)) == 3}


def host_status(key):
    name = APPS[key][0]
    exe = Path("/Applications")/(name+".app")/"Contents/MacOS"
    return any(Path(p).parent == exe for _, p in processes().values())


def app_check(key):
    name, bundle, team = APPS[key]
    app = Path("/Applications")/(name+".app")
    require(app.resolve(strict=True) == app, "WRONG_APP")
    rule = 'anchor apple generic and identifier "' + bundle + '" and certificate leaf[subject.OU] = "' + team + '"'
    run(["/usr/bin/codesign", "--verify", "--deep", "--strict", "-R=" + rule, str(app)], 70)
    version = plistlib.loads((app/"Contents/Info.plist").read_bytes())["CFBundleShortVersionString"]
    require(all(c in "0123456789." for c in version) and len(version) < 40, "BAD_VERSION")
    return version


def codex_node(folder):
    # Name, parent, working directory only. Never collect process arguments or environment.
    table = processes()
    for pid, (parent, path) in table.items():
        if Path(path).name != "node":
            continue
        for _ in range(6):
            if parent not in table:
                break
            parent, entry = table[parent]
            if entry == "/Applications/ChatGPT.app/Contents/MacOS/ChatGPT":
                try:
                    data = run(["/usr/sbin/lsof", "-nP", "-a", "-p", str(pid), "-d", "cwd", "-Fn"], 2)
                    if "n" + str(folder) in data.splitlines():
                        return True
                except subprocess.SubprocessError:
                    pass
                break
    return False


def config_block(market, tag):
    # Same two local stanzas as 'codex plugin marketplace add' + 'codex plugin add'
    # in a pristine profile. Never give the installer the user's other settings.
    return (f'\n# CCA-App-Manager-R58-Q9 {tag}\n[marketplaces.{SIDE}]\nsource_type = "local"\n'
            f'source = {json.dumps(str(market))}\n\n[plugins."{SIDE}@{SIDE}"]\nenabled = true\n').encode()


def check_merge(original, addition):
    require(not any(w in original.lower() for w in
                    (b"cca-portal", b"cca_portal", b"cca-r58-q9")), "EXISTING_CODEX")
    before = tomllib.loads(original.decode())
    after = tomllib.loads((original + addition).decode())
    for section, mapping in tomllib.loads(addition.decode()).items():
        require(isinstance(before.get(section, {}), dict), "CONFIG_LAYOUT")
        before.setdefault(section, {}).update(mapping)
    require(after == before, "CONFIG_LAYOUT")


class Session:
    def __init__(self, home, kit, parts, emit):
        self.kit, self.home, self.parts, self.emit = kit, home, parts, emit
        self.paths = targets(home, kit)
        self.toml = home/".codex/config.toml"
        self.journal = kit/"pending.json"
        self.state = json.loads(read(self.journal)) if present(self.journal) else {}

    def save(self):
        if self.state:
            tmp = self.kit/("journal-" + secrets.token_hex(8))
            write_new(tmp, json.dumps(self.state).encode())
            os.replace(tmp, self.journal)
        elif present(self.journal):
            self.journal.unlink()

    def stage(self, key):
        return self.kit/("stage-" + key)

    def put(self, key):
        paused = signal.pthread_sigmask(signal.SIG_BLOCK, (signal.SIGHUP, signal.SIGINT, signal.SIGTERM))
        try:
            self._put(key)
        finally:
            signal.pthread_sigmask(signal.SIG_SETMASK, paused)

    def _put(self, key):
        final, files = self.paths[key], self.parts[key]
        target = self.stage(key)
        check_dir(final.parent)
        require(not present(final) and not present(target), "OCCUPIED")
        if "" in files:
            write_new(target, files[""])
        else:
            target.mkdir(mode=0o700)
        info = {"id": stamp(target.lstat()), "complete": False}
        self.state[key] = info
        self.save()
        if "" not in files:
            for name, data in files.items():
                p = target/name
                p.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
                check_dir(p.parent)
                write_new(p, data)
            require(tree_files(target, expected(files)) == expected(files), "VERIFY_FAILED")
        else:
            require(read(target) == files[""], "VERIFY_FAILED")
        info["complete"] = True
        self.save()
        check_dir(final.parent)
        publish(target, final)
        self.verify(key)
        self.emit(key + ".files", "VERIFIED")

    def precheck(self, key):
        target = self.paths[key]
        check_dir(target.parent)
        require(not present(target), "OCCUPIED")
        if key == "cache":
            require(self.toml.lstat().st_mode & 0o077 == 0, "CONFIG_PERMISSIONS")
            require(not any("cca-portal" in entry.name.lower() for entry in target.parent.iterdir()),
                    "EXISTING_CODEX")
            require(not present(self.home/".codex/.tmp/marketplaces"/SIDE), "EXISTING_CODEX")
            check_merge(read(self.toml), config_block(self.paths["market"], "preflight"))
        if key == "ag":
            for d in target.parent.iterdir():
                if d.name.startswith("."):
                    continue
                require("cca-portal" not in d.name.lower(), "EXISTING_AG")
                check_dir(d)
                for rel in ("plugin.json", ".antigravity-plugin/plugin.json"):
                    if present(d/rel):
                        m = json.loads(read(d/rel))
                        require(m.get("name") != BASE and m.get("displayName") != "CCA-App-Manager", "EXISTING_AG")
        if key.startswith("menu_"):
            require(not any("cca-portal" in x.name.lower() and x not in self.paths.values()
                            for x in target.parent.iterdir()), "EXISTING_MENU")

    def codex(self):
        self.precheck("cache")
        self.put("market")
        self.put("cache")
        tag = secrets.token_hex(12)
        tail = config_block(self.paths["market"], tag)
        with regular(self.toml, True) as fd:
            old = raw(fd)
            check_merge(old, tail)
            ident = stamp(os.fstat(fd))
            self.state["config"] = {"tag": tag, "id": ident, "sha": digest(old), "size": len(old)}
            self.save()
            require(stamp(self.toml.lstat()) == ident and raw(fd) == old, "CONFIG_RACE")
            require(os.write(fd, tail) == len(tail), "SHORT_WRITE")
            os.fsync(fd)
            require(raw(fd) == old + tail and stamp(self.toml.lstat()) == ident, "CONFIG_RACE")
        self.emit("codex.registration", "TEMPORARY")

    def restore(self, *, recheck=False):
        rec = self.state["config"]
        tail = config_block(self.paths["market"], rec["tag"])
        resaved = False
        with regular(self.toml, True) as fd:
            current = raw(fd)
            size = rec["size"]
            if digest(current) != rec["sha"]:
                # Never restore a stale backup or drop concurrent edits.
                require(len(current) == size + len(tail) and digest(current[:size]) == rec["sha"]
                        and current[size:] == tail,
                        "CONFIG_EDITED")
                opened = os.fstat(fd)
                if stamp(opened) != rec["id"]:
                    # The host can save identical bytes via atomic replacement.
                    # Only reconsider on a second pass, with the exact original
                    # prefix, unique suffix and both owned plugin trees intact.
                    require(recheck and opened.st_dev == rec["id"][0] and
                            stat.S_IMODE(opened.st_mode) == 0o600, "CONFIG_REPLACED")
                    require(current.count(tail) == 1 and self.state == json.loads(read(self.journal)),
                            "CONFIG_RACE")
                    check_merge(current[:size], tail)
                    for key in ("market", "cache"):
                        require(self.state.get(key, {}).get("complete"), "INCOMPLETE_PLUGIN")
                        self.verify(key)
                    resaved = True
                require(raw(fd) == current and stamp(self.toml.lstat()) == stamp(opened)
                        and os.fstat(fd).st_nlink == 1, "CONFIG_RACE")
                os.ftruncate(fd, size)
                os.fsync(fd)
            require(digest(raw(fd)) == rec["sha"] and os.path.samestat(self.toml.lstat(), os.fstat(fd)),
                    "CONFIG_EDITED")
        del self.state["config"]
        self.save()
        if resaved:
            self.emit("codex.config.resave", "IDENTICAL_CONTENT")
        self.emit("codex.config", "ORIGINAL_BYTES")

    def cleanup(self, keys=None, *, recheck=False):
        paused = signal.pthread_sigmask(signal.SIG_BLOCK, (signal.SIGHUP, signal.SIGINT, signal.SIGTERM))
        try:
            self._cleanup(keys, recheck=recheck)
        finally:
            signal.pthread_sigmask(signal.SIG_SETMASK, paused)

    def _cleanup(self, keys, *, recheck=False):
        for key in ("config", "cache", "market", "ag", "claude", "menu_codex", "menu_claude"):
            if key not in self.state or (keys is not None and key not in keys):
                continue
            if key in ("market", "cache") and "config" in self.state:
                continue
            try:
                if key == "config":
                    self.restore(recheck=recheck)
                else:
                    info = self.state[key]
                    stage = self.stage(key)
                    selected = stage if present(stage) and stamp(stage.lstat()) == info["id"] else self.paths[key]
                    remove_owned(selected, self.parts[key], info["id"], info["complete"])
                    del self.state[key]
                    self.save()
                    self.emit(key + ".cleanup", "ABSENT")
            except (OSError, Blocked, ValueError) as exc:
                self.emit(key + ".cleanup", reason(exc))
                print("保留有变化的项目，未强制覆盖或删除。", self.toml if key == "config" else self.paths[key])

    def verify(self, key):
        p = self.paths[key]
        require(stamp(p.lstat()) == self.state[key]["id"], "REPLACED")
        if key == "claude":
            require(read(p) == self.parts[key][""], "CHANGED")
        else:
            require(tree_files(p, expected(self.parts[key])) == expected(self.parts[key]), "CHANGED")

    def assess(self, key, topic, message):
        result = answer(message)
        if result == "YES" and not host_status(key):
            result = "HOST_NOT_CONFIRMED"
        self.emit(key + "." + topic, result)
        return result == "YES"

    def inspect(self, key, menu=False):
        observe = lambda topic, msg: self.assess(key, topic, msg)
        if key == "codex":
            print("\n【Codex】在 ChatGPT 桌面版切到 Codex。只打开插件目录或设置，可关掉面板再打开刷新。")
            print("不要重启，不点安装、切线或余额。若要求重启，填 2。")
            visible = observe("D2.installed", "插件 → 已安装，CCA-App-Manager 已启用（只有市场搜索结果填 2）")
            if visible:
                self.verify("cache")
                observe("D2.discovery", "在设置的 MCP 列表、插件详情或输入框的插件选择器里看到了 cca_portal 服务或 cca-portal 技能")
                if observe("D2.view", "从侧栏打开 CCA-App-Manager，看到了服务目录和「充值、使用记录、密钥」三项（不发消息）"):
                    observe("D2.focus", "切到终端再切回，面板可正常显示且敏感信息未意外露出")
                    observe("D5.preview_entries", "页面能看到线路切换或官方预览入口，只看文字，别点击")
            version = codex_cache_version(self.parts["market"])
            self.emit("codex.D2.runtime", "NODE_CWD_MATCH" if codex_node(self.paths["cache"]/SIDE/version)
                      else "NOT_OBSERVED")
            observe("B1.B2.locale", "菜单、设置、用量与插件页符合当前语言")
            observe("C2.C3.identity", "仍是原登录账户，活动列表和归档列表都正常")
        elif key == "claude":
            print("\n【Claude Desktop】只使用原来的网关。没有官方账号也可以，不切模式。")
            print("插件页 → 添加（＋）→ 上传插件。按 ⇧⌘H 到个人文件夹，选 CCA-App-Manager-Q9.zip。")
            print("只选择本机的 cca-r58-q9。若已有同名项、提示同步分享、受管限制、要求改设置、联网授权或登录，取消并填 2。")
            print("只有确认是本轮本地包且信任时才同意添加。遇到权限请求不授权。")
            self.verify("claude")
            self.state["manual"] = True
            self.save()
            visible = observe("D3.upload", "插件列表里出现本轮 cca-r58-q9 且启用")
            if visible:
                observe("D3.skill", "在空白输入框输入 /，看到本插件的 cca-portal 候选后按 Esc，勿发送")
                observe("D3.service", "插件详情或 MCP 列表明确显示 cca-r58 服务已连接（仅有插件名填 2）")
                observe("D3.prompt", "提示词列表中看到该服务的 cca-portal（仅看到技能不算，不发送）")
            self.claude_cleanup()
            observe("B3.C4.provider", "仍能看到原网关模式和原有历史，不需登录")
            observe("B3.code", "当前网关下 Code 入口可用，只看现有页面")
            observe("B3.cowork", "Cowork 入口可见，不创建任务")
            observe("D3.statusline", "若已有 Claude Code 终端，原状态栏仍符合网关状态；没有就回车")
        else:
            print("\n【Antigravity App】手动打开原版 Antigravity.app，不选 IDE 或「Antigravity 中文」。")
            print("打开「自定义 → 已安装」，必要时关掉该面板再打开。不要登录、改权限、访问网站或发消息。")
            print("此包使用通用图标。请按 CCA-App-Manager 名称识别。")
            ag_seen = observe("D4.installed", "已安装列表显示 CCA-App-Manager，并处于启用状态")
            if ag_seen:
                self.verify("ag")
                observe("D4.D5.view", "打开 CCA-App-Manager 详情，在概览看到充值、使用记录、密钥三个链接")
                observe("D4.skill", "插件内容或技能选择器里能看到 cca-portal（不运行）")
            observe("B4.C2.account", "原账号、动态页面和已有代码块显示正常，不改语言")
        seen = False
        if menu:
            seen = observe("D1.menu", "点屏幕左上角当前客户端名称 → 服务，是否能看到「CCA-App-Manager · 预览切回官方」？只查看，不点这一项")
        return visible if key != "ag" else ag_seen, seen

    def claude_cleanup(self):
        if "manual" not in self.state:
            return
        print("如果刚才加了插件，请在 Claude 插件页仅移除这次新加的 cca-r58-q9，确认已从列表消失。")
        print("若没有安装或此前就有同名项，保留原样。不要删除其他插件。")
        pick = choice("1 已移除并消失，2 从未安装，其他情况回车保留待核对", ("1", "2", ""))
        self.emit("claude.D3.removal", {"1":"REMOVED_BY_USER", "2":"NEVER_INSTALLED", "":"UNCONFIRMED"}[pick])
        if pick:
            del self.state["manual"]
            self.save()

    def task(self, key, menus):
        menu = "menu_" + key
        owns = {"codex": {"config", "market", "cache"}, "ag": {"ag"}, "claude": {"claude"}}[key]
        try:
            version = app_check(key)
            self.emit(key + ".signed", version)
            print("\n" + APPS[key][0] + " " + version + " 签名正常。")
            require(os.stat("/dev/console").st_uid == UID, "NOT_FOREGROUND")
            if key == "codex":
                require(not any(Path(x).name in (os.getenv("CCA_MAC_EXECUTABLE"), "cca-app-manager") for _, x in
                                processes().values()), "WORKBENCH_RUNNING")
                self.codex()
            else:
                self.precheck(key)
                self.put(key)
            if menus and key != "ag":
                try:
                    self.precheck(menu)
                    self.put(menu)
                except (Blocked, OSError, ValueError) as exc:
                    self.emit(menu + ".skip", reason(exc))
            visible, saw_menu = self.inspect(key, menu in self.state and self.state[menu]["complete"])
        except (Blocked, OSError, ValueError, subprocess.SubprocessError) as exc:
            self.emit(key + ".stop", reason(exc))
            print("这一端的自动步骤已停止，将继续下一端。")
            return
        finally:
            self.cleanup(owns | {menu})
            if key == "codex" and "config" in self.state:
                # Re-open before asking about removal, not after all hosts finish.
                self.cleanup(owns, recheck=True)
        if not (set(self.state) & (owns | {menu})):
            print("本轮临时文件已撤下。关掉插件面板再打开即可，不用退出客户端。")
            if key != "claude" and visible:
                self.assess(key, "removed", "本轮 CCA-App-Manager 已从已安装列表消失（此前未见请回车）")
            if saw_menu and not present(self.paths[menu]):
                self.assess(key, "D1.removed", "刚才看到的预览服务现在已消失（此前未见请回车）")
            self.assess(key, "E3.history", "原账号或原网关与已有历史仍正常，没有要求重新登录")


def reason(exc):
    return str(exc) if isinstance(exc, Blocked) else type(exc).__name__


def choice(message, allowed):
    while True:
        require(os.stat("/dev/console").st_uid == UID, "NOT_FOREGROUND")
        print(message)
        value = input("> ").strip().lower()
        require(os.stat("/dev/console").st_uid == UID, "NOT_FOREGROUND")
        if value == "q":
            raise Stop()
        if value in allowed:
            return value
        print("只需输入选项数字或 q，不要输入账号或密钥。")


def answer(message):
    values = {"1": "YES", "2": "NOT_SEEN", "0": "ISSUE", "": SKIP}
    return values[choice(message + "  [1 符合 / 2 未见或受限 / 0 异常 / 回车跳过]", values)]


def event_log(kit):
    now = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    events = kit/("receipt-" + now + "-" + secrets.token_hex(3) + ".jsonl")
    write_new(events, b"")
    def emit(step, code):
        row = json.dumps({"at":datetime.datetime.now().astimezone().isoformat(timespec="seconds"),
                          "item":step, "result":code}) + "\n"
        with regular(events, True) as fd:
            os.write(fd, row.encode())
            os.fsync(fd)
        if code not in ("YES", "NOT_SEEN", "ISSUE", SKIP):
            with contextlib.suppress(OSError):
                print(" ·", step, code, flush=True)
    return emit


@contextlib.contextmanager
def exclusive(kit):
    require(not check_dir(kit).st_mode & 0o077, "KIT_PERMISSIONS")
    fd = os.open(kit, os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield
    finally:
        os.close(fd)


def execute(s):
    if s.state:
        print("上次尚未收尾，本次只核对清理。不会重复安装。")
        s.cleanup(recheck=True)
        if "manual" in s.state:
            s.claude_cleanup()
        return
    print("""
Q9 · R5 修复版 8 · 只在当前日用账户操作，不用切用户。
请先保存工作，暂停编辑 Codex 配置。测试期间让工作台保持关闭，不要退出正在用的客户端。
不自动开关窗口。未打开的客户端等提示后手动打开。登录页、权限或策略限制均跳过。
不登录、不发消息、不改网关或系统设置，不点击余额、密钥、线路或预览链接。

临时范围
  Codex 会在 ~/.codex/config.toml 末尾追加本地市场和插件两段，放入对应插件缓存。
  验完立即比对并撤回，若配置另有改动则保留现场。不会备份登录数据。
  Claude 网关用本轮生成的本地插件 ZIP，由你手动添加并移除，服务只提供提示词。
  Antigravity 只临时放入一个新的插件目录。已占用的目标跳过。
  选 9 还会临时放入 Codex 与 Claude 两份「服务」菜单文件，只看不点，不启用权限。
  客户端可能留下最近使用或缓存记录，脚本不清空任何客户端缓存。
输入 q 或按 Ctrl+C 提前收尾。只记录选项与检查结果，不采集对话或屏幕。
""")
    mode = choice("8 三端插件　9 三端插件加服务菜单　回车不写入客户端并结束", ("", "8", "9"))
    if not mode:
        s.emit("consent", "DECLINED")
        return
    s.emit("consent", "WITH_MENUS" if mode == "9" else "PLUGINS")
    for key in ("codex", "claude", "ag"):
        s.task(key, mode == "9")
    return True


def main():
    os.umask(0o077)
    home = Path(pwd.getpwuid(UID).pw_dir)
    kit = home/".config/cca-app-manager/cca-q9"
    require(UID != 0 and home == Path.home() and UID == os.geteuid() == os.stat("/dev/console").st_uid
            and sys.stdin.isatty() and sys.stdout.isatty() and os.tcgetpgrp(0) == os.getpgrp(),
            "FOREGROUND_TERMINAL_ONLY")
    require(os.getenv("CODEX_HOME", str(home/".codex")).rstrip("/") == str(home/".codex"), "CUSTOM_CODEX_HOME")
    check_dir(home)
    with exclusive(kit):
        launcher = kit/"go"
        require(os.path.samefile(sys.argv[0], launcher), "WRONG_LAUNCHER")
        bundle = read(launcher)
        parts = builds(bundle)
        emit = event_log(kit)
        s = Session(home, kit, parts, emit)
        emit("Q9.R58", digest(bundle))
        emit("claude.adapter.sha256", digest(parts["claude"][""]))
        done = False
        sigs = (signal.SIGTERM, signal.SIGHUP, signal.SIGINT)
        def abort(*_):
            raise Stop()
        for sig in sigs:
            signal.signal(sig, abort)
        try:
            done = execute(s)
        except (Stop, EOFError, KeyboardInterrupt):
            emit("run", "INTERRUPTED")
        except BaseException as exc:
            emit("run", reason(exc))
        finally:
            for sig in sigs:
                signal.signal(sig, signal.SIG_IGN)
            s.cleanup()
            if "manual" in s.state:
                print("如已安装，请在 Claude 内只移除本轮 cca-r58-q9。再次运行同一命令可确认清理。")
            emit("run.completed", "FINISHED" if done else "NOT_FULL_RUN")
            emit("end", "CHECK_CLEANUP" if s.state else "SESSION_FILES_CLEAN")
            print("回执目录", kit)
            if s.state:
                print("有项目需复核，保留现场。请不要手动覆盖配置或重装。")
                return 2
            print("本轮临时文件已收尾。插件页面与服务加载结果以回执中的分项为准。")
            return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, Blocked) as error:
        print("未能继续，请在原日用账户的前台终端运行。", reason(error))
        sys.exit(1)
