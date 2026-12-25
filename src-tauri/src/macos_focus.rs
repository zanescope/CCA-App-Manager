//! Keep keyboard input in the main WKWebView when AppKit restores a window style.
// SPDX-License-Identifier: AGPL-3.0-only

use objc2_app_kit::{NSResponder, NSView};
use tauri::{Manager, Runtime, Window};

pub(crate) fn restore<R: Runtime>(window: &Window<R>) {
    if window.label() != "main" {
        return;
    }
    let Some(main) = window.get_webview_window("main") else {
        return;
    };
    let _ = main.with_webview(|platform| {
        // SAFETY: Tauri supplies the live WKWebView (an NSView subclass) on
        // AppKit's main thread. The borrow never escapes this callback.
        let Some(web) = (unsafe { platform.inner().cast::<NSView>().as_ref() }) else {
            return;
        };
        let Some(window) = web.window() else {
            return;
        };
        let (Some(root), Some(current)) = (window.contentView(), window.firstResponder()) else {
            return;
        };
        // Tao restores its host view after a style change. Leave other responders,
        // including text editors and sheets, alone. Never activate the window.
        if std::ptr::eq::<NSResponder>(&*current, &*root as &NSResponder)
            && web.isDescendantOf(&root)
        {
            window.makeFirstResponder(Some(web));
        }
    });
}
