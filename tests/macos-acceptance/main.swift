// SPDX-License-Identifier: AGPL-3.0-only
// Compile with a local TestKit enum pinning the non-admin account, helper, target bundle and preview URL.
import AppKit
import Darwin
import Foundation

let args = CommandLine.arguments
func reply(_ obj: Any, _ code: Int32 = 0) -> Never {
    if let data = try? JSONSerialization.data(withJSONObject: obj) { FileHandle.standardOutput.write(data) }
    exit(code)
}
func fail(_ code: String, _ rc: Int32 = 64) -> Never { reply(["error": code], rc) }
func consoleUser() -> Bool {
    var s = stat()
    return getuid() == TestKit.uid && geteuid() == TestKit.uid &&
        stat("/dev/console", &s) == 0 && s.st_uid == TestKit.uid
}
guard args.count >= 2 else {fail("COMMAND")}
let env = ProcessInfo.processInfo.environment
let mode = args[1]
// This is the same executable and profile check, without any Launch Services operation.
if mode == "check-profile" && args.count == 3 {
    guard LaunchProfile.accepts(env, folder: args[2], uid: getuid()) else {fail("PROFILE")}
    reply(["profile": true])
}
guard consoleUser(), args.first == TestKit.path else { fail("ACCOUNT") }
let workspace = NSWorkspace.shared
let apps = workspace.runningApplications.filter {
    !$0.isTerminated && ($0.bundleIdentifier == TestKit.id || $0.executableURL?.lastPathComponent == TestKit.executable)
}
func details(_ app: NSRunningApplication) -> [String: Any] {
    let exe = app.executableURL?.path ?? ""
    var src = "", fs = statfs()
    if !exe.isEmpty && statfs(exe, &fs) == 0 {
        src = withUnsafeBytes(of:fs.f_mntfromname) { String(decoding:$0.prefix { $0 != 0 }, as:UTF8.self) }
    }
    return ["pid": Int(app.processIdentifier), "app": app.bundleURL?.path ?? "", "exe": exe,
            "id": app.bundleIdentifier ?? "", "ready": app.isFinishedLaunching, "hidden":app.isHidden,
            "src": src, "started": app.launchDate?.timeIntervalSince1970 ?? 0.0]
}
if mode == "probe" { reply(apps.map { details($0) }) }
guard args.count >= 3 else { fail("ARGS") }
let target = URL(fileURLWithPath: args[2], isDirectory: true)
let folder = target.deletingLastPathComponent().lastPathComponent
guard folder.hasPrefix(TestKit.prefix + "-"),
      args[2] == TestKit.parent + "/" + folder + "/" + TestKit.app,
      LaunchProfile.isCanonical(args[2]),
      Bundle(url: target)?.bundleIdentifier == TestKit.id else {fail("TARGET", 65)}
guard LaunchProfile.accepts(env, folder: folder, uid: TestKit.uid) else {fail("PROFILE")}
if mode == "preflight" { reply(["profile":true, "empty":apps.isEmpty]) }
if mode == "handler" {
    let path = workspace.urlForApplication(toOpen: TestKit.link)?.path ?? ""
    reply(["ours":path == target.path, "found": !path.isEmpty])
}
let cfg = NSWorkspace.OpenConfiguration()
cfg.allowsRunningApplicationSubstitution = false
cfg.addsToRecentItems = false
cfg.createsNewApplicationInstance = false
cfg.activates = TestKit.activate
cfg.environment = env
func done(_ app: NSRunningApplication?, _ error: Error?) {
    reply(["pid": Int(app?.processIdentifier ?? 0), "status": (error as NSError?)?.code ?? 0])
}
guard consoleUser() else { fail("SESSION") }
if mode == "cold" && apps.isEmpty {
    workspace.open([TestKit.link], withApplicationAt:target, configuration:cfg, completionHandler:done)
} else if mode == "open" && apps.isEmpty {
    workspace.openApplication(at:target, configuration:cfg, completionHandler:done)
} else if args.count == 6, apps.count == 1, let current = apps.first,
          current.bundleIdentifier == TestKit.id, current.isFinishedLaunching,
          String(current.processIdentifier) == args[3], current.executableURL?.path == args[4],
          let start = Double(args[5]), start > 0,
          abs((current.launchDate?.timeIntervalSince1970 ?? 0) - start) < 0.001 {
    if mode == "quit" { reply(["requested": current.terminate()]) }
    guard mode == "preview" else { fail("MODE") }
    workspace.open([TestKit.link], withApplicationAt:target, configuration:cfg, completionHandler:done)
} else { fail("BINDING", 66) }
RunLoop.main.run(until: Date().addingTimeInterval(440))
fail("TIMEOUT", 75)
