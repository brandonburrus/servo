//! What other apps hand to Servo: a folder from the Finder, or text that is selected.

use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject},
};
use objc2_app_kit::{NSApplication, NSPasteboard};
use objc2_foundation::NSString;
use std::cell::OnceCell;

/// Hears of what is on the pasteboard, which is only there until it returns.
pub type Took = Box<dyn Fn(&NSPasteboard)>;

struct Heard {
    folder: Took,
    text: Took,
}

thread_local! {
    // macOS keeps no hold of the one that it calls.
    static SERVICES: OnceCell<Retained<Services>> = const { OnceCell::new() };
}

define_class!(
    // SAFETY: NSObject may be subclassed, and this class has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "ServoServices"]
    #[ivars = Heard]
    struct Services;

    // The names are those of `NSMessage` in the app's Info.plist.
    impl Services {
        #[unsafe(method(servoFolder:userData:error:))]
        fn folder(&self, from: &NSPasteboard, _: Option<&NSString>, _: *mut *mut NSString) {
            (self.ivars().folder)(from);
        }

        #[unsafe(method(servoText:userData:error:))]
        fn text(&self, from: &NSPasteboard, _: Option<&NSString>, _: *mut *mut NSString) {
            (self.ivars().text)(from);
        }
    }
);

/// Hear what other apps hand over, from now on. macOS holds back what came while the app started.
pub fn serve(main: MainThreadMarker, folder: Took, text: Took) {
    let it = Services::alloc().set_ivars(Heard { folder, text });
    // SAFETY: `init` of NSObject takes nothing and answers the object.
    let it: Retained<Services> = unsafe { msg_send![super(it), init] };
    SERVICES.with(|kept| {
        let it: &AnyObject = kept.get_or_init(|| it);
        // SAFETY: it has the methods that the app's Info.plist names, with the signature of a service.
        unsafe { NSApplication::sharedApplication(main).setServicesProvider(Some(it)) };
    });
}
