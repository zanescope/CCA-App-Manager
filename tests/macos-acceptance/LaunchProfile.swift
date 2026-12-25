// SPDX-License-Identifier: AGPL-3.0-only
import Darwin
import Foundation

// Check the same canonical POSIX names that the runner gave the child.
// Foundation's URL.resolvingSymlinksInPath() may shorten /private/tmp to /tmp.
enum LaunchProfile {
    static func isCanonical(_ path: String) -> Bool {
        guard !path.utf8.contains(0), let resolved = realpath(path, nil) else { return false }
        defer { free(resolved) }
        return String(cString: resolved).utf8.elementsEqual(path.utf8)
    }

    static func accepts(_ env: [String: String], folder: String, uid: uid_t) -> Bool {
        guard folder.range(of: "^[A-Za-z0-9]+-[A-F0-9]{12}\\z", options: .regularExpression) != nil,
              let tmp = env["TMPDIR"], tmp.hasSuffix("/") else { return false }
        let root = String(tmp.dropLast())
        let parts = folder.split(separator: "-")
        let start = "/private/tmp/" + parts[0].lowercased() + "-" + String(parts[1]) + "-"
        guard root.hasPrefix(start),
              root.dropFirst(start.count).range(of: "^[a-zA-Z0-9_]{8}\\z", options: .regularExpression) != nil
        else { return false }
        let home = root + "/profile"
        guard env["HOME"] == home, env["CFFIXED_USER_HOME"] == home,
              env["CODEX_HOME"] == home + "/.codex", env["CLAUDE_CONFIG_DIR"] == home + "/.claude"
        else { return false }
        for path in [root, home, home + "/.codex", home + "/.claude"] {
            var data = stat()
            guard isCanonical(path), lstat(path, &data) == 0, data.st_uid == uid,
                  data.st_mode & S_IFMT == S_IFDIR, data.st_mode & 0o777 == 0o700
            else { return false }
        }
        return true
    }
}
