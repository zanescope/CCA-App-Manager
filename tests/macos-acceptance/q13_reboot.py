# SPDX-License-Identifier: AGPL-3.0-only
"""R5 fix 10. Arm a private one-boot preview check; do not install or change clients."""
import contextlib
import ctypes
import fcntl
import hashlib
import json
import os
from pathlib import Path
import plistlib
import pwd
import re
import secrets
import signal
import stat
import subprocess
import sys
import time
import zipfile

SOURCE = Path(__file__).resolve().parent
if not getattr(sys.modules[__name__].__loader__, "archive", None):
    sys.path.insert(0, str(SOURCE))
import service_probe as probe
from launch_binding import ready_launch, BindingError

UID = os.getuid()
HOME = Path(pwd.getpwuid(UID).pw_dir)
KIT = HOME / ".config/cca-app-manager/cca-q13"
SERVICES = HOME / "Library/Services"
APP = Path(os.getenv("CCA_MAC_APP", "/Applications/CCA-App-Manager.app"))
EXE = APP / "Contents/MacOS" / probe.EXECUTABLE
SHA = os.getenv("CCA_MAC_MANAGER_SHA256", "18cb6dd0cc8ee4e6f52427af1fa1b9c77e5ce0f3d9127800672d74fb9cb4bbb2")
ID = probe.BUNDLE_ID
BASE = probe.BASE
CLIENTS = dict(probe.HOSTS, ag="com.google.antigravity")
NAMES = {"codex": "ChatGPT（Codex）", "claude": "Claude", "ag": "Antigravity"}
FILES = {"codex": "ChatGPT", "claude": "Claude", "ag": "Antigravity"}
PINS = {"info.plist": "e5a4b597ca602262668a0c012dc6c085c2fb0ddeca8a9c0ae1f7908f76046d85",
        "document.wflow": "6cb15a419187ea58fa16aa1312bc835c9908527467fdb4f2d5b43b05bfeeebb2"}
PBS = "/System/Library/CoreServices/pbs"
ENV = dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", HOME=str(HOME), LANG="en_US.UTF-8")
CORE = {"codex.settings", "codex.auth", "code.settings", "claude.desktop",
        "claude3p.desktop", "claude3p.library", "claude3p.meta", "claude3p.gateway",
        "code.credentials", "ag.settings", "ag.plugins", "codex.plugin", "ag.plugin"}
probe.WATCHED.update({
    "code.credentials": ".claude/.credentials.json",
    "ag.settings": ".gemini/settings.json",
    "codex.plugin": ".codex/plugins/cache/" + BASE + "-sidebar",
    "ag.plugin": ".gemini/config/plugins/" + BASE,
})
QUERY = """
ObjC.import('AppKit')
const ws=$.NSWorkspace.sharedWorkspace, u=$.NSURL.URLWithString(%s)
const chosen=ws.URLForApplicationToOpenURL(u)
function rows(id){
  let a=$.NSRunningApplication.runningApplicationsWithBundleIdentifier(id), out=[]
  for(let i=0; i<Number(a.count); i++){
    const r=a.objectAtIndex(i)
    if (r.terminated) continue
    out.push({pid:Number(r.processIdentifier),started:Number(r.launchDate.timeIntervalSince1970),
      ready:!!r.finishedLaunching, exe:ObjC.unwrap(r.executableURL.path), app:ObjC.unwrap(r.bundleURL.path)})
  }
  return out
}
const result={defaultApp:chosen.isNil()?null:ObjC.unwrap(chosen.path),
 paths:ObjC.deepUnwrap(ws.URLsForApplicationsToOpenURL(u).valueForKey("path"))}
for(const [k,v] of Object.entries(%s))result[k]=rows(v)
JSON.stringify(result)
""" % (json.dumps(probe.SCHEME + "://portal"), json.dumps(dict(CLIENTS, manager=ID)))


