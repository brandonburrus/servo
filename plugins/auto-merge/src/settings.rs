//! What `auto_merge` is configured with, and what the owner chose for a pull request.

#[cfg(feature = "schema")]
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use servo_agent_sdk::{Error, NarrowRule, PluginConfig, Result, Role};

/// The plugin id, which is also the config entry it is switched off under.
pub(crate) const ID: &str = "auto_merge";

/// Each of them has Servo change GitHub with the owner's login, which no project decides.
pub(crate) const NARROW: &[NarrowRule] = &[
    NarrowRule::user_only("conflicts"),
    NarrowRule::user_only("ci"),
    NarrowRule::user_only("comments"),
    NarrowRule::user_only("resolve"),
    NarrowRule::user_only("reply"),
    NarrowRule::user_only("merge"),
    NarrowRule::user_only("limits"),
];

/// Who merges a pull request once nothing is in the way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(rename_all = "lowercase")]
pub(crate) enum Merge {
    None,
    #[default]
    Ask,
    Auto,
}

impl Merge {
    pub(crate) const ALL: [Self; 3] = [Self::None, Self::Ask, Self::Auto];

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Ask => "ask",
            Self::Auto => "auto",
        }
    }

    pub(crate) fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|merge| merge.name() == name)
    }

    /// The color of its name. `auto` stands out, since it goes on without the owner.
    pub(crate) const fn tone(self) -> Role {
        match self {
            Self::None => Role::Dim,
            Self::Ask => Role::Accent,
            Self::Auto => Role::Warn,
        }
    }

    pub(crate) const fn note(self) -> &'static str {
        match self {
            Self::None => "Servo tells you once everything is ready and doesn't merge",
            Self::Ask => "Servo asks you once everything is ready and merges the PR for you",
            Self::Auto => "Servo merges once everything is ready, without asking",
        }
    }
}

/// What Servo does about a pull request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Settings {
    pub(crate) conflicts: bool,
    pub(crate) ci: bool,
    pub(crate) comments: bool,
    pub(crate) resolve: bool,
    pub(crate) reply: bool,
    pub(crate) merge: Merge,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            conflicts: true,
            ci: true,
            comments: true,
            resolve: true,
            reply: false,
            merge: Merge::Ask,
        }
    }
}

impl Settings {
    /// Nothing at all, for words that each turn on what they name.
    pub(crate) const NOTHING: Self = Self {
        conflicts: false,
        ci: false,
        comments: false,
        resolve: false,
        reply: false,
        merge: Merge::None,
    };

    /// Whether a comment is resolved once it is fixed.
    pub(crate) const fn resolves(self) -> bool {
        self.comments && self.resolve
    }

    /// Whether a comment is answered once it is fixed.
    pub(crate) const fn replies(self) -> bool {
        self.comments && self.reply
    }

    /// What it does, for a sentence that ends with it: `fixes failed checks, doesn't merge`.
    pub(crate) fn says(self) -> String {
        let fixes: Vec<&str> = [
            (self.conflicts, "merge conflicts"),
            (self.ci, "failed checks"),
            (self.comments, "review comments"),
        ]
        .into_iter()
        .filter_map(|(on, name)| on.then_some(name))
        .collect();
        let merges = match self.merge {
            Merge::None => "doesn't merge",
            Merge::Ask => "asks before merging",
            Merge::Auto => "merges once it is ready",
        };
        match fixes.as_slice() {
            [] => merges.to_owned(),
            [one] => format!("fixes {one}, {merges}"),
            [first, last] => format!("fixes {first} and {last}, {merges}"),
            [first, middle @ .., last] => {
                format!("fixes {first}, {} and {last}, {merges}", middle.join(", "))
            }
        }
    }
}

/// How far Servo goes before it asks the owner to look.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Limits {
    /// How many fixes Servo makes before it pauses.
    #[cfg_attr(feature = "schema", schemars(range(min = 1)))]
    pub(crate) fixes: u32,
    /// What its fixes may cost together, in US dollars.
    #[cfg_attr(feature = "schema", schemars(range(min = 0)))]
    pub(crate) cost: f64,
    /// How many times it tries to fix the same check.
    #[cfg_attr(feature = "schema", schemars(range(min = 1)))]
    pub(crate) same_check: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            fixes: 5,
            cost: 10.0,
            same_check: 3,
        }
    }
}

/// The block as written. A key that is not there was not chosen yet.
#[derive(Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Raw {
    /// Whether Servo fixes merge conflicts of a pull request that auto-merge is on for.
    #[cfg_attr(feature = "schema", schemars(extend("default" = true)))]
    conflicts: Option<bool>,
    /// Whether it fixes failed checks.
    #[cfg_attr(feature = "schema", schemars(extend("default" = true)))]
    ci: Option<bool>,
    /// Whether it fixes review comments.
    #[cfg_attr(feature = "schema", schemars(extend("default" = true)))]
    comments: Option<bool>,
    /// Whether it resolves a review comment once it is fixed.
    #[cfg_attr(feature = "schema", schemars(extend("default" = true)))]
    resolve: Option<bool>,
    /// Whether it replies to a review comment with what was done.
    #[cfg_attr(feature = "schema", schemars(extend("default" = false)))]
    reply: Option<bool>,
    /// Whether it leaves the merge to you, asks you first, or merges by itself.
    #[cfg_attr(feature = "schema", schemars(extend("default" = "ask")))]
    merge: Option<Merge>,
    /// When it pauses and asks you to look.
    limits: Limits,
}

/// What the config says.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Config {
    /// What a pull request starts with, once the owner has chosen it.
    pub(crate) defaults: Option<Settings>,
    pub(crate) limits: Limits,
}

impl Config {
    /// # Errors
    ///
    /// A setting that the plugin does not have, or a value that it cannot have.
    pub(crate) fn read(config: &PluginConfig) -> Result<Self> {
        let raw: Raw = config.parse()?;
        let Limits {
            fixes,
            cost,
            same_check,
        } = raw.limits;
        for (name, number) in [("fixes", fixes), ("same_check", same_check)] {
            if number == 0 {
                return Err(Error::Invalid(format!(
                    "{ID}.limits.{name} is 0, and has to be 1 or more"
                )));
            }
        }
        if !cost.is_finite() || cost < 0.0 {
            return Err(Error::Invalid(format!(
                "{ID}.limits.cost is {cost}, and has to be 0 or more"
            )));
        }
        let chosen = raw.merge.is_some()
            || [raw.conflicts, raw.ci, raw.comments, raw.resolve, raw.reply]
                .iter()
                .any(Option::is_some);
        let other = Settings::default();
        let defaults = chosen.then(|| Settings {
            conflicts: raw.conflicts.unwrap_or(other.conflicts),
            ci: raw.ci.unwrap_or(other.ci),
            comments: raw.comments.unwrap_or(other.comments),
            resolve: raw.resolve.unwrap_or(other.resolve),
            reply: raw.reply.unwrap_or(other.reply),
            merge: raw.merge.unwrap_or(other.merge),
        });
        Ok(Self {
            defaults,
            limits: raw.limits,
        })
    }
}

#[cfg(test)]
mod tests;
