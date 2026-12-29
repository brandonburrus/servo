//! Chromium needs the app object to say whether it is handling an event. Tauri's has no such
//! method, so this one is made first: `sharedApplication` answers with the object that is there,
//! whichever class asks.

use std::cell::Cell;

use cef::application_mac::{CefAppProtocol, CrAppControlProtocol, CrAppProtocol};
use objc2::{ClassType, DefinedClass, define_class, msg_send, rc::Retained, runtime::Bool};
use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType};

#[derive(Default)]
pub struct Handling(Cell<Bool>);

define_class!(
    #[unsafe(super(NSApplication))]
    #[name = "TryApplication"]
    #[ivars = Handling]
    pub struct TryApplication;

    impl TryApplication {
        #[unsafe(method(sendEvent:))]
        unsafe fn send_event(&self, event: &NSEvent) {
            let before = self.ivars().0.replace(Bool::YES);
            let kind = event.r#type();
            if matches!(kind, NSEventType::LeftMouseDown | NSEventType::KeyDown) {
                // Only the owner's input comes this way. What CDP sends does not.
                crate::say(serde_json::json!({ "event": "owner", "kind": kind.0 }));
            }
            // As Tauri's own class does: AppKit keeps the key-up of a shortcut to itself.
            if kind == NSEventType::KeyUp
                && event.modifierFlags().contains(NSEventModifierFlags::Command)
                && let Some(window) = self.keyWindow()
            {
                window.sendEvent(event);
            } else {
                let _: () = unsafe { msg_send![super(self), sendEvent: event] };
            }
            self.ivars().0.set(before);
        }
    }

    unsafe impl CrAppProtocol for TryApplication {
        #[unsafe(method(isHandlingSendEvent))]
        unsafe fn is_handling_send_event(&self) -> Bool {
            self.ivars().0.get()
        }
    }

    unsafe impl CrAppControlProtocol for TryApplication {
        #[unsafe(method(setHandlingSendEvent:))]
        unsafe fn set_handling_send_event(&self, handling: Bool) {
            self.ivars().0.set(handling);
        }
    }

    unsafe impl CefAppProtocol for TryApplication {}
);

/// Has to run before anything asks for the app object.
pub fn set_up() {
    let app: Retained<NSApplication> =
        unsafe { msg_send![TryApplication::class(), sharedApplication] };
    let name = app.class().name().to_string_lossy().into_owned();
    crate::say(serde_json::json!({ "event": "app", "class": name }));
}

pub fn class_now() -> String {
    let mtm = objc2::MainThreadMarker::new().expect("the main thread");
    NSApplication::sharedApplication(mtm).class().name().to_string_lossy().into_owned()
}
