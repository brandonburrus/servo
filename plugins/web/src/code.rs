//! The code that lets a browser in, once.

use std::io;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use subtle::ConstantTimeEq;

/// 32 of them, so each holds five bits. Those that are read for another are left out.
const LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// 60 bits.
const LENGTH: usize = 12;
/// How long a code works.
pub(crate) const LASTS: Duration = Duration::from_secs(5 * 60);

#[derive(Debug)]
struct Code {
    letters: [u8; LENGTH],
    until: Instant,
    /// The browser that asked for it, and nobody when it was a terminal.
    by: Option<String>,
}

/// The newest code. One that is made takes the place of the one before.
#[derive(Debug, Default)]
pub(crate) struct Codes {
    now: Mutex<Option<Code>>,
}

impl Codes {
    /// Make a code, for a terminal or for the browser `by`, and write it in groups of four.
    ///
    /// # Errors
    ///
    /// When the system gives no random bytes.
    pub(crate) fn make(&self, by: Option<String>, now: Instant) -> io::Result<String> {
        let mut letters = [0; LENGTH];
        getrandom::fill(&mut letters).map_err(io::Error::other)?;
        for letter in &mut letters {
            // 256 is a multiple of 32, so each letter is as likely as another.
            *letter = LETTERS[usize::from(*letter) % LETTERS.len()];
        }
        let groups: Vec<String> = letters
            .chunks(4)
            .map(|group| group.iter().copied().map(char::from).collect())
            .collect();
        let until = now + LASTS;
        *self.now.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(Code { letters, until, by });
        Ok(groups.join("-"))
    }

    /// Void the code when `is_gone` says so of the browser that asked for it.
    pub(crate) fn void(&self, is_gone: impl Fn(&str) -> bool) {
        let mut held = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        if held
            .as_ref()
            .and_then(|code| code.by.as_deref())
            .is_some_and(is_gone)
        {
            *held = None;
        }
    }

    /// Use up the code when `typed` is it, and call `let_in` with who asked for it. A code
    /// that nobody was let in with can be used again.
    pub(crate) fn take<T, E>(
        &self,
        typed: &str,
        now: Instant,
        let_in: impl FnOnce(Option<String>) -> Result<T, E>,
    ) -> Option<Result<T, E>> {
        let typed = letters(typed)?;
        // Held to the end, so that of two that come at once one is too late.
        let mut held = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        let code = held.as_ref()?;
        if now >= code.until {
            *held = None;
            return None;
        }
        if !bool::from(code.letters.ct_eq(&typed)) {
            return None;
        }
        let done = let_in(code.by.clone());
        if done.is_ok() {
            *held = None;
        }
        Some(done)
    }
}

/// What was typed, as a code is written: without spaces and dashes, and with the letters that
/// are left out read as the digits they look like.
fn letters(typed: &str) -> Option<[u8; LENGTH]> {
    let mut read = [0; LENGTH];
    let mut count = 0;
    for letter in typed.bytes().filter(|it| !matches!(it, b'-' | b' ')) {
        let letter = match letter.to_ascii_uppercase() {
            b'O' => b'0',
            b'I' | b'L' => b'1',
            other => other,
        };
        if !LETTERS.contains(&letter) {
            return None;
        }
        *read.get_mut(count)? = letter;
        count += 1;
    }
    (count == LENGTH).then_some(read)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take(codes: &Codes, typed: &str, now: Instant) -> Option<Option<String>> {
        let taken = codes.take(typed, now, Ok::<_, ()>);
        taken.map(|by| by.expect("it lets in"))
    }

    #[test]
    fn a_code_works_once() {
        let (codes, now) = (Codes::default(), Instant::now());
        let code = codes.make(None, now).expect("random bytes");
        assert_eq!(code.len(), 14);
        assert_eq!(take(&codes, &code, now), Some(None));
        assert_eq!(take(&codes, &code, now), None);
    }

    #[test]
    fn a_code_ends_after_five_minutes_or_with_a_newer_one() {
        let (codes, now) = (Codes::default(), Instant::now());
        let code = codes.make(None, now).expect("random bytes");
        assert_eq!(take(&codes, &code, now + LASTS), None);
        let old = codes.make(None, now).expect("random bytes");
        let new = codes.make(Some("b".into()), now).expect("random bytes");
        assert_eq!(take(&codes, &old, now), None);
        assert_eq!(take(&codes, &new, now), Some(Some("b".into())));
    }

    #[test]
    fn a_code_stays_when_nobody_was_let_in_with_it() {
        let (codes, now) = (Codes::default(), Instant::now());
        let code = codes.make(None, now).expect("random bytes");
        assert_eq!(
            codes.take(&code, now, |_| Err::<(), _>("full")),
            Some(Err("full"))
        );
        assert_eq!(take(&codes, &code, now), Some(None));
    }

    #[test]
    fn a_browser_that_is_gone_takes_its_code_along() {
        let (codes, now) = (Codes::default(), Instant::now());
        let code = codes.make(Some("b".into()), now).expect("random bytes");
        codes.void(|by| by == "a");
        codes.void(|by| by == "b");
        assert_eq!(take(&codes, &code, now), None);
    }

    #[test]
    fn a_code_can_be_typed_loosely() {
        assert_eq!(letters("7k3m q9tx-4hbc"), Some(*b"7K3MQ9TX4HBC"));
        assert_eq!(letters("oilO-0000-0000"), Some(*b"011000000000"));
        for wrong in [
            "",
            "7K3M-Q9TX-4HB",
            "7K3M-Q9TX-4HBCD",
            "7K3M-Q9TX-4HBU",
            "7K3M-Q9TX-4HB€",
        ] {
            assert_eq!(letters(wrong), None, "{wrong:?}");
        }
    }
}
