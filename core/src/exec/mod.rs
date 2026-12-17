//! Executors: the only place a process is actually started.

mod none;

pub use none::LocalExecutor;
pub(crate) use none::LocalExecutorFactory;
