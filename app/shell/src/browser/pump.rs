//! Tauri runs the app's event loop, so Chromium asks to be called. The main queue does that, also while a
//! window is dragged.

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::autoreleasepool;
use std::{cell::Cell, time::Duration};

/// Chromium is called at least this often, as in its own example.
const LONGEST: Duration = Duration::from_millis(1000 / 30);

thread_local! {
    /// Only the call that was asked for last is made.
    static TURN: Cell<u64> = const { Cell::new(0) };
    static IS_BUSY: Cell<bool> = const { Cell::new(false) };
    static IS_WANTED: Cell<bool> = const { Cell::new(false) };
    static IS_OVER: Cell<bool> = const { Cell::new(false) };
}

/// Call Chromium in `delay` milliseconds, from any thread.
pub fn schedule(delay: i64) {
    DispatchQueue::main().exec_async(move || {
        if delay <= 0 {
            work();
        } else {
            wait(Duration::from_millis(delay.unsigned_abs()).min(LONGEST));
        }
    });
}

fn wait(delay: Duration) {
    let turn = TURN.get() + 1;
    TURN.set(turn);
    let work = move || {
        if TURN.get() == turn {
            work();
        }
    };
    if let Ok(at) = DispatchTime::try_from(delay) {
        let _ = DispatchQueue::main().after(at, work);
    }
}

fn work() {
    if IS_OVER.get() {
        return;
    }
    if IS_BUSY.replace(true) {
        IS_WANTED.set(true);
        return;
    }
    IS_WANTED.set(false);
    // What Chromium lets go of has to go now, and not after Chromium itself has ended.
    autoreleasepool(|_| cef::do_message_loop_work());
    IS_BUSY.set(false);
    if IS_WANTED.get() {
        schedule(0);
    } else {
        wait(LONGEST);
    }
}

pub fn stop() {
    IS_OVER.set(true);
}
