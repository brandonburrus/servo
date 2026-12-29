//! The owner's Agent Plugins, for the settings of an app. The code calls them packages.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::packages::{
    ListedPackage, PackageAbout, PackageDifference, PackageListing, PackageSetting,
};

/// Ask which Agent Plugins are installed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListPackages {}

/// Every installed Agent Plugin, by name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct InstalledPackages {
    pub packages: Vec<PackageListing>,
}

impl InstalledPackages {
    #[must_use]
    pub fn new(packages: Vec<PackageListing>) -> Self {
        Self { packages }
    }
}

/// Fetch what `source` names, for the owner to look at. Nothing of it runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FindPackage {
    /// As `servo plugin add` takes it: a repository, an address, or a folder.
    pub source: String,
    /// Which one of a list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The folder that a source like `./mine` is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl FindPackage {
    #[must_use]
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            name: None,
            cwd: None,
        }
    }

    with_fields!(
        with_name => name: Option<String>,
        with_cwd => cwd: Option<PathBuf>,
    );
}

/// What a source led to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum PackageFinding {
    /// One Agent Plugin, which can be approved.
    One(Box<SeenPackage>),
    /// A list. Each is found by its name, with the same source.
    Several { packages: Vec<ListedPackage> },
}

/// A version of an Agent Plugin that Servo fetched and that waits for the owner's yes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SeenPackage {
    /// Names exactly this version, for an [`ApprovePackage`]. It is good once, and only for the
    /// last few that were found.
    pub seen: String,
    pub about: PackageAbout,
}

impl SeenPackage {
    #[must_use]
    pub fn new(seen: impl Into<String>, about: PackageAbout) -> Self {
        Self {
            seen: seen.into(),
            about,
        }
    }
}

/// Look for the version that an installed Agent Plugin may have now. One whose files were
/// changed gets those back that were approved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FindPackageUpdate {
    pub name: String,
    /// The newest one, whatever the days that a version has to have been known.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub latest: bool,
}

impl FindPackageUpdate {
    #[must_use]
    pub fn new(name: impl Into<String>, latest: bool) -> Self {
        Self {
            name: name.into(),
            latest,
        }
    }
}

/// What a look for another version came to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum PackageUpdateFinding {
    /// It has the version it would get.
    Current,
    /// It is held to a tag or a commit.
    Held {
        at: String,
    },
    /// There is a newer one, which it may have from this day on, such as `2026-12-20`.
    TooYoung {
        from: String,
    },
    Ready(Box<SeenPackageUpdate>),
}

/// A newer version that waits for the owner's yes, and what is different in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SeenPackageUpdate {
    /// As [`SeenPackage::seen`].
    pub seen: String,
    pub about: PackageAbout,
    pub difference: PackageDifference,
}

impl SeenPackageUpdate {
    #[must_use]
    pub fn new(
        seen: impl Into<String>,
        about: PackageAbout,
        difference: PackageDifference,
    ) -> Self {
        Self {
            seen: seen.into(),
            about,
            difference,
        }
    }
}

/// Install exactly what the owner has just seen and said yes to. Its servers and hooks run
/// outside the sandbox from the next session on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ApprovePackage {
    pub seen: String,
    /// The variables of Servo's environment that it may read, of those it names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<String>,
    /// Whether npm or Bun may fetch the packages in [`PackageAbout::npm`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub install_packages: bool,
}

impl ApprovePackage {
    #[must_use]
    pub fn new(seen: impl Into<String>) -> Self {
        Self {
            seen: seen.into(),
            variables: Vec::new(),
            install_packages: false,
        }
    }

    with_fields!(
        with_variables => variables: Vec<String>,
        with_install_packages => install_packages: bool,
    );
}

/// Change one setting of an installed Agent Plugin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ChangePackage {
    pub name: String,
    pub setting: PackageSetting,
}

impl ChangePackage {
    #[must_use]
    pub fn new(name: impl Into<String>, setting: PackageSetting) -> Self {
        Self {
            name: name.into(),
            setting,
        }
    }
}

/// Remove an Agent Plugin and its settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RemovePackage {
    pub name: String,
    /// Whether what its programs have saved goes too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub saved: bool,
}

impl RemovePackage {
    #[must_use]
    pub fn new(name: impl Into<String>, saved: bool) -> Self {
        Self {
            name: name.into(),
            saved,
        }
    }
}
