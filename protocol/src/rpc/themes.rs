//! The themes whose colors an app can take.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// List the themes that change the colors of an app.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListThemes {}

impl ListThemes {
    #[must_use]
    pub fn new() -> Self {
        Self {}
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ThemeFiles {
    /// Where the owner's theme files are, whether or not the folder is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
    /// The built-in ones with high contrast, then the owner's by name.
    pub themes: Vec<ThemeColors>,
}

impl ThemeFiles {
    #[must_use]
    pub fn new(folder: Option<PathBuf>, themes: Vec<ThemeColors>) -> Self {
        Self { folder, themes }
    }
}

/// The colors that a theme has beside those of `dark` or `light`, each as `#rrggbb`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ThemeColors {
    pub name: String,
    /// Whether it is for a light page.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub light: bool,
    /// Its file, unless it is built in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub roles: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub code: BTreeMap<String, String>,
    /// What only an app has.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub app: BTreeMap<String, String>,
    /// Why its file cannot be used. Then it has no colors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ThemeColors {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_light => light: bool,
        with_path => path: Option<PathBuf>,
        with_page => page: Option<String>,
        with_roles => roles: BTreeMap<String, String>,
        with_code => code: BTreeMap<String, String>,
        with_app => app: BTreeMap<String, String>,
        with_error => error: Option<String>,
    );
}
