//! Who a plugin is, and which version of the contract it targets.

use std::fmt;

/// The major version of `servo-agent-sdk` a plugin is written against.
///
/// A plugin states this in its [`Manifest`] and the host refuses a mismatch at
/// startup. The trait signatures *are* the contract, so a plugin built against
/// another major was compiled against different ones; the alternative to refusing
/// it is a build that links and then contributes something the host reads wrong.
pub const API_VERSION: u32 = 1;

/// A plugin's identity, and the priority its contributions run at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Manifest {
    /// Unique id, `^[a-z][a-z0-9-]{1,31}$`. It is the top-level config key (`<id>`),
    /// the name the log uses, and the tag on every contribution the plugin adds.
    pub id: &'static str,
    /// The plugin's own version, semver. Recorded in `session.created` so a stored
    /// session names the build it ran on.
    pub version: &'static str,
    /// The `servo-agent-sdk` major this plugin was built against; must equal
    /// [`API_VERSION`].
    pub api_version: u32,
    /// One line, for `servo plugin ls`.
    pub description: &'static str,
    /// Lower runs first, both for prompt contributions and for hooks. It orders a
    /// plugin's contributions against other plugins' and never reorders the static
    /// list the host loads.
    pub priority: i32,
    /// How many seconds this plugin's hooks get before the host gives up on them,
    /// when the plugin needs more than the host's default (a hook that waits on a
    /// child session is one). `<id>.hook_timeout_s` in config still overrides it.
    pub hook_timeout_s: Option<u64>,
    /// Settings a repository may only make stricter than the owner left them.
    pub narrow: &'static [NarrowRule],
}

/// How a project layer may change one setting declared by a plugin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NarrowCheck {
    /// A numeric cap. A project may leave it unset, lower it, or add one where
    /// the owner left none; it may not raise it or remove it.
    Limit,
    /// A safeguard that is on unless turned off. A project may leave it on or
    /// turn it on; it may not turn it off while the effective value is on.
    DefaultOn,
}

/// One setting's narrowing check, named by its dotted path inside the plugin's
/// config block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NarrowRule {
    /// Dotted path below the plugin id, for example `limits.requests`.
    pub key: &'static str,
    /// The check the host applies to project layers.
    pub check: NarrowCheck,
}

impl NarrowRule {
    /// A numeric cap that a project may only lower or set where none is set.
    #[must_use]
    pub const fn limit(key: &'static str) -> Self {
        Self {
            key,
            check: NarrowCheck::Limit,
        }
    }

    /// A setting that defaults on and that a project may not turn off.
    #[must_use]
    pub const fn default_on(key: &'static str) -> Self {
        Self {
            key,
            check: NarrowCheck::DefaultOn,
        }
    }
}

impl Manifest {
    /// A manifest for a plugin written against this crate, at the default priority.
    ///
    /// `api_version` is filled from [`API_VERSION`] rather than written out at each
    /// call site, so the one value a plugin cannot know by itself is never stale.
    #[must_use]
    pub fn new(id: &'static str, version: &'static str, description: &'static str) -> Self {
        Self {
            id,
            version,
            api_version: API_VERSION,
            description,
            priority: 0,
            hook_timeout_s: None,
            narrow: &[],
        }
    }

    /// The same manifest, with hooks that get `seconds` before the host gives up
    /// on them instead of the host's default.
    #[must_use]
    pub fn with_hook_timeout_s(mut self, seconds: u64) -> Self {
        self.hook_timeout_s = Some(seconds);
        self
    }

    /// The same manifest, declaring which settings a project layer may not
    /// loosen.
    #[must_use]
    pub fn with_narrow(mut self, narrow: &'static [NarrowRule]) -> Self {
        self.narrow = narrow;
        self
    }

    /// Whether `id` is a shape a manifest may use: `^[a-z][a-z0-9]*(_[a-z0-9]+)*$`,
    /// 2 to 32 characters.
    ///
    /// Lower-case words joined by single underscores, the whole thing starting with
    /// a letter. The id is a top-level config key (`<id>`), and config keys are
    /// underscore-separated everywhere else (`api_key_env`, `deny_behavior`), so a
    /// plugin's own block reads like the rest of the file. Underscores also keep it
    /// something a person can type on a command line without quoting it. Command
    /// names, slash names, and frontend ids stay hyphenated: they are typed, not
    /// configured.
    #[must_use]
    pub fn is_valid_id(id: &str) -> bool {
        if !(2..=32).contains(&id.len()) {
            return false;
        }
        if !id.starts_with(|c: char| c.is_ascii_lowercase()) {
            return false;
        }
        id.split('_').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
    }
}

impl fmt::Display for Manifest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.id, self.version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_manifest_targets_this_api() {
        let manifest = Manifest::new("jobs", "0.0.0", "background jobs");
        assert_eq!(manifest.api_version, API_VERSION);
        assert_eq!(manifest.priority, 0, "the default orders nothing");
    }

    #[test]
    fn a_manifest_declares_no_hook_timeout_unless_asked_to() {
        let plain = Manifest::new("jobs", "0.0.0", "background jobs");
        assert_eq!(plain.hook_timeout_s, None, "the host default applies");

        let slow = plain.with_hook_timeout_s(120);
        assert_eq!(slow.hook_timeout_s, Some(120));
        assert_eq!(slow.id, "jobs", "the rest is untouched");
    }

    #[test]
    fn a_manifest_declares_no_narrowing_unless_asked_to() {
        let plain = Manifest::new("jobs", "0.0.0", "background jobs");
        assert!(plain.narrow.is_empty());
        const RULES: &[NarrowRule] = &[NarrowRule::limit("limits.requests")];
        let narrowed = plain.with_narrow(RULES);
        assert!(std::ptr::eq(narrowed.narrow, RULES));
        assert_eq!(narrowed.narrow[0].key, "limits.requests");
        assert_eq!(narrowed.narrow[0].check, NarrowCheck::Limit);
        assert_eq!(
            NarrowRule::default_on("guard").check,
            NarrowCheck::DefaultOn
        );
    }

    #[test]
    fn ids_are_lower_case_config_keys() {
        for good in [
            "core",
            "jobs",
            "context_files",
            "a1",
            "abcdefghijklmnopqrstuvwxyz_12345",
        ] {
            assert!(Manifest::is_valid_id(good), "{good} should be usable");
        }
        for bad in [
            "",
            "a",
            "Core",
            "agents-md",
            "_jobs",
            "1jobs",
            "jobs_",
            "jobs__md",
            "jobs md",
            "abcdefghijklmnopqrstuvwxyz_123456",
        ] {
            assert!(!Manifest::is_valid_id(bad), "{bad} should be refused");
        }
    }

    #[test]
    fn the_longest_valid_id_is_thirty_two_characters() {
        assert!(Manifest::is_valid_id(&"a".repeat(32)));
        assert!(!Manifest::is_valid_id(&"a".repeat(33)));
    }

    #[test]
    fn display_names_the_version_with_the_id() {
        assert_eq!(Manifest::new("core", "1.2.3", "").to_string(), "core 1.2.3");
    }
}
