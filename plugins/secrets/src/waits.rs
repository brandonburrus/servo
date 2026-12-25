//! The keychain operations under way, which block for as long as the keychain is locked.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long an operation blocks before it is taken to wait for the person. An unlocked
/// keychain answers well within it.
const LOCKED: Duration = Duration::from_secs(2);

/// When each operation under way began.
#[derive(Clone, Default)]
pub(crate) struct Waits(Arc<Mutex<Vec<Instant>>>);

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

    fn starts(&self) -> MutexGuard<'_, Vec<Instant>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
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
