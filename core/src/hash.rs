//! SHA-256 over the bytes a log entry points at.
//!
//! Every hash the event log stores comes from here, so that a stored hash is
//! only ever a function of the bytes: the wire body, the system prompt, and (until
//! blobs are written) the canonical form of a reply.

use servo_agent_plugin_sdk::Sha256Hex;
use sha2::{Digest, Sha256};

/// The hex sha256 of `bytes`.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> Sha256Hex {
    hex(&Sha256::digest(bytes))
}

/// The hex form of a finished digest.
pub(crate) fn hex(digest: &[u8]) -> Sha256Hex {
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = std::fmt::Write::write_fmt(&mut hex, format_args!("{byte:02x}"));
    }
    Sha256Hex::new(hex)
}

#[cfg(test)]
mod tests;
