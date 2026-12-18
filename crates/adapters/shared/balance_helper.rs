// SPDX-License-Identifier: AGPL-3.0-only
//! Match the Windows executable and lowercase SHA-256 contract used by the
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
            .is_some_and(|name| name.len() > 4 && name.to_ascii_lowercase().ends_with(".exe"))
        && digest.len() == 64
        && digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
