//! Executors: the only place a process is actually started.

mod none;
mod offline;

pub use none::LocalExecutor;
pub(crate) use none::LocalExecutorFactory;
pub use offline::Offline;
