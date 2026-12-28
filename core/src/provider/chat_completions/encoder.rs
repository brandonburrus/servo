//! Frozen Chat Completions encoders, one per historical wire version.
//!
//! A version module is never edited after release. Changing the bytes a new
//! request writes means adding the next module and bumping [`ENCODER_VERSION`],
//! so stored requests can always be re-encoded by the version that wrote them.

mod strict;
mod v1;
mod v2;
mod v3;
mod v4;
mod v5;
mod v6;
mod v7;
mod v8;
mod v9;

use serde_json::{Map, Value};
use servo_agent_sdk::{Error, ModelRequest, Result, WireRequest};

pub(in crate::provider) use strict::make_strict;

pub(crate) const ENCODER_VERSION: u32 = 9;
pub(crate) const SUPPORTED_ENCODER_VERSIONS: &[u32] = &[1, 2, 3, 4, 5, 6, 7, 8, 9];

#[cfg(test)]
pub(crate) use v4::MAX_CACHE_MARKERS;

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
        1 => v1::encode_body(model, extra_body, req),
        2 => v2::encode_body(model, extra_body, req),
        3 => v3::encode_body(model, extra_body, req),
        4 => v4::encode_body(model, extra_body, req),
        5 => v5::encode_body(model, extra_body, req),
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
