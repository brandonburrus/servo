//! The keychain operations under way, which block for as long as the keychain is locked.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long an operation blocks before it is taken to wait for the person. An unlocked
/// keychain answers well within it.
const LOCKED: Duration = Duration::from_secs(2);

/// The operations of the stores that share it.
#[derive(Clone, Default)]
pub(crate) struct Waits(Arc<Inner>);

#[derive(Default)]
struct Inner {
    /// When each operation under way began.
    starts: Mutex<Vec<Instant>>,
    /// How many times over reads are given up now.
    given_up: AtomicUsize,
}

impl Waits {
    /// Count an operation until the guard is dropped.
    pub(crate) fn begin(&self) -> Waiting<'_> {
        self.begin_at(Instant::now())
    }

    pub(crate) fn begin_at(&self, start: Instant) -> Waiting<'_> {
        self.starts().push(start);
        Waiting { waits: self, start }
    }

    pub(crate) fn any(&self) -> bool {
        !self.starts().is_empty()
    }

    /// Whether one has blocked for so long that somebody has to unlock the keychain.
    pub(crate) fn locked(&self) -> bool {
        self.starts().iter().any(|start| start.elapsed() >= LOCKED)
    }

    /// Run `work`, and give up every read that waits meanwhile.
    pub(crate) fn give_up_during<T>(&self, work: impl FnOnce() -> T) -> T {
        let _given_up = GivenUp::of(&self.0.given_up);
        work()
    }

    /// Whether nobody needs what a read waits for any more.
    pub(crate) fn given_up(&self) -> bool {
        self.0.given_up.load(Ordering::SeqCst) > 0
    }

    fn starts(&self) -> MutexGuard<'_, Vec<Instant>> {
        self.0.starts.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Reads are given up until this is dropped, in a panic too.
struct GivenUp<'a>(&'a AtomicUsize);

impl<'a> GivenUp<'a> {
    fn of(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count)
    }
}

impl Drop for GivenUp<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Marks one operation as under way until dropped, including on an error, cancellation,
/// or panic.
pub(crate) struct Waiting<'a> {
    waits: &'a Waits,
    start: Instant,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let mut starts = self.waits.starts();
        if let Some(at) = starts.iter().position(|start| *start == self.start) {
            starts.swap_remove(at);
        }
    }
}
