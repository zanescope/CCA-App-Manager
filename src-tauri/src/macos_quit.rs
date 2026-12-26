//! Guard native application termination before AppKit starts tearing down windows.
// SPDX-License-Identifier: AGPL-3.0-only

use objc2::{
    ffi,
    runtime::{
        AnyClass, AnyObject, AnyProtocol, Bool, MethodImplementation, NSObjectProtocol, Sel,
    },
    sel, MainThreadMarker,
};
use objc2_app_kit::{NSApplication, NSApplicationTerminateReply as Reply};
use std::sync::OnceLock;
use tauri::AppHandle;

static APP: OnceLock<AppHandle> = OnceLock::new();

extern "C-unwind" fn should_terminate(_: *mut AnyObject, _: Sel, _: *mut NSApplication) -> Reply {
    // No unwind across AppKit. An unexpected failure must not interrupt a commit.
    let blocked = std::panic::catch_unwind(|| APP.get().is_some_and(crate::block_application_exit))
        .unwrap_or(true);
    if blocked {
        Reply::TerminateCancel
    } else {
        Reply::TerminateNow
    }
}

// Tao 0.37.3 only implements applicationWillTerminate:, too late to veto Cmd-Q.
// Keep Tao's delegate (including openURLs:) and only add the missing optional method.
// The application and its event loop are process singletons.
pub fn install(app: &AppHandle) -> Result<(), &'static str> {
    let mtm = MainThreadMarker::new().ok_or("AppKit requires the main thread")?;
    let ns = NSApplication::sharedApplication(mtm);
    let delegate = ns.delegate().ok_or("missing app delegate")?;
    let class = AnyClass::get(c"TaoAppDelegateParent").ok_or("unexpected Tao version")?;
    let selector = sel!(applicationShouldTerminate:);
    if !delegate.isMemberOfClass(class) || delegate.respondsToSelector(selector) {
        return Err("unexpected native termination handler");
    }
    let protocol = AnyProtocol::get(c"NSApplicationDelegate").ok_or("missing delegate protocol")?;
    // SAFETY: Read the optional instance method signature from AppKit. Both
    // protocol and selector are registered and remain live for the process.
    let method =
        unsafe { ffi::protocol_getMethodDescription(protocol, selector, Bool::NO, Bool::YES) };
    if method.name != Some(selector) || method.types.is_null() {
        return Err("no applicationShouldTerminate: signature");
    }
    let callback: extern "C-unwind" fn(*mut AnyObject, Sel, *mut NSApplication) -> Reply =
        should_terminate;
    // SAFETY: Same ABI as NSApplicationDelegate.applicationShouldTerminate:.
    // We only extend this process's concrete Tao delegate, never replace a method.
    let installed = unsafe {
        ffi::class_addMethod(
            std::ptr::from_ref(class).cast_mut(),
            selector,
            callback.__imp(),
            method.types,
        )
    };
    if !installed.as_bool() {
        return Err("failed to register native termination guard");
    }
    APP.set(app.clone())
        .map_err(|_| "termination guard already installed")
}
