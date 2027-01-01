//! What other apps hand to Servo: a folder from the Finder, or text that is selected.

use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject},
    sel,
};
use objc2_app_kit::{
    NSApplication, NSPasteboard, NSRunningApplication, NSWorkspace,
    NSWorkspaceDidActivateApplicationNotification,
};
use objc2_foundation::{NSNotification, NSString};
use std::{
    cell::{Cell, OnceCell, RefCell},
    time::{Duration, Instant},
};

/// Hears of what is on the pasteboard, which is only there until it returns.
pub type Took = Box<dyn Fn(&NSPasteboard)>;

struct Heard {
    folder: Took,
    text: Took,
    /// The app that was in front last, other than this one.
    other: RefCell<Option<Retained<NSRunningApplication>>>,
    /// When this one came to the front, while it is there.
    since: Cell<Option<Instant>>,
}

thread_local! {
    // macOS keeps no hold of the one that it calls.
    static SERVICES: OnceCell<Retained<Services>> = const { OnceCell::new() };
    /// The app that was in front when this one started.
    static BEFORE: RefCell<Option<Retained<NSRunningApplication>>> = const { RefCell::new(None) };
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

        #[unsafe(method(servoFront:))]
        fn front(&self, _: &NSNotification) {
            self.looks();
        }
    }
);

impl Services {
    fn looks(&self) {
        let Some(front) = NSWorkspace::sharedWorkspace().frontmostApplication() else {
            return;
        };
        let it = self.ivars();
        if front == NSRunningApplication::currentApplication() {
            it.since
                .set(it.since.get().or_else(|| Some(Instant::now())));
        } else {
            it.since.set(None);
            *it.other.borrow_mut() = Some(front);
        }
    }
}

/// The app that a service was just chosen in. macOS brings the one that serves to the front, so it need not be there any
/// more. `None` when this app itself was in front for longer than that takes.
pub fn other(_: MainThreadMarker) -> Option<Retained<NSRunningApplication>> {
    SERVICES.with(|it| {
        let it = it.get()?;
        it.looks();
        let it = it.ivars();
        let is_new = |since: Instant| since.elapsed() < Duration::from_secs(2);
        it.since
            .get()
            .is_none_or(is_new)
            .then(|| it.other.borrow().clone())?
    })
}

/// Remember the app in front, in which a service may have been chosen that starts this one.
pub fn begins(_: MainThreadMarker) {
    let front = NSWorkspace::sharedWorkspace().frontmostApplication();
    BEFORE.set(front.filter(|it| *it != NSRunningApplication::currentApplication()));
}

/// Hear what other apps hand over, from now on. macOS holds back what came while the app started.
pub fn serve(main: MainThreadMarker, folder: Took, text: Took) {
    let it = Services::alloc().set_ivars(Heard {
        folder,
        text,
        other: RefCell::new(BEFORE.take()),
        since: Cell::default(),
    });
    // SAFETY: `init` of NSObject takes nothing and answers the object.
    let it: Retained<Services> = unsafe { msg_send![super(it), init] };
    it.looks();
    SERVICES.with(|kept| {
        let it: &AnyObject = kept.get_or_init(|| it);
        // SAFETY: it has the method, which takes a notification, and lives as long as the app does.
        unsafe {
            NSWorkspace::sharedWorkspace()
                .notificationCenter()
                .addObserver_selector_name_object(
                    it,
                    sel!(servoFront:),
                    Some(NSWorkspaceDidActivateApplicationNotification),
                    None,
                );
        }
        // SAFETY: it has the methods that the app's Info.plist names, with the signature of a service.
        unsafe { NSApplication::sharedApplication(main).setServicesProvider(Some(it)) };
    });
}
