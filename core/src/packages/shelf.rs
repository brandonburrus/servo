//! A repository or a folder with several packages, kept while the owner looks for one.

use std::path::PathBuf;

use serde_json::{Map, Value};

use super::contents::{self, Contents};
use super::git::Fetched;
use super::install::{Candidate, Finding, Found, Scratch};
use super::list::{List, Place};
use super::record::Places;
use super::{Address, PackageError, Ref};

/// The most packages of a list that are read before one is opened.
const MOST: usize = 100;

/// The packages of a list. Dropping it removes what was fetched.
#[derive(Debug)]
pub struct Shelf {
    places: Places,
    list: List,
    from: From,
    /// Goes with the repository in it when this does.
    _scratch: Scratch,
}

#[derive(Debug)]
pub(super) enum From {
    Folder(PathBuf),
    Repository {
        fetched: Fetched,
        address: Address,
        at: Ref,
    },
}

/// One package of a list, before anything of it is installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    /// Its name in the list.
    pub name: String,
    pub version: Option<String>,
    pub description: Option<String>,
    pub author: Option<String>,
    pub inside: Inside,
}

/// What is known of what an [`Offer`] holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inside {
    Read(Box<Contents>),
    /// It is in another repository, which was not fetched.
    Elsewhere(String),
    /// It cannot be installed, and why.
    Refused(String),
    /// The list has more than are read at once.
    Unread,
}

impl Shelf {
    pub(super) fn new(places: Places, scratch: Scratch, list: List, from: From) -> Self {
        Self {
            places,
            list,
            from,
            _scratch: scratch,
        }
    }

    /// The names in the list, sorted.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.list.names()
    }

    /// Every package of the list with what is in it. It writes and reads the files of each, so
    /// call it where blocking is allowed.
    #[must_use]
    pub fn offers(&self) -> Vec<Offer> {
        let names = self.names().into_iter().enumerate();
        let offers = names.filter_map(|(at, name)| {
            let entry = self.list.find(&name)?;
            Some(self.offer(name, entry, at < MOST))
        });
        offers.collect()
    }

    fn offer(&self, name: String, entry: &Map<String, Value>, read: bool) -> Offer {
        let text = |key: &str| {
            let words: Vec<&str> = entry.get(key)?.as_str()?.split_whitespace().collect();
            (!words.is_empty()).then(|| words.join(" "))
        };
        let inside = match self.list.place(entry) {
            Err(error) => Inside::Refused(error.problem().to_owned()),
            Ok(Place::Elsewhere(place)) => Inside::Elsewhere(place.address.as_str().to_owned()),
            Ok(Place::Here(_)) if !read => Inside::Unread,
            Ok(Place::Here(_)) => match self.open(&name) {
                Ok(candidate) => Inside::Read(Box::new(candidate.contents().clone())),
                Err(error) => Inside::Refused(error.problem().to_owned()),
            },
        };
        let own = match &inside {
            Inside::Read(contents) => Some(contents),
            _ => None,
        };
        Offer {
            version: own
                .and_then(|own| own.version.clone())
                .or_else(|| text("version")),
            description: own
                .and_then(|own| own.description.clone())
                .or_else(|| text("description")),
            author: own
                .and_then(|own| own.author.clone())
                .or_else(|| contents::author(entry)),
            name,
            inside,
        }
    }

    /// The package that the list calls `name`, which is fetched when it is in another
    /// repository.
    ///
    /// # Errors
    ///
    /// As for [`find`](super::find).
    pub fn open(&self, name: &str) -> Result<Candidate, PackageError> {
        let finding = Finding::new(&self.places, Some(name))?;
        let found = match &self.from {
            From::Folder(folder) => finding.in_folder(folder)?,
            From::Repository {
                fetched,
                address,
                at,
            } => finding.in_repository(fetched, address, at)?,
        };
        match found {
            Found::Package(candidate) => Ok(*candidate),
            Found::List(_) => Err(PackageError::new(
                format!("the list has no plugin called {name}"),
                "try again",
            )),
        }
    }
}
