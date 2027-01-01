//! Replacing the running program with a newer one, and having it done without being asked.
//!
//! What can be replaced, and by what, is the host's to decide. A frontend asks for it and
//! says what came of it.

use async_trait::async_trait;

use crate::{Result, Warning};

/// Look for a newer version, install it, and say whether that happens by itself.
#[async_trait]
pub trait UpdateAdmin: Send + Sync + 'static {
    /// Ask which version is the newest. Changes nothing.
    async fn check(&self) -> Result<UpdateCheck>;
    /// Put `version`, which [`check`](Self::check) found, in the place of the installed
    /// one. What runs goes on with the version it started with, until it
    /// [moves](Self::sessions_move).
    ///
    /// Whatever goes wrong leaves the installed one as it was, and so does dropping this.
    async fn install(&self, version: &str) -> Result<()>;
    /// Whether the sessions of this surface go on in a version that is installed while they
    /// are open, once they have nothing to do. The default says no.
    fn sessions_move(&self) -> bool {
        false
    }
    /// Whether updates are installed without being asked for.
    async fn auto(&self) -> Result<AutoUpdates>;
    /// Install updates without being asked for, or stop. Kept in the user config.
    async fn set_auto(&self, on: bool) -> Result<()>;
}

/// What there is to install.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UpdateCheck {
    /// A newer version that [`UpdateAdmin::install`] takes.
    Newer {
        /// The version that runs.
        current: String,
        /// The newest one.
        latest: String,
    },
    /// Nothing, and why, in a sentence.
    Current(String),
    /// Something else has to install it. Says what to do, in a sentence.
    ByHand(String),
}

/// Whether updates are installed without being asked for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AutoUpdates {
    /// Whether the person turned it on.
    pub on: bool,
    /// Why it cannot work here, whether or not it is on, and what to do in its place.
    pub cannot: Option<Warning>,
}

impl AutoUpdates {
    /// Automatic updates that are `on` or not, and that work.
    #[must_use]
    pub fn new(on: bool) -> Self {
        Self { on, cannot: None }
    }

    with_fields!(with_cannot => cannot: Option<Warning>);
}
