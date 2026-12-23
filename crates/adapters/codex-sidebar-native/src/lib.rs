//! Node-API adapter shared by the x64 Windows desktop plugins.
//! SPDX-License-Identifier: AGPL-3.0-only

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc", not(test)))]
mod windows;

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
mod portal;
