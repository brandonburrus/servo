//! Who a plugin is, and which version of the contract it targets.

use std::borrow::Cow;
use std::fmt;

/// The major version of `servo-agent-plugin-sdk` a plugin is written against.
///
/// A plugin states this in its [`Manifest`] and the host refuses a mismatch at
/// startup. The trait signatures and wire types *are* the contract, so a plugin
/// built against another major was compiled against different ones; the
/// alternative to refusing it is a build that links and then contributes
/// something the host reads wrong.
///
/// This is the SDK-owned authority for plugin compatibility: the host compares
/// a manifest against [`negotiate_api_version`], never against a copy of this
/// number kept in another crate.
pub const API_VERSION: u32 = 3;

/// The oldest `servo-agent-plugin-sdk` major this host still accepts.
///
/// Schema v3 moved assistant messages to ordered content blocks and added
/// reasoning-token usage, so API 2 is refused until a compatibility shim
/// exists. Negotiation still checks the range rather than only equality, so a
/// future major may keep the previous major compatible by lowering this floor
/// without changing call sites.
pub const MIN_API_VERSION: u32 = 3;

/// Why a plugin's declared SDK major is incompatible with this host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ApiVersionError {
    /// The plugin targets a major this host no longer accepts.
    PluginTooOld {
        /// The major the plugin declared.
        plugin: u32,
        /// The oldest major this host accepts.
        min: u32,
    },
    /// The plugin targets a major newer than this host implements.
    PluginTooNew {
        /// The major the plugin declared.
        plugin: u32,
        /// The major this host implements.
        host: u32,
    },
}

impl ApiVersionError {
    /// One-line problem statement naming the plugin and both versions.
    #[must_use]
    pub fn problem(&self, plugin_id: &str) -> String {
        match self {
            Self::PluginTooOld { plugin, min } => format!(
                "the {plugin_id} plugin targets servo-agent-plugin-sdk {plugin}, but this servo requires at least {min}"
            ),
            Self::PluginTooNew { plugin, host } => format!(
                "the {plugin_id} plugin targets servo-agent-plugin-sdk {plugin}, newer than this servo's {host}"
            ),
        }
    }

    /// What the person can do about the mismatch.
    #[must_use]
    pub const fn hint(&self) -> &'static str {
        match self {
            Self::PluginTooOld { min, .. } => match *min {
                3 => "rebuild the plugin against servo-agent-plugin-sdk 3",
                _ => "rebuild the plugin against the servo-agent-plugin-sdk this servo ships",
            },
            Self::PluginTooNew { .. } => {
                "upgrade servo or rebuild the plugin against the servo-agent-plugin-sdk this servo ships"
            }
        }
    }

    /// The plugin major the mismatch was about.
    #[must_use]
    pub const fn plugin(&self) -> u32 {
        match self {
            Self::PluginTooOld { plugin, .. } | Self::PluginTooNew { plugin, .. } => *plugin,
        }
    }
}

impl fmt::Display for ApiVersionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PluginTooOld { plugin, min } => write!(
                f,
                "servo-agent-plugin-sdk {plugin} is older than the minimum supported {min}"
            ),
            Self::PluginTooNew { plugin, host } => write!(
                f,
                "servo-agent-plugin-sdk {plugin} is newer than this host's {host}"
            ),
        }
    }
}

impl std::error::Error for ApiVersionError {}

/// Whether a plugin declaring `plugin` was built against a compatible SDK major.
///
/// # Errors
///
/// Returns the specific direction of mismatch: a plugin older than
/// [`MIN_API_VERSION`] or newer than [`API_VERSION`].
pub fn negotiate_api_version(plugin: u32) -> Result<(), ApiVersionError> {
    if plugin < MIN_API_VERSION {
        return Err(ApiVersionError::PluginTooOld {
            plugin,
            min: MIN_API_VERSION,
        });
    }
    if plugin > API_VERSION {
        return Err(ApiVersionError::PluginTooNew {
            plugin,
            host: API_VERSION,
        });
    }
    Ok(())
}

