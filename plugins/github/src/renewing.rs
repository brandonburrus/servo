//! Renewing the sign-in on a thread of its own, which the end of a runtime does not cut off.

use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

/// How many go on now.
static GOING: Mutex<usize> = Mutex::new(0);
static ENDED: Condvar = Condvar::new();

/// One that goes on, until it is dropped.
struct One;

impl One {
    fn begin() -> Self {
        *GOING.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        Self
    }
}

impl Drop for One {
    fn drop(&mut self) {
        *GOING.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        ENDED.notify_all();
    }
}

/// Wait until no sign-in is being renewed, for `limit` at most. The end of a process cuts the
/// renewal off, and a new sign-in that GitHub just gave is lost with it.
pub fn settle(limit: Duration) {
    let going = GOING.lock().unwrap_or_else(PoisonError::into_inner);
    drop(ENDED.wait_timeout_while(going, limit, |going| *going > 0));
}

/// Do `work` to its end, also when nobody waits for it any more.
pub(crate) async fn beside<T: Send + 'static>(
    work: impl Future<Output = T> + Send + 'static,
) -> Result<T, String> {
    let (tell, told) = tokio::sync::oneshot::channel();
    let one = One::begin();
    let does = move || {
        let _one = one;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        // Nobody may be left to hear it.
        let _ = tell.send(match runtime {
            Ok(runtime) => Ok(runtime.block_on(work)),
            Err(error) => Err(error.to_string()),
        });
    };
    std::thread::Builder::new()
        .name("github-sign-in".to_owned())
        .spawn(does)
        .map_err(|error| error.to_string())?;
    told.await
        .unwrap_or_else(|_| Err("Servo failed".to_owned()))
}
