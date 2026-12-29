//! Chromium asks the application whether it is in the middle of an event. Tauri's application does not
//! know the question, so it is taught here.

use objc2::{
    MainThreadMarker, ffi, msg_send,
    runtime::{AnyClass, AnyObject, AnyProtocol, Bool, Imp, Sel},
    sel,
};
use objc2_app_kit::NSApplication;
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
};

static IS_SENDING: AtomicBool = AtomicBool::new(false);
type SendEvent = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);
static SEND_EVENT: OnceLock<SendEvent> = OnceLock::new();

extern "C-unwind" fn is_sending(_: *mut AnyObject, _: Sel) -> Bool {
    Bool::new(IS_SENDING.load(Ordering::Relaxed))
}

extern "C-unwind" fn set_sending(_: *mut AnyObject, _: Sel, is: Bool) {
    IS_SENDING.store(is.as_bool(), Ordering::Relaxed);
}

unsafe extern "C-unwind" fn send_event(own: *mut AnyObject, name: Sel, event: *mut AnyObject) {
    let was = IS_SENDING.swap(true, Ordering::Relaxed);
    if let Some(first) = SEND_EVENT.get() {
        // SAFETY: it is the method that this one took the place of, with the same arguments.
        unsafe { first(own, name, event) };
    }
    IS_SENDING.store(was, Ordering::Relaxed);
}

pub fn prepare(main: MainThreadMarker) {
    if SEND_EVENT.get().is_some() {
        return;
    }
    let app = NSApplication::sharedApplication(main);
    // SAFETY: the types of each method are the ones that Chromium's `CefAppProtocol` and AppKit's
    // `sendEvent:` declare, and nothing else changes this class.
    unsafe {
        let own: &AnyClass = msg_send![&*app, class];
        let class = std::ptr::from_ref(own).cast_mut();
        let sending: Imp = std::mem::transmute(is_sending as extern "C-unwind" fn(_, _) -> _);
        let set: Imp = std::mem::transmute(set_sending as extern "C-unwind" fn(_, _, _));
        let send: Imp = std::mem::transmute(send_event as SendEvent);
        ffi::class_addMethod(class, sel!(isHandlingSendEvent), sending, c"B@:".as_ptr());
        ffi::class_addMethod(class, sel!(setHandlingSendEvent:), set, c"v@:B".as_ptr());
        for name in [c"CrAppProtocol", c"CrAppControlProtocol", c"CefAppProtocol"] {
            if let Some(protocol) = AnyProtocol::get(name) {
                ffi::class_addProtocol(class, protocol);
            }
        }
        let method = ffi::class_getInstanceMethod(class, sel!(sendEvent:));
        if let Some(first) = ffi::method_getImplementation(method) {
            let _ = SEND_EVENT.set(std::mem::transmute::<Imp, SendEvent>(first));
            // Added when the class has none of its own, and replaced when it has.
            ffi::class_replaceMethod(class, sel!(sendEvent:), send, c"v@:@".as_ptr());
        }
    }
}
