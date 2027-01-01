//! Executors: the only place a process is actually started.

mod holding;
mod none;
mod offline;

pub(crate) use holding::ReadOnly;
pub use holding::{HeldExecutors, Hold, Holding, MakeHeld};
pub use none::LocalExecutor;
pub(crate) use none::LocalExecutorFactory;
pub use offline::Offline;