class Halt(Exception):
    pass


def require(value, message):
    if not value:
        raise Halt(message)


def run(*cmd, timeout=12):
    result = subprocess.run(cmd, env=ENV, stdin=subprocess.DEVNULL, capture_output=True,
                            check=True, timeout=timeout, cwd="/")
    # -read_bundle prints service records through NSLog on this macOS.
    return (result.stdout + (result.stderr if cmd[0] == PBS else b"")).decode(errors="replace")


def digest(data):
    return hashlib.sha256(data).hexdigest()


def boot():
    value = run("/usr/sbin/sysctl", "-n", "kern.bootsessionuuid").strip().lower()
    require(re.fullmatch(r"[0-9a-f-]{36}", value), "无法识别本次系统启动")
    return digest(value.encode())


def check_dir(path, private=False):
    s = path.lstat()
    require(path.resolve() == path and stat.S_ISDIR(s.st_mode) and s.st_uid == UID
            and not (s.st_mode & (0o077 if private else 0o022)), "目录身份或权限异常")


def foreground():
    require(UID != 0 and os.stat("/dev/console").st_uid == UID
            and not os.environ.get("SSH_CONNECTION"), "请在本机原账户的前台终端执行")


def state():
    return json.loads(run("/usr/bin/osascript", "-l", "JavaScript", "-e", QUERY))


def route(s):
    require(s["defaultApp"] == str(APP) and s["paths"] == [str(APP)],
            "协议未唯一指向已装工作台，未更改默认程序")


def verified():
    foreground()
    require(APP.resolve() == APP and EXE.resolve() == EXE and not probe.handler_preflight(APP, SHA),
            "工作台版本、签名或协议不符")
    s = state()
    route(s)
    return s


def inventory():
    """Only inspect signed bundles in /Applications, never client user data."""
    teams = {"codex": "2DC432GLL2", "claude": "Q6L2SF6YDW", "ag": "EQHXZ8M8AV"}
    result = {}
    for key, name in FILES.items():
        path = Path("/Applications", name + ".app")
        if not path.is_dir() or path.resolve() != path:
            result[key] = "NOT_FOUND"
            continue
        rule = f'anchor apple generic and identifier "{CLIENTS[key]}" and certificate leaf[subject.OU] = "{teams[key]}"'
        try:
            run("/usr/bin/codesign", "--verify", "--deep", "--strict", "-R=" + rule, str(path), timeout=60)
            info = plistlib.loads((path / "Contents/Info.plist").read_bytes())
            ver = info.get("CFBundleShortVersionString")
            result[key] = ver if isinstance(ver, str) and re.fullmatch(r"[0-9.]{1,40}", ver) else "UNKNOWN"
        except (OSError, subprocess.SubprocessError, ValueError, plistlib.InvalidFileException):
            result[key] = "UNVERIFIED"
    return result


def stamps():
    # No file data, paths, raw inode numbers or per-user timestamps are stored.
    return {k: digest(repr(v).encode()) for k, v in probe.snapshot(HOME).items() if k in CORE}


def clients(s):
    active = {}
    for key, name in FILES.items():
        path = Path("/Applications", name + ".app")
        r = s[key]
        if (len(r) == 1 and r[0]["ready"] and r[0]["app"] == str(path)
                and Path(r[0]["exe"]).parent == path / "Contents/MacOS"):
            active[key] = r[0]["pid"]
    return active


def url(host):
    require(host in probe.HOSTS, "不支持的宿主")
    return probe.PORTAL + "&app=" + host + "&action=switch_official"


def binding(s, when, old=None):
    route(s)
    return ready_launch(s["manager"], requested=when, locked=old, verify=lambda row:
                        row["app"] == str(APP) and row["exe"] == str(EXE))


