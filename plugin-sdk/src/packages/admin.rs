//! Looking at, installing, updating, and removing the owner's packages from a session.
//!
//! An install and an update each take two steps: the host fetches a version and says what is
//! in it, and [`PackageOffer::install`] puts exactly that in place. Everything a package
//! says of itself is somebody else's text, so a surface shows it as such.

use crate::protocol::packages::{
    ListedPackage, PackageAbout, PackageDifference, PackageListing, PackageSetting,
};
use std::fmt;
use std::path::Path;

use async_trait::async_trait;

use crate::Result;

/// A version of a package that was fetched and waits for the owner's yes. Dropping it
/// removes what was fetched.
#[async_trait]
pub trait PackageOffer: Send + Sync {
    fn about(&self) -> &PackageAbout;

    /// Put it in place, with what `answers` says that it may have.
    async fn install(self: Box<Self>, answers: PackageAnswers) -> Result<()>;
}

/// What the owner said to the questions of an install.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackageAnswers {
    /// The variables of the environment that it may read.
    pub variables: Vec<String>,
    /// Whether the npm packages in [`PackageAbout::npm`] may be fetched.
    pub npm: bool,
}

impl PackageAnswers {
    #[must_use]
    pub fn new(variables: Vec<String>, npm: bool) -> Self {
        Self { variables, npm }
    }
}

/// What a source led to.
#[derive(Debug)]
#[non_exhaustive]
pub enum PackageFound {
    One(Box<dyn PackageOffer>),
    Several(Box<dyn PackageShelf>),
}

impl fmt::Debug for dyn PackageOffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PackageOffer")
            .field(&self.about().name)
            .finish()
    }
}

/// The packages of one list. Dropping it removes what was fetched.
#[async_trait]
pub trait PackageShelf: Send + Sync {
    fn packages(&self) -> &[ListedPackage];

    /// The one that the list calls `name`, which is fetched when it is in another repository.
    async fn open(&self, name: &str) -> Result<Box<dyn PackageOffer>>;
}

impl fmt::Debug for dyn PackageShelf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = self.packages().iter().map(|listed| &listed.about.name);
        f.debug_list().entries(names).finish()
    }
}

/// What a look for another version came to.
#[derive(Debug)]
#[non_exhaustive]
pub enum PackageUpdate {
    /// It has the version it would get.
    Current,
    /// It is held to this tag or commit.
    Held(String),
    /// There is a newer one, which it may have from this day on.
    TooYoung(String),
    Ready(Box<dyn PackageOffer>, Box<PackageDifference>),
}

/// The owner's packages. Only a person uses it, so a host refuses a command that the model
/// ran.
#[async_trait]
pub trait PackageAdmin: Send + Sync + 'static {
    /// Every installed package, by name.
    async fn packages(&self) -> Result<Vec<PackageListing>>;

    /// Fetch what `source` names, as `servo plugin add` takes it, for the owner to look at. A
    /// folder is relative to `cwd`, and `name` picks one of a list. Nothing of it runs.
    async fn find_package(
        &self,
        source: &str,
        name: Option<&str>,
        cwd: &Path,
    ) -> Result<PackageFound>;

    /// Look for the version that `name` may have now, or for the newest one with `latest`.
    /// One whose files were changed gets those back that were approved.
    async fn find_update(&self, name: &str, latest: bool) -> Result<PackageUpdate>;

    async fn change_package(&self, name: &str, setting: PackageSetting) -> Result<()>;

    /// Remove `name` and its settings, and with `saved` also what its programs have saved.
    async fn remove_package(&self, name: &str, saved: bool) -> Result<()>;
}
