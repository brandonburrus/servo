//! Tauri runs the app's event loop, so Chromium asks to be called. A timer in every mode of the
//! loop does that, also while a menu is open or a window is dragged.

use std::{cell::{Cell, RefCell}, sync::OnceLock};

use objc2::{AnyThread, define_class, msg_send, rc::Retained, sel};
use objc2_app_kit::NSEventTrackingRunLoopMode;
use objc2_foundation::{
    NSNumber, NSObject, NSObjectNSThreadPerformAdditions, NSRunLoop, NSRunLoopCommonModes, NSTimer,
};

/// Chromium is called at least this often, as in its own example.
const LONGEST: i64 = 1000 / 30;

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "TryPump"]
    struct Target;

    impl Target {
        #[unsafe(method(schedule:))]
        fn schedule(&self, delay: &NSNumber) {
            set(delay.as_i64());
        }
        #[unsafe(method(fire:))]
        fn fire(&self, _: &NSTimer) {
            work();
        }
    }
);

struct Shared(Retained<Target>);
// It has no state, and its methods run on the main thread.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}
static TARGET: OnceLock<Shared> = OnceLock::new();

thread_local! {
    static TIMER: RefCell<Option<Retained<NSTimer>>> = const { RefCell::new(None) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static AGAIN: Cell<bool> = const { Cell::new(false) };
    static OVER: Cell<bool> = const { Cell::new(false) };
}

fn target() -> &'static Target {
    &TARGET.get_or_init(|| Shared(unsafe { msg_send![Target::alloc(), init] })).0
}

/// From any thread.
pub fn schedule(delay: i64) {
    let delay = NSNumber::new_i64(delay);
    unsafe {
        target().performSelectorOnMainThread_withObject_waitUntilDone(
            sel!(schedule:), Some(&delay), false,
        );
    }
}

fn set(delay: i64) {
    if delay <= 0 {
        return work();
    }
    let timer = unsafe {
        NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
            delay.min(LONGEST) as f64 / 1000.0, target(), sel!(fire:), None, false,
        )
    };
    let run_loop = NSRunLoop::currentRunLoop();
    unsafe {
        run_loop.addTimer_forMode(&timer, NSRunLoopCommonModes);
        run_loop.addTimer_forMode(&timer, NSEventTrackingRunLoopMode);
    }
    if let Some(old) = TIMER.replace(Some(timer)) {
        old.invalidate();
    }
}

fn work() {
    if OVER.get() {
        return;
    }
    if BUSY.replace(true) {
        AGAIN.set(true);
        return;
    }
    AGAIN.set(false);
    cef::do_message_loop_work();
    BUSY.set(false);
    if AGAIN.get() { schedule(0) } else { set(LONGEST) }
}

pub fn stop() {
    OVER.set(true);
    if let Some(timer) = TIMER.take() {
        timer.invalidate();
    }
}