/// The manifest's contribution priority, distinct from
/// [`HookPhase`](crate::HookPhase). It orders prompt blocks, commands,
/// providers, executors, and frontends registered by different plugins against
/// each other; lower runs first and ties break by plugin id. Hooks order by
/// their [`HookPhase`](crate::HookPhase) and then plugin id, and context
/// policies compose explicitly through
/// [`ContextPolicy::wraps`](crate::ContextPolicy::wraps), not by this value.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(transparent)]
pub struct PluginPriority(i32);

impl PluginPriority {
    /// The default priority.
    pub const DEFAULT: Self = Self(0);
    /// Wrap a numeric priority.
    #[must_use]
    pub const fn new(value: i32) -> Self {
        Self(value)
    }
    /// The numeric value.
    #[must_use]
    pub const fn get(self) -> i32 {
        self.0
    }
}

impl From<i32> for PluginPriority {
    fn from(value: i32) -> Self {
        Self(value)
    }
}

impl PartialEq<i32> for PluginPriority {
    fn eq(&self, other: &i32) -> bool {
        self.0 == *other
    }
}

impl PartialOrd<i32> for PluginPriority {
    fn partial_cmp(&self, other: &i32) -> Option<std::cmp::Ordering> {
        self.0.partial_cmp(other)
    }
}

impl fmt::Display for PluginPriority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// A plugin's identity, and the priority its contributions run at.
///
/// It owns what it says, so a host can read one from another process as well as
/// from a plugin it links.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct Manifest {
    /// Unique id, `^[a-z][a-z0-9-]{1,31}$`. It is the top-level config key (`<id>`),
    /// the name the log uses, and the tag on every contribution the plugin adds.
    pub id: Cow<'static, str>,
    /// The plugin's own version, semver. Recorded in `session.created` so a stored
    /// session names the build it ran on.
    pub version: Cow<'static, str>,
    /// The `servo-agent-plugin-sdk` major this plugin was built against; checked with
    /// [`negotiate_api_version`].
    pub api_version: u32,
    /// One line, for `servo plugin ls`.
    pub description: Cow<'static, str>,
    /// Lower runs first for prompt contributions, commands, providers, executors,
    /// and frontends. It orders a plugin's contributions against other plugins'
    /// and never reorders the static list the host loads. Hooks use
    /// [`HookPhase`](crate::HookPhase); context policies declare their own
    /// wrapping.
    pub priority: PluginPriority,
    /// How many seconds this plugin's hooks get before the host gives up on them,
    /// when the plugin needs more than the host's default (a hook that waits on a
    /// child session is one). `<id>.hook_timeout_s` in config still overrides it.
    pub hook_timeout_s: Option<u64>,
    /// Settings a repository may only make stricter than the owner left them.
    pub narrow: Cow<'static, [NarrowRule]>,
    /// What the plugin keeps for a session that can go while the conversation stays.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extras: Vec<Extra>,
    /// The plugin reads what was said in the owner's other sessions, which `servo plugin ls`
    /// and `/plugin` say of it. It informs, and does not confine a plugin.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reads_sessions: bool,
}

/// Files a plugin keeps for a session, which the host may remove to free disk space.
///
/// The host removes them from a session that nobody has open, without asking the
/// plugin, which may be turned off. So a plugin has to work when they are gone: it
/// starts over, and tells the person what is missing where they look for it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct Extra {
    /// What `session.storage.trim` calls it, in the shape of [`Manifest::is_valid_id`].
    pub name: Cow<'static, str>,
    /// The files and folders, each relative to the plugin's own folder of the session
    /// (`SessionHandle::plugin_dir`). They go together.
    pub paths: Vec<Cow<'static, str>>,
}

impl Extra {
    /// Files and folders that the person knows as `name`.
    #[must_use]
    pub fn new(name: &'static str, paths: &[&'static str]) -> Self {
        Self {
            name: Cow::Borrowed(name),
            paths: paths.iter().copied().map(Cow::Borrowed).collect(),
        }
    }
}

