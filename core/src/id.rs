//! Session ids: a ULID, because the layout sorts by creation time for free.
//!
//! `spec/tech/sessions.md` names `~/.servo/sessions/<ulid>/`, so the id has to be a
//! ULID and not a counter: 48 bits of milliseconds, then 80 random bits, in
//! Crockford's base32. The randomness is not a secret — it keeps two sessions
//! started in the same millisecond apart — so a hash of the clock is enough.
//!
//! The id names a directory, so the store mints it; a caller that made one of
//! its own could not be sure two processes did not pick the same one.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::{SystemTime, UNIX_EPOCH};

use servo_agent_plugin_sdk::{InvocationId, SessionId};

/// Crockford's base32: no `I`, `L`, `O`, or `U`, so an id read aloud survives.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A new session id for now.
#[must_use]
pub fn new_session_id() -> SessionId {
    SessionId::from(new_id_string())
}

/// A new invocation id, for one plugin command run.
#[must_use]
pub(crate) fn new_invocation_id() -> InvocationId {
    InvocationId::from(new_id_string())
}

/// A new id string, for a name that is not a session's: a socket, say.
pub(crate) fn new_id_string() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_millis() as u64)
        .unwrap_or(0);
    encode(millis & 0x0000_FFFF_FFFF_FFFF, random_bits())
}

/// 130 bits: the top two are zero, the next 48 the timestamp, the rest random.
fn encode(millis: u64, random: [u8; 10]) -> String {
    let mut raw = [0u8; 16];
    raw[..6].copy_from_slice(&millis.to_be_bytes()[2..]);
    raw[6..].copy_from_slice(&random);

    let mut id = String::with_capacity(26);
    let mut acc: u32 = 0;
    let mut bits = 0;
    for index in 0..130 {
        let bit = if index < 2 {
            false
        } else {
            let offset = index - 2;
            raw[offset / 8] >> (7 - offset % 8) & 1 == 1
        };
        acc = acc << 1 | u32::from(bit);
        bits += 1;
        if bits == 5 {
            id.push(ALPHABET[acc as usize] as char);
            acc = 0;
            bits = 0;
        }
    }
    id
}

/// 80 bits with no secrets in them: two freshly seeded hashers, truncated.
fn random_bits() -> [u8; 10] {
    let mut out = [0u8; 10];
    for (round, chunk) in out[..8].chunks_mut(4).enumerate() {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(round as u64);
        let value = hasher.finish();
        chunk.copy_from_slice(&value.to_be_bytes()[..4]);
    }
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(0xFFFF_FFFF);
    out[8..].copy_from_slice(&hasher.finish().to_be_bytes()[..2]);
    out
}

#[cfg(test)]
mod tests;
