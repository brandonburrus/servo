//! The owner's widgets, for the settings of an app.

use serde::{Deserialize, Serialize};

use crate::WidgetPlace;
use crate::protocol::{QuestionLine, QuestionSection};

/// Ask which widgets the owner has. None is started.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListWidgets {}

/// The widgets of the owner.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OwnWidgets {
    /// Those that were on once, in that order, and then the others by name.
    pub widgets: Vec<OwnWidget>,
    /// Why no widget runs on this machine, when none can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
}

impl OwnWidgets {
    #[must_use]
    pub fn new(widgets: Vec<OwnWidget>) -> Self {
        Self {
            widgets,
            unavailable: None,
        }
    }

    with_fields!(with_unavailable => unavailable: Option<String>);
}

/// Whether a widget is on, or why it is not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum OwnWidgetState {
    On,
    Off,
    /// Its files are not those that the owner said yes to.
    Changed,
    /// It never was on.
    New,
    /// Its files can't be used.
    Broken,
}

/// One widget of the owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OwnWidget {
    pub name: String,
    pub state: OwnWidgetState,
    /// What it is for. Empty for one whose files can't be used.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// Why its files can't be used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// Where its line stands, for one that has a line and that the owner has turned on once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<WidgetPlace>,
    /// What it shows, reads, reaches, and runs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facts: Vec<QuestionLine>,
    /// Whether the owner said yes to all but their messages and what commands print.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub without_messages: bool,
}

impl OwnWidget {
    #[must_use]
    pub fn new(name: impl Into<String>, state: OwnWidgetState) -> Self {
        Self {
            name: name.into(),
            state,
            about: String::new(),
            problem: None,
            place: None,
            facts: Vec::new(),
            without_messages: false,
        }
    }

    with_fields!(
        with_about => about: String,
        with_problem => problem: Option<String>,
        with_place => place: Option<WidgetPlace>,
        with_facts => facts: Vec<QuestionLine>,
        with_without_messages => without_messages: bool,
    );
}

/// Try a widget, and read what the owner has to know before it is on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LookAtWidget {
    pub name: String,
}

impl LookAtWidget {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

/// What to ask the owner before a widget is on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WidgetOffer {
    /// Names its files as they are now, for [`TurnOnWidget`].
    pub digest: String,
    pub title: String,
    /// What it draws and may do, or what is different.
    pub lines: Vec<QuestionLine>,
    /// Its whole program, or what is different in it.
    pub sections: Vec<QuestionSection>,
    /// Whether the owner said yes to other files before, so that this is about the changes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_changed: bool,
    /// Whether it reads messages or what commands print, which the owner can leave out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_private: bool,
}

impl WidgetOffer {
    #[must_use]
    pub fn new(
        digest: impl Into<String>,
        title: impl Into<String>,
        lines: Vec<QuestionLine>,
        sections: Vec<QuestionSection>,
    ) -> Self {
        Self {
            digest: digest.into(),
            title: title.into(),
            lines,
            sections,
            is_changed: false,
            is_private: false,
        }
    }

    with_fields!(
        with_is_changed => is_changed: bool,
        with_is_private => is_private: bool,
    );

    /// Every text of it that comes from the widget.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let sections = self.sections.iter_mut().flat_map(|section| {
            let lines = section.lines.iter_mut().flat_map(QuestionLine::texts_mut);
            std::iter::once(&mut section.title).chain(lines)
        });
        let lines = self.lines.iter_mut().flat_map(QuestionLine::texts_mut);
        lines.chain(sections)
    }
}

/// Turn a widget on whose owner has seen its [`WidgetOffer`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TurnOnWidget {
    pub name: String,
    /// The files that they saw. Others are refused.
    pub digest: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub without_messages: bool,
}

impl TurnOnWidget {
    #[must_use]
    pub fn new(name: impl Into<String>, digest: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            digest: digest.into(),
            without_messages: false,
        }
    }

    with_fields!(with_without_messages => without_messages: bool);
}

/// Change a widget that was on once. What is left out stays as it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SetWidget {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<WidgetPlace>,
}

impl SetWidget {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            on: None,
            place: None,
        }
    }

    with_fields!(
        with_on => on: Option<bool>,
        with_place => place: Option<WidgetPlace>,
    );
}

/// Delete a widget with everything that it saved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RemoveWidget {
    pub name: String,
}

impl RemoveWidget {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}
