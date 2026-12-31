//! What macOS wants as an object of its own class: the app object as Chromium needs it, what the services of
//! other apps call, and where a file that is dragged out comes from.
//!
//! Chromium asks the app object whether it is handling an event, and Tauri's has no such method. So this
//! one is made first: `sharedApplication` answers with the object that is there, whichever class asks.
#![cfg(target_os = "macos")]

mod drag;
mod services;

pub use drag::drag;
pub use services::{Took, begins, other, serve};

use std::cell::Cell;

use cef::application_mac::{CefAppProtocol, CrAppControlProtocol, CrAppProtocol};
use objc2::{ClassType, MainThreadMarker, define_class, msg_send, rc::Retained, runtime::Bool};
use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType};

/// Hears of each event before the app does.
pub type Heard = fn(&NSEvent);

// There is one app object, on the main thread. AppKit makes it without a step that could fill in fields
// of its own, so what it knows is kept beside it.
thread_local! {
    static IS_HANDLING: Cell<bool> = const { Cell::new(false) };
    static HEARD: Cell<Option<Heard>> = const { Cell::new(None) };
}

define_class!(
    // SAFETY: NSApplication may be subclassed, and this class has no `Drop`.
    #[unsafe(super(NSApplication))]
    #[name = "ServoApplication"]
    struct ServoApplication;

    impl ServoApplication {
        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            let before = IS_HANDLING.replace(true);
            if let Some(heard) = HEARD.get() {
                heard(event);
            }
            // As Tauri's own class does: AppKit keeps the key-up of a shortcut to itself.
            if event.r#type() == NSEventType::KeyUp
                && event.modifierFlags().contains(NSEventModifierFlags::Command)
                && let Some(window) = self.keyWindow()
            {
                window.sendEvent(event);
            } else {
                // SAFETY: this is the method that is overridden here, with its own argument.
                let _: () = unsafe { msg_send![super(self), sendEvent: event] };
            }
            IS_HANDLING.set(before);
        }
    }

    // SAFETY: the method has the signature of the protocol.
    unsafe impl CrAppProtocol for ServoApplication {
        #[unsafe(method(isHandlingSendEvent))]
        unsafe fn is_handling_send_event(&self) -> Bool {
            Bool::new(IS_HANDLING.get())
        }
    }

    // SAFETY: the method has the signature of the protocol.
    unsafe impl CrAppControlProtocol for ServoApplication {
        #[unsafe(method(setHandlingSendEvent:))]
        unsafe fn set_handling_send_event(&self, is_handling: Bool) {
            IS_HANDLING.set(is_handling.as_bool());
        }
    }

    // SAFETY: the protocol has no methods of its own.
    unsafe impl CefAppProtocol for ServoApplication {}
);

/// Make the app object. It has to be the first thing that `main` does, on the main thread.
///
/// # Panics
///
/// When it is not on the main thread, or when there is an app object already.
pub fn set_up(heard: Heard) {
    assert!(MainThreadMarker::new().is_some(), "not the main thread");
    // SAFETY: `sharedApplication` takes nothing and answers the app object, on the main thread.
    let app: Retained<NSApplication> =
        unsafe { msg_send![ServoApplication::class(), sharedApplication] };
    let is_ours = app.downcast::<ServoApplication>().is_ok();
    assert!(is_ours, "there is an app object already");
    HEARD.set(Some(heard));
}
