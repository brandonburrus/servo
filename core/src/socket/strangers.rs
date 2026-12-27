//! Another user at the other end of a connection, for the tests that hold both ends to
//! refusing one, since a test cannot be two users. Only a test build has it.

use std::cell::Cell;
use std::marker::PhantomData;

thread_local! {
    static EXPECTED: Cell<bool> = const { Cell::new(false) };
}

/// While this is held, whoever is at the other end of a socket is taken for another user on
/// this thread.
#[derive(Debug)]
pub struct Strangers(PhantomData<*const ()>);

impl Strangers {
    #[must_use]
    pub fn expected() -> Self {
        EXPECTED.set(true);
        Self(PhantomData)
    }
}

impl Drop for Strangers {
    fn drop(&mut self) {
        EXPECTED.set(false);
    }
}

pub(super) fn are_expected() -> bool {
    EXPECTED.get()
}
