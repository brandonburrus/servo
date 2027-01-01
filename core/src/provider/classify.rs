//! The rules for reading a failure that every API shares. An API brings its own table, which
//! says what status each of its types and codes stands for, and these say the rest:
//!
//! - An error that names nothing is a stream that broke, which is tried again: nothing says it
//!   will not pass, and the attempt limit bounds it.
//! - One that names something its table does not know is a decode failure, which is not tried
//!   again: a guess could repeat a request that was refused for good.
//! - A 402 means there is no credit, on every API.

use servo_agent_plugin_sdk::{Error, ProviderError};

/// An error an endpoint reported inside a reply, as its API's table read it.
pub(super) struct InReply {
    pub(super) message: String,
    /// The status the API's table gives it, `None` where the table does not know it.
    pub(super) status: Option<u16>,
    /// Whether it gave no type, code, or status of its own.
    pub(super) unnamed: bool,
    pub(super) error_type: Option<String>,
    pub(super) code: Option<String>,
    pub(super) param: Option<String>,
}

impl InReply {
    pub(super) fn error(self) -> ProviderError {
        match self.status {
            Some(status) => ProviderError::Status {
                status,
                message: self.message,
                retry_after_ms: None,
                error_type: self.error_type,
                code: no_credit(status).or(self.code),
                param: self.param,
            },
            None if self.unnamed => ProviderError::Stream(self.message),
            None => ProviderError::Decode(self.message),
        }
    }
}

/// The code Servo's rules read for a status that says by itself there is no credit.
fn no_credit(status: u16) -> Option<String> {
    (status == 402).then(|| "insufficient_quota".to_owned())
}

/// Give a failed response the code that [`no_credit`] gives its status, whatever its body said.
pub(super) fn with_no_credit(error: &mut Error) {
    if let Error::Status {
        status, api_error, ..
    } = error
        && let Some(code) = no_credit(*status)
    {
        api_error.get_or_insert_default().code = Some(code);
    }
}
