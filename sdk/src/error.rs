use std::fmt;

use servo_agent_protocol::ErrorCode;
use servo_agent_protocol::{AnswerError, RpcError};

/// Why an agent could not be run, or did not answer.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The agent cannot be built as it is described.
    Invalid(String),
    /// There is no `servo` to run it, or it could not be started.
    NoServo(String),
    /// The `servo` that was found is not of this crate's version.
    #[non_exhaustive]
    WrongServo {
        /// The version of the program.
        found: String,
        /// The version it has to be, up to its last number.
        wanted: String,
    },
    /// Servo refused what it was asked for.
    #[non_exhaustive]
    Refused {
        /// What kind of refusal it is, such as [`ErrorCode::TooMany`] when as many sessions are
        /// open as can be.
        code: ErrorCode,
        /// What is wrong.
        problem: String,
        /// What to do about it.
        hint: String,
    },
    /// A limit ended the run. The text names it.
    Limit(String),
    /// The run ended with an error, such as one of the provider's.
    Failed(String),
    /// The run was interrupted.
    Interrupted,
    /// The answer does not have the shape that was asked for.
    #[non_exhaustive]
    Misfit {
        /// What the model answered instead.
        answer: String,
        /// Why that does not fit.
        errors: Vec<AnswerError>,
    },
    /// The session, or the `servo` it runs in, is gone.
    Gone(String),
}

/// What building and running an agent gives back.
pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(why) => write!(f, "the agent cannot be built: {why}"),
            Self::NoServo(why) => write!(
                f,
                "servo could not be started: {why}. Install it with: cargo install servo-agent \
                 --version {VERSION}"
            ),
            Self::WrongServo { found, wanted } => write!(
                f,
                "this program needs servo {wanted}, and the one that was found is {found}. \
                 Install it with: cargo install servo-agent --version {VERSION}"
            ),
            Self::Refused { problem, hint, .. } if hint.is_empty() => f.write_str(problem),
            Self::Refused { problem, hint, .. } => write!(f, "{problem} ({hint})"),
            Self::Limit(which) => write!(f, "the run was stopped: {which}"),
            Self::Failed(why) => write!(f, "the run failed: {why}"),
            Self::Interrupted => f.write_str("the run was interrupted"),
            Self::Misfit { errors, .. } => {
                f.write_str("the answer does not have the shape that was asked for")?;
                errors.iter().try_for_each(|error| write!(f, "; {error}"))
            }
            Self::Gone(why) => write!(f, "the session is over: {why}"),
        }
    }
}

impl std::error::Error for Error {}

/// The version of this crate, and of the `servo` it works with.
pub(super) const VERSION: &str = env!("CARGO_PKG_VERSION");

impl From<RpcError> for Error {
    fn from(error: RpcError) -> Self {
        let code = error.data.as_ref().map(|data| data.code);
        let hint = error.data.and_then(|data| data.hint).unwrap_or_default();
        Self::Refused {
            code: code.unwrap_or(ErrorCode::Other),
            problem: error.message,
            hint,
        }
    }
}
