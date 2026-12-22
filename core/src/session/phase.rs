//! The session lifecycle: unannounced, announced, or ended.

/// Where a session is in its `session.start`/`session.end` hook lifecycle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SessionPhase {
    /// Opened but not yet used: no `session.start` hook has run.
    #[default]
    Unannounced,
    /// Announced and still live.
    Active,
    /// Announced and closed for good.
    Ended,
}

impl SessionPhase {
    /// Claim the one `session.start` call; false when it already ran.
    pub(super) fn announce(&mut self) -> bool {
        match self {
            Self::Unannounced => {
                *self = Self::Active;
                true
            }
            Self::Active | Self::Ended => false,
        }
    }

    /// Claim the one `session.end` call; false when it already ran or the
    /// session was never announced.
    pub(super) fn end(&mut self) -> bool {
        match self {
            Self::Active => {
                *self = Self::Ended;
                true
            }
            Self::Unannounced | Self::Ended => false,
        }
    }

    pub(super) fn announced(self) -> bool {
        !matches!(self, Self::Unannounced)
    }

    pub(super) fn live(self) -> bool {
        matches!(self, Self::Active)
    }
}
