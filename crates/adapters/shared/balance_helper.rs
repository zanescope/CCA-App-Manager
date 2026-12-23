// SPDX-License-Identifier: AGPL-3.0-only
//! Match the Windows plugin module and SHA-256 pin used by the
//! three main-process balance readers, even when planning an ASAR on Unix.

pub(super) fn valid(exe: &str, digest: &str) -> bool {
    let [drive, b':', b'/' | b'\\', ..] = exe.as_bytes() else {
        return false;
    };
    if !drive.is_ascii_alphabetic() || exe.chars().any(char::is_control) {
        return false;
    }
    let tail = &exe[3..];
    !tail.contains([':', '"', '<', '>', '|', '?', '*'])
        && tail
            .split(['/', '\\'])
            .all(|part| !part.is_empty() && !part.ends_with([' ', '.']))
        && tail
            .rsplit(['/', '\\'])
            .next()
            .is_some_and(|name| name == format!("portal-{digest}.node"))
        && digest.len() == 64
        && digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
