//! Which texts held no secret when they were last looked at.
//!
//! Each request sends the whole conversation, so the same texts are looked at again at
//! every step. The rules never change while a process runs, so a text that was clean is
//! clean until another secret is known. Only that it was is kept, under a hash with random
//! keys: neither a text nor a secret can be read from it.

use std::collections::HashSet;
use std::hash::{BuildHasher as _, Hasher as _, RandomState};
use std::sync::{LazyLock, Mutex, PoisonError};

/// Shorter texts are looked at as fast as they are remembered.
const LONG: usize = 256;

/// How many texts one half remembers, at 16 bytes and a little more each.
const HALF: usize = 8_192;

/// What a text was looked at for.
pub(super) type Key = (u64, u64);

static CLEAN: LazyLock<Clean> = LazyLock::new(Clean::default);

#[derive(Default)]
struct Clean {
    hashes: [RandomState; 2],
    seen: Mutex<Seen>,
}

/// Two halves, so that the texts of a session that goes on outlive those of one that ended.
#[derive(Default)]
struct Seen {
    new: HashSet<Key>,
    old: HashSet<Key>,
}

impl Seen {
    fn has(&mut self, key: Key) -> bool {
        if self.new.contains(&key) {
            return true;
        }
        let had = self.old.remove(&key);
        if had {
            self.add(key);
        }
        had
    }

    fn add(&mut self, key: Key) {
        if self.new.len() >= HALF {
            self.old = std::mem::take(&mut self.new);
        }
        self.new.insert(key);
    }
}

/// What `text` is remembered under, when it is long enough to be. `urls` says whether whole
/// addresses count as secrets.
pub(super) fn key(text: &str, known: &[String], urls: bool) -> Option<Key> {
    if text.len() < LONG {
        return None;
    }
    let hash = |state: &RandomState| {
        let mut hasher = state.build_hasher();
        hasher.write_u8(u8::from(urls));
        for part in known.iter().map(String::as_str).chain([text]) {
            hasher.write_usize(part.len());
            hasher.write(part.as_bytes());
        }
        hasher.finish()
    };
    let [first, second] = &CLEAN.hashes;
    Some((hash(first), hash(second)))
}

pub(super) fn is_clean(key: Key) -> bool {
    let mut seen = CLEAN.seen.lock().unwrap_or_else(PoisonError::into_inner);
    seen.has(key)
}

pub(super) fn remember(key: Key) {
    let mut seen = CLEAN.seen.lock().unwrap_or_else(PoisonError::into_inner);
    seen.add(key);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_that_is_looked_at_again_is_not_forgotten_for_new_ones() {
        let mut seen = Seen::default();
        seen.add((0, 0));
        seen.add((0, 1));
        let many = u64::try_from(HALF).expect("small") * 5;
        for n in 1..many {
            seen.add((n, 0));
            assert!(seen.has((0, 0)), "after {n}");
        }
        assert!(!seen.has((0, 1)), "nobody asked for it");
        assert!(seen.new.len() + seen.old.len() <= 2 * HALF);
    }

    #[test]
    fn a_key_says_what_the_text_was_looked_at_for() {
        let text = "x".repeat(LONG);
        let known = |values: &[&str]| -> Vec<String> {
            values.iter().map(|value| (*value).to_owned()).collect()
        };
        let plain = key(&text, &[], false);
        assert!(plain.is_some());
        assert_eq!(plain, key(&text, &[], false));
        assert_ne!(plain, key(&text, &[], true));
        assert_ne!(plain, key(&text, &known(&["secret"]), false));
        assert_ne!(
            key(&text, &known(&["ab", "c"]), false),
            key(&text, &known(&["a", "bc"]), false)
        );
        assert_eq!(key("short", &[], false), None);
    }
}
