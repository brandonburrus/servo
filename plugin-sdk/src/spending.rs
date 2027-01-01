//! Who keeps count of what sessions spend. The reports are wire types.

use async_trait::async_trait;

use crate::Result;
pub use crate::protocol::spending::*;
use crate::session::SessionOps;

/// Something that keeps count of what sessions spend.
#[async_trait]
pub trait SpendingSource: Send + Sync {
    /// The source's name inside its plugin, such as `logs`.
    fn id(&self) -> &str;

    /// What `session` and everything below it spent so far.
    ///
    /// # Errors
    ///
    /// What the session itself spent cannot be read. The error says why, for the person to
    /// read.
    async fn report(&self, session: &dyn SessionOps) -> Result<SpendingReport>;
}

crate::service::services!(dyn SpendingSource => "a source of what was spent");