/// How a project layer may change one setting declared by a plugin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum NarrowCheck {
    /// A numeric cap. A project may leave it unset, lower it, or add one where
    /// the owner left none; it may not raise it or remove it.
    Limit,
    /// A safeguard that is on unless turned off. A project may leave it on or
    /// turn it on; it may not turn it off while the effective value is on.
    DefaultOn,
    /// A setting only the owner may make. A project that sets it, to whatever
    /// value, is refused.
    UserOnly,
    /// A map from names to `"allow"` or `"deny"`. A project may deny, and do nothing else.
    DenyOnly,
    /// A setting only a project may make, because it is about that project. A user layer
    /// that sets it, to whatever value, is refused.
    ProjectOnly,
}

/// One setting's narrowing check, named by its dotted path inside the plugin's
/// config block.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct NarrowRule {
    /// Dotted path below the plugin id, for example `limits.requests`.
    pub key: Cow<'static, str>,
    /// The check the host applies to project layers, or to user layers for
    /// [`ProjectOnly`](NarrowCheck::ProjectOnly).
    pub check: NarrowCheck,
    /// For a [`Limit`](NarrowCheck::Limit), the cap that holds when no layer sets
    /// one. A rule without it lets a project set any number where the owner set
    /// none, which is right only for a cap that is off by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<u64>,
}

impl NarrowRule {
    /// A numeric cap that a project may only lower or set where none is set.
    #[must_use]
    pub const fn limit(key: &'static str) -> Self {
        Self {
            key: Cow::Borrowed(key),
            check: NarrowCheck::Limit,
            default: None,
        }
    }

    /// A numeric cap that is `default` unless set, which a project may only lower.
    #[must_use]
    pub const fn limit_from(key: &'static str, default: u64) -> Self {
        Self {
            key: Cow::Borrowed(key),
            check: NarrowCheck::Limit,
            default: Some(default),
        }
    }

    /// A setting that defaults on and that a project may not turn off.
    #[must_use]
    pub const fn default_on(key: &'static str) -> Self {
        Self {
            key: Cow::Borrowed(key),
            check: NarrowCheck::DefaultOn,
            default: None,
        }
    }

    /// A setting a project may not make at all.
    #[must_use]
    pub const fn user_only(key: &'static str) -> Self {
        Self {
            key: Cow::Borrowed(key),
            check: NarrowCheck::UserOnly,
            default: None,
        }
    }

    /// A map from names to `"allow"` or `"deny"`, in which a project may only deny.
    #[must_use]
    pub const fn deny_only(key: &'static str) -> Self {
        Self {
            key: Cow::Borrowed(key),
            check: NarrowCheck::DenyOnly,
            default: None,
        }
    }

    /// A setting only a project may make.
    #[must_use]
    pub const fn project_only(key: &'static str) -> Self {
        Self {
            key: Cow::Borrowed(key),
            check: NarrowCheck::ProjectOnly,
            default: None,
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
            id: Cow::Borrowed(id),
            version: Cow::Borrowed(version),
            api_version: API_VERSION,
            description: Cow::Borrowed(description),
            priority: PluginPriority::DEFAULT,
            hook_timeout_s: None,
            narrow: Cow::Borrowed(&[]),
            extras: Vec::new(),
            reads_sessions: false,
        }
    }

    /// Whether this manifest targets an SDK major this build accepts.
    ///
    /// # Errors
    ///
    /// Returns [`ApiVersionError`] when the declared major is outside the
    /// supported range.
    pub fn compatibility(&self) -> Result<(), ApiVersionError> {
        negotiate_api_version(self.api_version)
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
        self.narrow = Cow::Borrowed(narrow);
        self
    }

    /// The same manifest, of a plugin that reads the owner's other sessions.
    #[must_use]
    pub fn with_reads_sessions(mut self) -> Self {
        self.reads_sessions = true;
        self
    }

    /// The same manifest, declaring what the host may remove from a stored session to
    /// free disk space.
    #[must_use]
    pub fn with_extras(mut self, extras: &[Extra]) -> Self {
        self.extras = extras.to_vec();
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
mod tests;
