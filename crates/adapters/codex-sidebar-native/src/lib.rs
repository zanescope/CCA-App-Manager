//! Node-API adapter for the pinned x64 Windows host. Its Node exports are
//! provided by chrome.dll, which is already loaded by Codex Desktop.
//! SPDX-License-Identifier: AGPL-3.0-only

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc", not(test)))]
mod windows;
