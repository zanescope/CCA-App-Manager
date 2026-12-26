// SPDX-License-Identifier: AGPL-3.0-only
//! The packaging step changes external handlers, never the internal IPC event.
use std::sync::LazyLock;

pub(super) fn external_scheme() -> &'static str {
    static CONFIG: LazyLock<serde_json::Value> =
        LazyLock::new(|| serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap());
    let schemes = CONFIG["plugins"]["deep-link"]["desktop"]["schemes"]
        .as_array()
        .unwrap();
    #[cfg(target_os = "macos")]
    assert_eq!(schemes.len(), 1);
    schemes[0].as_str().unwrap()
}
