//! Frozen Chat Completions encoders, one per historical wire version.
//!
//! What is frozen is the bytes and refusals of each released version, which the golden corpus
//! pins, not the source: versions share [`base`] and state only where they differ, so a stored
//! request can always be re-encoded by the version that wrote it. Changing the bytes a new
//! request writes means adding the next module and bumping [`ENCODER_VERSION`]. The exception is a
//! request that every earlier version refused: no log holds one, so the current version can
//! start to send it. Versions 1, 2, and 5 were in no release and have no encoder.

mod base;
mod strict;
mod v3;
mod v4;
mod v6;
mod v7;
mod v8;
mod v9;

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{Error, ModelRequest, Result, WireRequest};

pub(in crate::provider) use strict::make_strict;

pub(crate) const ENCODER_VERSION: u32 = 9;
pub(crate) const SUPPORTED_ENCODER_VERSIONS: &[u32] = &[3, 4, 6, 7, 8, 9];

#[cfg(test)]
pub(crate) use base::MAX_CACHE_MARKERS;

/// Why a versioned encoding could not produce bytes.
pub(crate) enum EncodeError {
    UnsupportedVersion(u32),
    Encode(Error),
}

pub(crate) fn encode_body(
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<WireRequest> {
    match encode_body_at(ENCODER_VERSION, model, extra_body, req) {
        Ok(wire) => Ok(wire),
        Err(EncodeError::UnsupportedVersion(version)) => Err(Error::Invalid(format!(
            "this build has no chat_completions encoder for version {version}"
        ))),
        Err(EncodeError::Encode(error)) => Err(error),
    }
}

/// The one entry point for encoding with a specific historical version.
pub(crate) fn encode_body_at(
    version: u32,
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> std::result::Result<WireRequest, EncodeError> {
    let encoded = match version {
        3 => v3::encode_body(model, extra_body, req),
        4 => v4::encode_body(model, extra_body, req),
        6 => v6::encode_body(model, extra_body, req),
        7 => v7::encode_body(model, extra_body, req),
        8 => v8::encode_body(model, extra_body, req),
        9 => v9::encode_body(model, extra_body, req),
        other => return Err(EncodeError::UnsupportedVersion(other)),
    };
    encoded.map_err(EncodeError::Encode)
}

#[cfg(test)]
mod golden;
