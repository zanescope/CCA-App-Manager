//! Node-API adapter shared by the x64 and ARM64 Windows desktop plugins.
//! SPDX-License-Identifier: AGPL-3.0-only

#[cfg(all(
    windows,
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "msvc",
    not(test)
))]
mod windows;

#[cfg(all(
    windows,
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "msvc"
))]
mod portal;
