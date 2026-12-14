//! SHA-256 over the bytes a log entry points at.
//!
//! Every hash the event log stores comes from here, so that a stored hash is
//! only ever a function of the bytes: the wire body, the system prompt, and (until
//! blobs are written) the canonical form of a reply.

use servo_agent_sdk::Sha256Hex;
use sha2::{Digest, Sha256};

/// The hex sha256 of `bytes`.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> Sha256Hex {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = std::fmt::Write::write_fmt(&mut hex, format_args!("{byte:02x}"));
    }
    Sha256Hex::new(hex)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The value every implementation of sha256 has to agree on, so a wrong
    /// encoding or a swapped byte order cannot pass.
    #[test]
    fn matches_the_published_digest_of_the_empty_string() {
        assert_eq!(
            sha256_hex(b"").as_str(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc").as_str(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn the_hash_is_always_sixty_four_lowercase_hex_digits() {
        let hash = sha256_hex(b"servo");
        assert_eq!(hash.as_str().len(), 64);
        assert!(
            hash.as_str()
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
        );
    }
}