def service_files(host, templates):
    require({k: digest(v) for k, v in templates.items()} == PINS, "菜单模板校验失败")
    args = dict(title="CCA-App-Manager", bundle_id=probe.HOSTS[host], url=url(host).replace("&", "&amp;"))
    a, b = [templates[k].decode().format(**args).encode() for k in PINS]
    return probe.service_files(host, a, b, url(host))


def publish(src, dst):
    swap = ctypes.CDLL(None, use_errno=True).renamex_np
    swap.argtypes = (ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint)
    swap.restype = ctypes.c_int
    if swap(os.fsencode(src), os.fsencode(dst), 4) != 0:  # RENAME_EXCL
        raise Halt("目标位置已占用或不可写，未替换任何文件")


def identity(p):
    st = p.lstat()
    return [st.st_dev, st.st_ino, st.st_birthtime]


def write_new(path, data, mode=0o600):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, mode)
    with os.fdopen(fd, 'wb') as out:
        out.write(data)
        out.flush()
        os.fsync(out.fileno())


def exists(p):
    return os.path.lexists(p)


def cleanup_tree(path, owner, files):
    if not exists(path):
        return
    check_dir(path, True)
    require(identity(path) == owner, "临时服务已被替换，保留现场")
    contents = path / "Contents"
    require(set(path.iterdir()) <= {contents}, "临时服务出现其他文件，保留现场")
    if exists(contents):
        check_dir(contents, True)
        require(set(contents.iterdir()) <= {path / k for k in files}, "服务内容已变，保留现场")
        for k, data in files.items():
            f = path / k
            if exists(f):
                s = f.lstat()
                require(stat.S_ISREG(s.st_mode) and s.st_uid == UID and s.st_nlink == 1
                        and s.st_size == len(data) and f.read_bytes() == data, "临时文件有变化，保留现场")
        for k in files:
            (path / k).unlink(missing_ok=True)
        contents.rmdir()
    path.rmdir()


def rescan(path):
    # A bare pbs prints usage on some systems. Request an AppKit refresh and
    # check the actual registry independently. This is not proof of UI visibility.
    target = "FOUND" if exists(path) else "NOT_LISTED"
    with contextlib.suppress(OSError, subprocess.SubprocessError):
        run("/usr/bin/osascript", "-l", "JavaScript", "-e",
            'ObjC.import("AppKit");$.NSUpdateDynamicServices()', timeout=4)
    for attempt in range(6):
        if attempt:
            time.sleep(.15)
        try:
            observed = probe.cache_entry(run(PBS, "-dump", timeout=2), path)
        except (OSError, subprocess.SubprocessError):
            return "UNKNOWN"
        if observed == target:
            break
    return observed


class TemporaryMenu:
    def __init__(self, kit, services, templates, emit):
        self.kit, self.services, self.templates, self.emit = kit, services, templates, emit
        self.journal = kit / "pending.json"

    def paths(self, tag):
        require(re.fullmatch("[a-f0-9]{20}", tag), "服务标记异常")
        return self.kit / ("stage-" + tag), self.services / ("CCA-App-Manager-Q13-" + tag + ".workflow")

    def cleanup(self):
        if not exists(self.journal):
            return
        check_dir(self.kit, True)
        check_dir(self.services)
        st = self.journal.lstat()
        require(stat.S_ISREG(st.st_mode) and st.st_uid == UID and st.st_size < 512,
                "清理凭据异常")
        item = json.loads(self.journal.read_bytes())
        host = item["host"]
        stage, dest = self.paths(item["tag"])
        files = service_files(host, self.templates)
        require(identity(self.services) == item["parent"], "服务父目录已更换")
        installed = exists(dest)
        for location in (dest, stage):
            cleanup_tree(location, item["owner"], files)
        self.journal.unlink()
        self.emit("D1." + host + ".cleanup", "REMOVED" if installed else "NOT_PRESENT")
        if installed:
            self.emit("D1." + host + ".cache_after", rescan(dest))

    @contextlib.contextmanager
    def temporary(self, host):
        check_dir(self.services)
        check_dir(self.kit, True)
        require(not exists(self.journal), "请先复查上次的临时服务")
        require(not any(any(k in p.name.lower() for k in ("cca-app-manager", "cca-portal"))
                        for p in self.services.iterdir()), "已有同类服务，跳过临时登记")
        files = service_files(host, self.templates)
        tag = secrets.token_hex(10)
        stage, dest = self.paths(tag)
        stage.mkdir(mode=0o700)
        own = identity(stage)
        try:
            record = dict(host=host, tag=tag, owner=own, parent=identity(self.services))
            write_new(self.journal, json.dumps(record).encode())
            (stage / "Contents").mkdir(mode=0o700)
            for k, data in files.items():
                write_new(stage / k, data)
            check_dir(self.services)
            require(identity(self.services) == record["parent"], "服务父目录已更换")
            publish(stage, dest)
            parsed = run(PBS, "-read_bundle", str(dest))
            require(probe.pbs_entry(parsed, host), "系统服务解析未通过")
            self.emit("D1." + host + ".cache", rescan(dest))
            yield dest
        finally:
            if exists(self.journal):
                self.cleanup()
            elif exists(stage):
                cleanup_tree(stage, own, files)


