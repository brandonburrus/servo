//! The versions that releases have: `0.20.0`, and `0.20.0-rc.1` for a candidate.

use std::cmp::Ordering;
use std::fmt;

/// One version, which orders as a person would order it: a candidate before its release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Version {
    numbers: [u64; 3],
    candidate: Option<u64>,
}

impl Version {
    /// The version `text` spells, if it is spelled as a release would.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let (numbers, candidate) = match text.split_once("-rc.") {
            Some((numbers, candidate)) => (numbers, Some(candidate.parse().ok()?)),
            None => (text, None),
        };
        let mut parts = numbers.split('.').map(|part| part.parse().ok());
        let version = Self {
            numbers: [parts.next()??, parts.next()??, parts.next()??],
            candidate,
        };
        // Which leaves out a fourth number, a sign, and a leading zero.
        (version.to_string() == text).then_some(version)
    }

    /// The version of this program. `None` for one that no release would have.
    pub(crate) fn running() -> Option<Self> {
        Self::parse(crate::version::VERSION)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, patch] = self.numbers;
        write!(f, "{major}.{minor}.{patch}")?;
        match self.candidate {
            Some(candidate) => write!(f, "-rc.{candidate}"),
            None => Ok(()),
        }
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let key = |version: &Self| {
            let released = version.candidate.is_none();
            (version.numbers, released, version.candidate)
        };
        key(self).cmp(&key(other))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_order_with_a_candidate_before_its_release() {
        let sorted = ["0.9.9", "0.20.0-rc.2", "0.20.0-rc.10", "0.20.0", "1.0.0"];
        let versions: Vec<_> = sorted.iter().filter_map(|v| Version::parse(v)).collect();
        assert_eq!(versions.len(), sorted.len());
        assert!(versions.is_sorted());
        assert!(versions[2] < versions[3]);
    }

    #[test]
    fn only_a_version_as_releases_spell_it_is_one() {
        for text in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            "+1.2.3",
            "01.2.3",
            "1.2.3-rc",
            "1.2.3-rc.",
            "1.2.3-rc.01",
            "1.2.3-beta.1",
            "1.2.3+build",
            "1.2.3 ",
            "1.2.99999999999999999999",
            "1.2.3\u{1b}[31m",
        ] {
            assert_eq!(Version::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn the_running_version_is_one() {
        assert!(Version::running().is_some());
    }
}
