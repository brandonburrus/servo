//! Chromium's work on the main thread, between AppKit's own. Chromium says when it wants to be called.

use block2::RcBlock;
use objc2_core_foundation::{
    CFAbsoluteTimeGetCurrent, CFRetained, CFRunLoop, CFRunLoopTimer, kCFRunLoopCommonModes,
};
use std::cell::{Cell, RefCell};

/// Chromium misses some of its own calls, so it is asked at least this often.
const AT_LEAST: f64 = 1.0 / 30.0;

thread_local! {
    static NEXT: RefCell<Option<CFRetained<CFRunLoopTimer>>> = const { RefCell::new(None) };
    static IS_WORKING: Cell<bool> = const { Cell::new(false) };
    static WAS_CALLED_AGAIN: Cell<bool> = const { Cell::new(false) };
    static HAS_ENDED: Cell<bool> = const { Cell::new(false) };
}

/// From any thread.
pub fn schedule(delay_ms: i64) {
    let Some(main) = CFRunLoop::main() else {
        return;
    };
    let block = RcBlock::new(move || set(delay_ms as f64 / 1000.0));
    // SAFETY: the mode is a string, and the block holds only a number.
    unsafe { main.perform_block(kCFRunLoopCommonModes.map(AsRef::as_ref), Some(&block)) };
    main.wake_up();
}

fn set(delay: f64) {
    if HAS_ENDED.get() {
        return;
    }
    if let Some(last) = NEXT.take() {
        last.invalidate();
    }
    // A timer, also for work that is due now: a menu that tracks the pointer runs its own loop inside
    // of this one, and only a new timer still fires there.
    let block = RcBlock::new(|_: *mut CFRunLoopTimer| work());
    let at = CFAbsoluteTimeGetCurrent() + delay.clamp(0.0, AT_LEAST);
    // SAFETY: the block lives as long as the timer, which copies it.
    let timer = unsafe { CFRunLoopTimer::with_handler(None, at, 0.0, 0, 0, Some(&block)) };
    if let (Some(main), Some(timer)) = (CFRunLoop::main(), &timer) {
        // SAFETY: a constant of the system.
        main.add_timer(Some(timer), unsafe { kCFRunLoopCommonModes });
    }
    NEXT.set(timer);
}

fn work() {
    if IS_WORKING.get() {
        WAS_CALLED_AGAIN.set(true);
        return;
    }
    NEXT.set(None);
    IS_WORKING.set(true);
    cef::do_message_loop_work();
    IS_WORKING.set(false);
    if WAS_CALLED_AGAIN.take() {
        set(0.0);
    } else if NEXT.with_borrow(Option::is_none) {
        set(AT_LEAST);
    }
}

pub fn end() {
    HAS_ENDED.set(true);
    if let Some(last) = NEXT.take() {
        last.invalidate();
    }
}
