//! Frozen Generate Content encoders, one per historical wire version, under the same rule
//! as the Chat Completions ones: a released version's bytes and refusals never
//! change, and new bytes mean a new module and a new [`ENCODER_VERSION`].

mod v1;
mod v2;
mod v3;

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{Error, ModelRequest, Result, WireRequest};

use crate::provider::EncodeError;

pub(crate) const ENCODER_VERSION: u32 = 3;
pub(crate) const SUPPORTED_ENCODER_VERSIONS: &[u32] = &[1, 2, 3];

pub(super) fn encode_body(
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<WireRequest> {
    match encode_body_at(ENCODER_VERSION, model, extra_body, req) {
        Ok(wire) => Ok(wire),
        Err(EncodeError::UnsupportedVersion(version)) => Err(Error::Invalid(format!(
            "this build has no generate_content encoder for version {version}"
        ))),
        Err(EncodeError::Encode(error)) => Err(error),
    }
}

/// The one entry point for encoding with a specific historical version. The model
/// is not in the body: this API names it in the URL.
pub(crate) fn encode_body_at(
    version: u32,
    _model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> std::result::Result<WireRequest, EncodeError> {
    match version {
        1 => v1::encode_body(extra_body, req).map_err(EncodeError::Encode),
        2 => v2::encode_body(extra_body, req).map_err(EncodeError::Encode),
        3 => v3::encode_body(extra_body, req).map_err(EncodeError::Encode),
        other => Err(EncodeError::UnsupportedVersion(other)),
    }
}

#[cfg(test)]
mod golden;
#[cfg(test)]
mod tests;