def ask(message, choices="12"):
    foreground()
    print("\n" + message)
    while True:
        reply = input("  回车跳过，0 异常停止，q 结束 > ").strip().lower()
        if reply in ("q", "0"):
            raise Halt("主动结束" if reply == "q" else "人工报告异常")
        if not reply or (len(reply) == 1 and reply in choices):
            return reply
        print("请按上面提示输入一个选项，不需要输入账号或密码。")


class RebootRun:
    def __init__(self, emit, menu, trusted=None):
        self.log = emit
        self.menu = menu
        self.trusted = set(CLIENTS) if trusted is None else trusted
        self.blocked = False
        self.cold = "NOT_RUN"

    def baseline(self):
        snap = probe.snapshot(HOME)
        require(all(snap[k] != "unknown" for k in CORE), "部分配置路径不可观测，跳过预览")
        return snap

    def compare(self, name, before):
        delta = probe.changes(before, probe.snapshot(HOME))
        self.log(name + ".metadata", delta or "UNCHANGED")
        if CORE.intersection(delta):
            self.blocked = True
            print("观测到关键路径发生变化，停止后续链接操作。不会改回文件。")
        return not CORE.intersection(delta)

    def closed(self):
        if not state()["manager"]:
            return True
        answer = ask("工作台正在运行。仅在没有待处理工作时，切到「CCA-App-Manager」按 ⌘Q 正常退出。"
                     "\n不用退出三端客户端。确认工作台已退出后输入 1，不方便就回车。", "1")
        if not answer:
            return False
        for _ in range(12):
            if not state()["manager"]:
                return True
            time.sleep(.4)
        print("工作台仍在运行，跳过冷启。")
        return False

    def receive(self, host, label, via_menu=False):
        before = self.baseline()
        answer = ""
        bound = None
        try:
            s = verified()
            require(not s["manager"], "工作台已运行，不计冷启动")
            if via_menu:
                require(host in clients(s), "宿主未在运行")
            mark = time.time()
            self.log(label + ".start", "ZERO_PROCESS_MENU" if via_menu else "ZERO_PROCESS_DEFAULT")
            print("工作台当前已退出。只允许预览和取消，绝对不要点「确认切换」。", flush=True)
            if via_menu:
                print("现在在 " + NAMES[host] + " 的「服务」中点一次「CCA-App-Manager · 预览切回官方」。")
            else:
                run("/usr/bin/open", url(host))
                print("已请求一次 Codex 预览。不要再点链接。")
            for _ in range(24 if not via_menu else 4):
                bound = binding(state(), mark)
                if bound:
                    break
                time.sleep(.4)
            if not via_menu and not bound:
                print("暂未找到启动完成的工作台。若出现系统拦截请停止，不要放行。")
            steps = ("Codex 应自动出现官方订阅预览，只点「取消预览」。"
                     if host == "codex" else
                     "Claude 先点「预览变更」，出现官方订阅预览后点「取消预览」。"
                     "\n若网关受保护而无法预览，只点「取消请求」，选 3，不处理网关。")
            answer = ask(steps + "\n切回终端时请先保留工作台窗口。"
                         "\n1 只有一个正确窗口、一次预览，取消后没重现   2 没打开   3 受限且已取消", "123")
            self.log(label + ".operator", {"1": "SINGLE_CANCEL", "2": "NOT_OPENED",
                                           "3": "BLOCKED_CANCEL", "": "SKIP"}[answer])
            current = verified()
            bound = binding(current, mark, bound)
            if via_menu:
                require(clients(current).get(host) == clients(s).get(host), "菜单宿主已改变")
            self.log(label + ".process", "MATCH" if bound else "NOT_OBSERVED")
        finally:
            intact = self.compare(label, before)
        result = "OBSERVED" if answer == "1" and bound and intact else "INCOMPLETE"
        self.log(label, result)
        return result

    def direct(self):
        if not self.closed():
            self.log("A5", "SKIP_RUNNING")
            return
        self.cold = self.receive("codex", "A5")
        print("默认冷启记录完成。" if self.cold == "OBSERVED" else "默认冷启证据不完整，未计通过。")

    def menus(self):
        if not set(probe.HOSTS).issubset(self.trusted):
            self.log("D1", "HOST_UNVERIFIED")
            print("未核实两端原厂应用，自动跳过临时服务。")
            return
        consent = ask("可选 · 两端服务菜单。仅当 ChatGPT（Codex）和 Claude 已打开、都方便查看菜单时继续。"
                      "\n输入 1 同意逐个临时添加、测试并撤下 CCA-App-Manager 服务。不会修改快捷键。"
                      "\n请确保两端各有一个可见窗口。Claude 仅在后台时，选「文件 → 新建窗口」（File → New Window）。不登录、不发消息、不改设置。", "1")
        if not consent:
            self.log("D1", "SKIP")
            return
        if not all(k in clients(state()) for k in probe.HOSTS):
            print("两端尚未同时就绪，跳过服务菜单。")
            self.log("D1", "HOST_UNAVAILABLE")
            return
        for host, other in (("codex", "claude"), ("claude", "codex")):
            label = "D1." + host
            if self.blocked or not self.closed():
                self.log(label, "SKIP_RUNNING_OR_CHANGED")
                return
            s = verified()
            prior = clients(s)
            if not all(k in prior for k in probe.HOSTS):
                self.log(label, "HOST_UNAVAILABLE")
                return
            print("准备临时服务，请稍等。出现点击提示前只看菜单。", flush=True)
            visible = False
            with self.menu.temporary(host):
                visibility = ask("请看屏幕顶部应用名 → 服务。只看，不要点击服务。"
                                 "\n「CCA-App-Manager · 预览切回官方」应只出现在 " + NAMES[host] +
                                 "，不应出现在 " + NAMES[other] + "。"
                                 "\n1 只在指定端可见   2 没看到   3 另一端也有或显示错误。不要去设置里启用。", "123")
                self.log(label + ".visibility", {"1": "ONLY_TARGET", "2": "MISSING",
                                                 "3": "UNEXPECTED", "": "SKIP"}[visibility])
                visible = visibility == "1"
                if visible:
                    now = clients(state())
                    require(all(now.get(k) == prior[k] for k in probe.HOSTS), "宿主已重启")
                    answer = self.receive(host, label + ".cold", True)
                    if self.cold != "OBSERVED" and answer == "OBSERVED":
                        self.log("A5.alternate", "OBSERVED_VIA_" + host)
            print("已撤下本次临时服务。")
            if visible:
                gone = ask("关闭后重新展开 " + NAMES[host] + " 的「服务」菜单。"
                           "\n1 已消失   2 仍可见。无需退出客户端。")
                after = clients(state()).get(host)
                self.log(label + ".removal", probe.removal_outcome("1", True, gone))
                self.log(label + ".host_after", "MISSING" if not after else
                         "SAME_PROCESS" if after == prior[host] else "REOPENED")
                if gone != "1" or not after:
                    return
            if visibility == "3" or self.blocked:
                return

    def observe(self):
        print("\n最后只观察已有窗口。没安装的插件直接跳过，不用重新安装。"
              "\n若客户端尚未打开，可自行打开需要查看的客户端。登录页直接跳过，Claude 保持现有网关。")
        if ask("1 已准备好观察三端中目前可见的窗口，回车跳过全部观察。", "1") != "1":
            self.log("observe", "SKIP")
            return
        for host in CLIENTS:
            pid = clients(state()).get(host)
            title = NAMES[host]
            label = "host." + host
            if host not in self.trusted:
                self.log(label, "UNVERIFIED")
                continue
            if not pid:
                self.log(label, "NOT_RUNNING")
                continue
            extra = {"codex": "现有账号及旧会话列表正常",
                     "claude": "原有网关及原模式历史正常",
                     "ag": "现有账号及旧记录正常"}[host]
            seen = ask(title + " · 1 " + extra + "   2 登录页或受限   3 未见原记录。不要刷新登录。", "123")
            self.log(label + ".continuity", {"1": "VISIBLE", "2": "UNAVAILABLE",
                                             "3": "HISTORY_UNSEEN", "": "SKIP"}[seen])
            if seen != "1":
                continue
            locale = ask(title + " · 只看当前菜单、设置页和侧栏，不更改语言或打开私密内容。"
                         "\n1 主要界面中文正常   2 仍有英文或受限   3 文字异常。没用中文就回车。", "123")
            self.log(label + ".language", {"1": "VISIBLE", "2": "PARTIAL",
                                             "3": "ABNORMAL", "": "SKIP"}[locale])
            location = {"codex": "查看侧栏 CCA-App-Manager 和已有菜单的中文显示",
                        "claude": "查看已有的 CCA-App-Manager 插件、技能或 MCP 连接状态",
                        "ag": "查看「自定义 → 已安装」里的 CCA-App-Manager 详情"}[host]
            present = ask(title + " · " + location + "。\n1 已看到 CCA-App-Manager   2 未看到或未加载")
            self.log(label + ".plugin", {"1": "VISIBLE", "2": "UNSEEN", "": "SKIP"}[present])
            if present != "1":
                continue
            if ask("1 继续检查这个客户端已有的链接，回车跳过。"
                   "\n会用默认浏览器打开页面。只看页面标题，查完关掉这次新增的标签。", "1") != "1":
                self.log(label + ".destinations", "SKIP")
                continue
            for key, name in (("topup", "充值"), ("usage", "使用记录"), ("keys", "密钥")):
                value = ask(title + " · 在插件内点「" + name + "」。"
                            "\n1 正确且已登录   2 登录页或打不开   3 没有此按钮。只看标题，不操作账户。", "123")
                self.log(label + "." + key, {"1": "CORRECT", "2": "UNAVAILABLE",
                                             "3": "ABSENT", "": "SKIP"}[value])
            if host != "ag" and not self.blocked:
                self.local_actions(host)
            self.log(label + ".same_host", clients(state()).get(host) == pid)

    def local_actions(self, host):
        title = NAMES[host]
        if ask(title + " · 若插件还有工作台入口，输入 1 检查本机链接，回车全部跳过。", "1") != "1":
            return
        for key, name in (("account_status", "账户状态"), ("switch_official", "预览切回官方"),
                          ("switch_saved_provider", "预览已保存的 API 线路")):
            if self.blocked:
                break
            label = host + "." + key
            s = verified()
            require(len(s["manager"]) <= 1, "工作台进程不唯一")
            prior = s["manager"][0] if s["manager"] else None
            before = self.baseline()
            when = time.time()
            try:
                action = ("核对状态页选中了正确客户端，不展示余额。" if key == "account_status" else
                          "只取消，不确认切换。先出现请求时可点「预览变更」再取消，受限就「取消请求」。")
                answer = ask(title + " · 从插件点「" + name + "」。" + action +
                             "\n1 目标正确且只打开一次，已取消或仅查看   2 没打开   3 受限已取消。没有就回车。", "123")
                self.log(label + ".operator", {"1": "OBSERVED", "2": "NOT_OPENED",
                                                "3": "BLOCKED_CANCEL", "": "SKIP"}[answer])
                if answer in ("1", "3"):
                    current = verified()
                    match = binding(current, 0 if prior else when, prior)
                    self.log(label + ".target", "MATCH" if match else "MISSING")
            finally:
                self.compare(label, before)


