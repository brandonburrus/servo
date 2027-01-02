//! What a session and the app that shows its canvases say to each other.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// This client can show canvases, for as long as it is connected or until it takes that back.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OfferCanvases {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_withdrawn: bool,
}

/// Who made a canvas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CanvasKind {
    /// The model wrote it as a file.
    #[default]
    Page,
    /// It came with a plugin.
    Plugin,
}

/// One canvas of the session, or one that a plugin can open.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CanvasFacts {
    pub name: String,
    #[serde(default)]
    pub kind: CanvasKind,
    pub title: String,
    /// The name of its icon, as the app's list of icons has it. An app that has none of that
    /// name shows its usual one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Whether the owner chose that icon.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_own_icon: bool,
    /// What it is for, in one line, of a plugin's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// How often its page was replaced, from 1. 0 for one that was never open.
    pub version: u64,
    /// The versions of a page that are still there, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub versions: Vec<u64>,
    /// Whether it has a tab.
    pub is_open: bool,
    /// The sites that the owner lets this page load from, by host. A plugin's has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sites: Vec<String>,
}

/// The canvases of the session. It is also sent whenever one of them is not what it was.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Canvases {
    /// In the order they were first opened, and then what plugins have.
    pub canvases: Vec<CanvasFacts>,
}

impl Canvases {
    #[must_use]
    pub fn new(canvases: Vec<CanvasFacts>) -> Self {
        Self { canvases }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListCanvases {}

/// Read what a canvas shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadCanvas {
    pub name: String,
    /// An older version of a page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u64>,
}

impl ReadCanvas {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: None,
        }
    }
}

/// The page of a canvas, which runs only in a frame that reaches nothing, or nothing but its
/// own address.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CanvasPage {
    pub version: u64,
    pub html: String,
    /// Where the page is, in place of `html`, when it comes from a server of its plugin. The host
    /// passes on to that server what is sent here, and it is on the computer of the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// The canvas's own copy of Servo's styles, which go before those of the page. A page that
    /// wants none, and that of a plugin, has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub styles: Option<String>,
    /// The diagrams that were drawn for it, as SVG by their text.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub drawings: BTreeMap<String, String>,
    /// What the page kept for the next time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<Value>,
    /// What its plugin gave it to show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    /// The sites that it may load from: those that the owner let it, and those of the config. Each
    /// is a host, or `*.` and a name for all below it, and is reached with `https` alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sites: Vec<String>,
}

/// The owner lets a page load from `site`, for as long as the session exists. The page can send
/// there whatever it holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AllowCanvasSite {
    pub name: String,
    /// A whole host name, such as `cdn.jsdelivr.net`.
    pub site: String,
}

impl AllowCanvasSite {
    #[must_use]
    pub fn new(name: impl Into<String>, site: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            site: site.into(),
        }
    }
}

/// Keep what a page wants to have the next time it is shown. Nothing drops it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct KeepForCanvas {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<Value>,
}

impl KeepForCanvas {
    #[must_use]
    pub fn new(name: impl Into<String>, saved: Option<Value>) -> Self {
        Self {
            name: name.into(),
            saved,
        }
    }
}

/// Keep a diagram that the app drew for a canvas, so that it stays as it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct KeepDrawing {
    pub name: String,
    /// What the diagram was drawn from.
    pub text: String,
    pub svg: String,
}

impl KeepDrawing {
    #[must_use]
    pub fn new(name: impl Into<String>, text: impl Into<String>, svg: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            text: text.into(),
            svg: svg.into(),
        }
    }
}

/// The owner gives a canvas another icon.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SetCanvasIcon {
    pub name: String,
    /// Without one it has the icon again that the model or its plugin gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

impl SetCanvasIcon {
    #[must_use]
    pub fn new(name: impl Into<String>, icon: Option<String>) -> Self {
        Self {
            name: name.into(),
            icon,
        }
    }
}

/// The page of a plugin's canvas runs one of its actions. Nobody is asked about it, because the
/// plugin could do it without.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CallCanvas {
    pub name: String,
    pub action: String,
    #[serde(default)]
    pub input: Value,
}

impl CallCanvas {
    #[must_use]
    pub fn new(name: impl Into<String>, action: impl Into<String>, input: Value) -> Self {
        Self {
            name: name.into(),
            action: action.into(),
            input,
        }
    }
}

/// What an action came to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CanvasCalled {
    #[serde(default)]
    pub result: Value,
}

impl CanvasCalled {
    #[must_use]
    pub fn new(result: Value) -> Self {
        Self { result }
    }
}

/// The owner opens a canvas, as with the + of the side panel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OpenCanvas {
    pub name: String,
}

/// The owner closes the tab of a canvas. What was in it stays, so it can be opened again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CloseCanvas {
    pub name: String,
}

/// Show this version of a canvas, and answer once it is drawn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DrawCanvas {
    pub name: String,
    pub version: u64,
}

impl DrawCanvas {
    #[must_use]
    pub fn new(name: impl Into<String>, version: u64) -> Self {
        Self {
            name: name.into(),
            version,
        }
    }
}

/// What came of showing a canvas.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
#[non_exhaustive]
pub struct CanvasDrawn {
    /// Whether the session is in view, so that the owner can see it.
    pub is_shown: bool,
    /// What went wrong in the page so far, in its own words.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
    /// The sites that it wanted to load from and may not.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub wants: Vec<String>,
}

/// Read what the owner sees in a canvas.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LookAtCanvas {
    pub name: String,
}

impl LookAtCanvas {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
#[non_exhaustive]
pub struct CanvasSeen {
    /// The text of the page, when it is there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
    /// The sites that it wanted to load from and may not.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub wants: Vec<String>,
    /// The last lines that it wrote to its console.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub log: Vec<String>,
}

/// The plugin of a canvas has something new for its page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CanvasData {
    pub name: String,
    pub data: Value,
}

impl CanvasData {
    #[must_use]
    pub fn new(name: impl Into<String>, data: Value) -> Self {
        Self {
            name: name.into(),
            data,
        }
    }
}
