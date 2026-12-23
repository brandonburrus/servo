//! Driving a plugin future from the command line's synchronous code.
//!
//! Plugins register and render asynchronously, but most of the command line has
//! no runtime, and the parts that do reach a load through synchronous calls: a
//! config edit validates the plugin set inside a callback held under its lock.

use std::future::Future;

use tokio::runtime::{Builder, Handle, RuntimeFlavor};

/// Run a future to completion from synchronous code, on any thread.
///
/// A plugin future may be run on a runtime that ends when it does, so it must not
/// leave a task or an I/O handle behind.
pub(crate) fn block_on<F>(future: F) -> F::Output
where
    F: Future + Send,
    F::Output: Send,
{
    let Ok(handle) = Handle::try_current() else {
        return own_runtime().block_on(future);
    };
    if handle.runtime_flavor() == RuntimeFlavor::CurrentThread {
        // Its one thread is driving it, so blocking here would panic and there
        // is no worker to hand the other tasks to.
        return std::thread::scope(|scope| {
            scope
                .spawn(|| own_runtime().block_on(future))
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        });
    }
    // The worker gives its other tasks to another thread before it waits.
    tokio::task::block_in_place(|| handle.block_on(future))
}

fn own_runtime() -> tokio::runtime::Runtime {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a current-thread runtime starts")
}

#[cfg(test)]
mod tests;