def interrupt(sig, _frame):
    raise Halt("终端中断")


def validate_user(config, current):
    foreground()
    check_dir(KIT, True)
    require(config["uid"] == UID, "只能在准备时的本机账户运行")
    require(digest(EXE.read_bytes()) == SHA, "安装包已经变化，请勿按旧版验收")
    return config["boot"] != current


def prepare():
    verified()
    require(not exists(KIT) and HOME == Path.home(), "验收目录已存在或非本机主目录")
    check_dir(KIT.parent, True)
    template = SOURCE.parents[1] / "src-tauri/src/portal_package/mac_services"
    templates = {f: (template / f).read_bytes() for f in PINS}
    for host in probe.HOSTS:
        service_files(host, templates)
    # No login data is packaged. Keep only opaque file metadata comparisons.
    from io import BytesIO
    stream = BytesIO()
    stream.write(b"#!/usr/bin/python3 -IB\n")
    with zipfile.ZipFile(stream, "w", compression=zipfile.ZIP_DEFLATED) as z:
        for src, dst in (("q13_reboot.py", "__main__.py"), ("launch_binding.py", "launch_binding.py"),
                         ("service_probe.py", "service_probe.py")):
            z.writestr(dst, (SOURCE / src).read_bytes())
        for k, v in templates.items():
            z.writestr(k, v)
        z.writestr("arm.json", json.dumps(dict(uid=UID, boot=boot(), stamps=stamps(), clients=inventory())))
    KIT.mkdir(mode=0o700)
    write_new(KIT / "go", stream.getvalue(), mode=0o700)
    print("已备好重启核对工具。")


