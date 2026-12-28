//! What a package and its parts are called.

/// The most characters in a package's name, and in each part of a name below it.
pub(crate) const NAME_MAX: usize = 64;

/// Whether `name` can be a package's: 1 to 64 lower-case letters, digits, dots, and
/// hyphens, that starts and ends with a letter or a digit and has no `--` or `..`.
#[must_use]
pub fn is_valid_name(name: &str) -> bool {
    let word = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    (1..=NAME_MAX).contains(&name.len())
        && name.chars().all(|c| word(c) || c == '.' || c == '-')
        && name.starts_with(word)
        && name.ends_with(word)
        && !name.contains("--")
        && !name.contains("..")
}

/// `written` as a package's name, where another agent allows capitals, spaces, and
/// underscores. `None` when nothing usable is left.
pub(crate) fn package_name(written: &str) -> Option<String> {
    let name = lowered(written, |c| c == '.');
    let name = name.trim_matches(['-', '.']).to_owned();
    is_valid_name(&name).then_some(name)
}

/// `written` as one part of a name after the package's.
pub(crate) fn part_name(written: &str) -> Option<String> {
    let name = lowered(written, |c| c == '.' || c == '_');
    let name = name.trim_matches(['-', '.']);
    (1..=NAME_MAX)
        .contains(&name.len())
        .then(|| name.to_owned())
}

/// `written` as the part of an `mcp-` command, which takes only letters, digits, and
/// hyphens.
pub(crate) fn command_part(written: &str) -> Option<String> {
    let name = lowered(written, |_| false);
    let name = name.trim_matches('-');
    (!name.is_empty()).then(|| name.to_owned())
}

/// Lower case, with one hyphen for each run of characters that a name cannot have.
fn lowered(written: &str, also: impl Fn(char) -> bool) -> String {
    let mut name = String::with_capacity(written.len());
    for c in written.trim().chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() || also(c) {
            name.push(c);
        } else if !name.ends_with('-') {
            name.push('-');
        }
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_what_the_standard_allows() {
        for name in [
            "a",
            "7zip",
            "code-review",
            "io.github.tools",
            &"a".repeat(64),
        ] {
            assert!(is_valid_name(name), "{name}");
        }
        for name in [
            "",
            "-a",
            "a-",
            ".a",
            "a.",
            "A",
            "a_b",
            "a--b",
            "a..b",
            "a/b",
            "é",
            &"a".repeat(65),
        ] {
            assert!(!is_valid_name(name), "{name}");
        }
    }

    #[test]
    fn a_name_of_another_agent_becomes_one() {
        assert_eq!(package_name("My_Plugin").as_deref(), Some("my-plugin"));
        assert_eq!(
            package_name(" Code  Review ").as_deref(),
            Some("code-review")
        );
        assert_eq!(package_name("a--b").as_deref(), Some("a-b"));
        assert_eq!(package_name("..").as_deref(), None);
        assert_eq!(package_name("日本").as_deref(), None);
        assert_eq!(part_name("Fix_It.now").as_deref(), Some("fix_it.now"));
        assert_eq!(part_name(&"a".repeat(65)), None);
        assert_eq!(command_part("My.Server_1").as_deref(), Some("my-server-1"));
        assert_eq!(command_part("--"), None);
    }
}
