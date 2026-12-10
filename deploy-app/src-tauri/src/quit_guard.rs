//! Ask before quitting mid-deploy, whichever way the quit comes in. Also
//! hooks "Bishop became active" (for opening a clicked notification's
//! subject; see `commands::monitor::on_app_activated`).
//!
//! On macOS, ⌘Q, the app menu's Quit item, the Dock's Quit, AppleScript's
//! `quit` and logging out all go through `-[NSApplication terminate:]`.
//! tao's app delegate doesn't implement `applicationShouldTerminate:`, so
//! those quits skip `RunEvent::ExitRequested` (where Bishop asks) and go
//! straight to exiting, which stops any running deploy halfway.
//!
//! This adds `applicationShouldTerminate:` to that delegate: while scripts are
//! running it cancels the quit and shows the same "Quit anyway?" dialog as
//! every other way out; choosing Quit there exits for real.

#[cfg(target_os = "macos")]
mod imp {
    use objc2::ffi::{class_addMethod, object_getClass};
    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2::{class, msg_send, sel};
    use std::sync::OnceLock;
    use tauri::AppHandle;

    static APP: OnceLock<AppHandle> = OnceLock::new();

    /// NSApplicationTerminateReply
    const TERMINATE_CANCEL: usize = 0;
    const TERMINATE_NOW: usize = 1;

    extern "C-unwind" fn did_become_active(_this: *mut AnyObject, _sel: Sel, _note: *mut AnyObject) {
        if let Some(app) = APP.get() {
            crate::commands::monitor::on_app_activated(app);
        }
    }

    extern "C-unwind" fn should_terminate(_this: *mut AnyObject, _sel: Sel, _sender: *mut AnyObject) -> usize {
        match APP.get() {
            Some(app) if crate::confirm_exit(app, None) => TERMINATE_CANCEL,
            _ => TERMINATE_NOW,
        }
    }

    /// Call once, on the main thread, after the app has finished launching
    /// (Tauri's `setup` hook), when the app delegate exists.
    pub fn install(app: &AppHandle) {
        if APP.set(app.clone()).is_err() {
            return; // already installed
        }
        unsafe {
            let ns_app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            if ns_app.is_null() {
                tracing::warn!("quit guard: no NSApplication");
                return;
            }
            let delegate: *mut AnyObject = msg_send![ns_app, delegate];
            if delegate.is_null() {
                tracing::warn!("quit guard: no app delegate");
                return;
            }
            let cls = object_getClass(delegate) as *mut AnyClass;
            let imp: Imp = std::mem::transmute(
                should_terminate as extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize,
            );
            // Q = NSUInteger return, @ self, : _cmd, @ sender.
            let added = class_addMethod(cls, sel!(applicationShouldTerminate:), imp, c"Q@:@".as_ptr());
            if added.as_bool() {
                tracing::info!("quit guard installed");
            } else {
                tracing::warn!("quit guard: the app delegate already answers applicationShouldTerminate:");
            }
            // Also hear when Bishop comes to the front (e.g. a notification
            // was clicked): v = void return, @ self, : _cmd, @ notification.
            let imp: Imp = std::mem::transmute(
                did_become_active as extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject),
            );
            if !class_addMethod(cls, sel!(applicationDidBecomeActive:), imp, c"v@:@".as_ptr()).as_bool() {
                tracing::warn!("app delegate already answers applicationDidBecomeActive:");
                return;
            }
            // NSApplication subscribes its delegate to notifications only for
            // the methods it had when it became the delegate, so subscribe
            // the new one explicitly.
            let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
            let name: *mut AnyObject = msg_send![class!(NSString), stringWithUTF8String: c"NSApplicationDidBecomeActiveNotification".as_ptr()];
            if center.is_null() || name.is_null() {
                tracing::warn!("couldn't subscribe to app activation");
                return;
            }
            let none: *mut AnyObject = std::ptr::null_mut();
            let _: () = msg_send![center, addObserver: delegate, selector: sel!(applicationDidBecomeActive:), name: name, object: none];
        }
    }
}

#[cfg(target_os = "macos")]
pub use imp::install;

/// Other platforms send every quit through `RunEvent::ExitRequested` already.
#[cfg(not(target_os = "macos"))]
pub fn install(_app: &tauri::AppHandle) {}