def run_session(config, templates, package):
    foreground()
    check_dir(KIT, True)
    require(package == KIT / "go" and package.resolve() == package and
            package.stat().st_uid == UID and config["uid"] == UID, "验收工具路径或账户不匹配")
    for host in probe.HOSTS:
        service_files(host, templates)
    # The directory itself is the lock, so there is no lock file to clean.
    fd = os.open(KIT, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        raise Halt("另一轮验收正在进行")
    for sig in (signal.SIGINT, signal.SIGHUP, signal.SIGTERM):
        signal.signal(sig, interrupt)
    if exists(KIT / "pending.json"):
        print("先核对上次中断的临时服务。")
        TemporaryMenu(KIT, SERVICES, templates, lambda a, b: print(a, b)).cleanup()
    s = verified()
    restarted = validate_user(config, boot())
    print("修复版 10 签名、摘要和唯一协议处理器已匹配。")
    require(set(config["clients"]) == set(CLIENTS) and set(config["stamps"]) == CORE,
            "启动基线不完整")
    if not restarted:
        print("仍是准备时的系统会话。重启 Mac 后再运行同一条命令，当前没有打开工作台。")
        return
    require(sys.stdin.isatty() and sys.stdout.isatty(), "请在交互式终端运行")
    ident, signature = identity(package), digest(package.read_bytes())
    path = KIT / ("receipt-" + time.strftime("%Y%m%d-%H%M%S") + "-" + secrets.token_hex(4) + ".jsonl")
    initial = probe.snapshot(HOME)
    complete = False
    with path.open("x", encoding="utf-8") as receipt:
        def emit(key, value):
            receipt.write(json.dumps([int(time.time()), key, value], ensure_ascii=False) + "\n")
            receipt.flush()

        menu = TemporaryMenu(KIT, SERVICES, templates, emit)
        emit("START", {"build": SHA, "boot_changed": True, "handler": "MATCH",
                       "manager_before": len(s["manager"]), "running": sorted(clients(s))})
        observed = stamps()
        emit("ARM_TO_REBOOT_BEFORE_TEST", sorted(k for k, v in config["stamps"].items() if observed.get(k) != v))
        print("系统已重启。先只读核对三款客户端的签名和版本，请稍等。", flush=True)
        apps = inventory()
        emit("HOST_CHECKS", apps)
        emit("HOST_CHANGES", sorted(k for k, v in apps.items() if config["clients"].get(k) != v))
        trusted = {k for k, v in apps.items() if re.fullmatch(r"[0-9.]+", v)}
        session = RebootRun(emit, menu, trusted)
        print("原厂应用签名通过 %d/3。只做查看、预览、取消。不要确认切换、授权或登录。" % len(trusted))
        print("如有钥匙串、权限或安全提示，请取消并在这里输入 0。回车可跳过。")
        try:
            session.direct()
            if not session.blocked:
                try:
                    session.menus()
                except Halt as e:
                    if str(e) != "已有同类服务，跳过临时登记":
                        raise
                    print(e)
                    emit("D1", "EXISTING_SERVICE")
            if not session.blocked:
                session.observe()
            complete = not session.blocked
        finally:
            for sig in (signal.SIGINT, signal.SIGHUP, signal.SIGTERM):
                signal.signal(sig, signal.SIG_IGN)
            menu.cleanup()
            emit("FINAL_METADATA", probe.changes(initial, probe.snapshot(HOME)) or "UNCHANGED")
            emit("MENUS", "NO_OWNED_MENU_LEFT")
            emit("END", "FINISHED" if complete else "STOPPED")
            os.fsync(receipt.fileno())
    print("本轮结束，已核对临时服务清理。只需回复「跑完了」，不用截图。")
    print("如果仍有本次打开的工作台，请自行正常退出。不要退出原有客户端。")
    if complete and session.cold == "OBSERVED":
        if identity(package) == ident and digest(package.read_bytes()) == signature:
            package.unlink()
    else:
        print("默认冷启未完整记录，命令保留以便复查。")


def main():
    os.umask(0o077)
    if sys.argv[1:] == ["--prepare"] and Path(__file__).name == "q13_reboot.py":
        prepare()
        return
    require(len(sys.argv) == 1, "请直接运行验收命令")
    package = Path(sys.argv[0]).absolute()
    with zipfile.ZipFile(package) as archive:
        config = json.loads(archive.read("arm.json"))
        templates = {k: archive.read(k) for k in PINS}
    run_session(config, templates, package)


if __name__ == "__main__":
    try:
        main()
    except (Halt, BindingError) as exc:
        print("验收已停止。", str(exc))
        if exists(KIT / "pending.json"):
            print("临时服务待核对。请保留现场，不要自行删文件。")
        sys.exit(1)
    except (KeyboardInterrupt, EOFError, Exception) as exc:
        print("验收未完整结束。", type(exc).__name__, "请保留回执，不要继续点链接。")
        if exists(KIT / "pending.json"):
            print("临时服务待核对，可用同一条命令恢复清理。")
        sys.exit(1)
