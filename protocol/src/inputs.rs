//! A form that a slash command puts before the person: named inputs, each with a type.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// What the person is asked to fill in, all of it at once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct InputForm {
    /// What kind of thing takes the inputs, capitalised and plural: `Workflows`.
    pub kind: String,
    /// Which of them it is, as a person reads it.
    pub title: String,
    pub inputs: Vec<FormInput>,
}

impl InputForm {
    #[must_use]
    pub fn new(kind: impl Into<String>, title: impl Into<String>, inputs: Vec<FormInput>) -> Self {
        Self {
            kind: kind.into(),
            title: title.into(),
            inputs,
        }
    }
}

/// One input of an [`InputForm`].
///
/// Every text of it may come from a file, so a frontend makes it safe to show.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FormInput {
    pub name: String,
    /// One line on what it is.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    #[serde(flatten)]
    pub takes: InputTakes,
    /// Whether it can be left empty.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    /// What it is when it is left empty, for the person to see.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// What it has already. Only one of [several](InputTakes::Several) has more than one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
    /// What is wrong with `values`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrong: Option<String>,
}

impl FormInput {
    #[must_use]
    pub fn new(name: impl Into<String>, about: impl Into<String>, takes: InputTakes) -> Self {
        Self {
            name: name.into(),
            about: about.into(),
            takes,
            optional: false,
            default: None,
            values: Vec::new(),
            wrong: None,
        }
    }

    /// Let it be left empty, and say what it is then.
    #[must_use]
    pub fn or(mut self, default: Option<String>) -> Self {
        self.optional = true;
        self.default = default;
        self
    }

    #[must_use]
    pub fn with_values(mut self, values: Vec<String>) -> Self {
        self.values = values;
        self
    }

    #[must_use]
    pub fn with_wrong(mut self, wrong: Option<String>) -> Self {
        self.wrong = wrong;
        self
    }

    /// Whether the form can be sent with this input as it is.
    #[must_use]
    pub fn is_settled(&self) -> bool {
        self.wrong.is_none() && (self.optional || !self.values.is_empty())
    }
}

/// What an input takes, which is how a frontend asks for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "takes", rename_all = "snake_case")]
#[non_exhaustive]
pub enum InputTakes {
    Text,
    Number,
    /// The path of a file, which may have an `@` before it.
    File,
    /// One of these words.
    Choice {
        choices: Vec<String>,
    },
    /// Any number of texts.
    Several,
}

/// What the person made of an [`InputForm`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FilledInputs {
    /// Whether they sent it. They backed out otherwise, and `values` is how far they were.
    pub sent: bool,
    /// The values of each input that has any, by its name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, Vec<String>>,
}

impl FilledInputs {
    #[must_use]
    pub const fn new(sent: bool, values: BTreeMap<String, Vec<String>>) -> Self {
        Self { sent, values }
    }
}
