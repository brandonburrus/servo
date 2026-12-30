//! The access password, which the owner can have asked for on top of the link.

use std::io;
use std::num::NonZeroU32;

use ring::pbkdf2;
use serde::{Deserialize, Serialize};

use crate::base64;

/// The fewest characters that one can have.
pub const PASSWORD_LEAST: usize = 8;
/// The longest that is looked at, in bytes.
pub(crate) const PASSWORD_MOST: usize = 1024;
/// As OWASP advises for this hash.
const ROUNDS: u32 = 600_000;
/// More than this is no file of ours, and would only keep the processor busy.
const ROUNDS_MOST: u32 = 10_000_000;

/// What a password is recognized by. It does not say the password.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Password {
    salt: String,
    hash: String,
    rounds: u32,
}

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Password")
    }
}

impl Password {
    /// Take `text` as the password. This keeps the processor busy for a moment.
    ///
    /// # Errors
    ///
    /// When it is too short or too long, or the system gives no random bytes.
    pub fn new(text: &str) -> io::Result<Self> {
        let refused = |why| Err(io::Error::new(io::ErrorKind::InvalidInput, why));
        if text.chars().count() < PASSWORD_LEAST {
            return refused(format!("it needs at least {PASSWORD_LEAST} characters"));
        }
        if text.len() > PASSWORD_MOST {
            return refused(format!("it is over {PASSWORD_MOST} bytes"));
        }
        Self::with(text, ROUNDS)
    }

    pub(crate) fn with(text: &str, rounds: u32) -> io::Result<Self> {
        let mut salt = [0; 16];
        getrandom::fill(&mut salt).map_err(io::Error::other)?;
        let count = NonZeroU32::new(rounds).ok_or(io::ErrorKind::InvalidInput)?;
        let mut hash = [0; 32];
        pbkdf2::derive(ALGORITHM, count, &salt, text.as_bytes(), &mut hash);
        Ok(Self {
            salt: base64::encode(&salt),
            hash: base64::encode(&hash),
            rounds,
        })
    }

    /// Whether `text` is it. This keeps the processor busy for a moment.
    pub(crate) fn is(&self, text: &str) -> bool {
        let rounds = NonZeroU32::new(self.rounds).filter(|it| it.get() <= ROUNDS_MOST);
        let (Some(salt), Some(hash), Some(rounds)) = (
            base64::decode(&self.salt),
            base64::decode(&self.hash).filter(|it| it.len() == 32),
            rounds,
        ) else {
            return false;
        };
        text.len() <= PASSWORD_MOST
            && pbkdf2::verify(ALGORITHM, rounds, &salt, text.as_bytes(), &hash).is_ok()
    }
}

static ALGORITHM: pbkdf2::Algorithm = pbkdf2::PBKDF2_HMAC_SHA256;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_password_is_it() {
        let password = Password::with("correct horse", 10).expect("random bytes");
        assert!(password.is("correct horse"));
        for wrong in ["", "correct hors", "Correct horse", "correct horse "] {
            assert!(!password.is(wrong), "{wrong:?}");
        }
        let again = Password::with("correct horse", 10).expect("random bytes");
        assert_ne!(password, again, "each has a salt of its own");
        let kept = serde_json::to_string(&password).expect("text");
        assert!(!kept.contains("horse") && !format!("{password:?}").contains("hash"));
        let read: Password = serde_json::from_str(&kept).expect("the same");
        assert!(read.is("correct horse"));
    }

    #[test]
    fn a_short_one_is_refused_and_a_file_that_was_changed_lets_nobody_in() {
        assert!(Password::new("seven77").is_err());
        assert!(Password::new(&"x".repeat(PASSWORD_MOST + 1)).is_err());
        for (hash, rounds) in [("", 10), ("AA", 10), ("!", 10), ("AA", 0), ("AA", u32::MAX)] {
            let broken = Password {
                salt: "AA".into(),
                hash: hash.into(),
                rounds,
            };
            assert!(!broken.is(""));
        }
    }
}
