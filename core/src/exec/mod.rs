//! Executors: the only place a process is actually started.

mod commands_only;
mod none;
mod offline;

pub use commands_only::CommandsOnly;
pub use none::LocalExecutor;
pub(crate) use none::LocalExecutorFactory;
pub use offline::Offline;
