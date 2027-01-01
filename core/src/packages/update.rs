//! Bringing an installed package to another version, in the same two steps as installing one.
//!
//! A version is taken only once Servo has known it for a while, unless the owner asks for the
//! newest. That is counted from when Servo first saw it, because whoever makes a commit
//! chooses the date in it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::Sha256Hex;
use servo_agent_plugin_sdk::json::sorted;

use super::compare::Compared;
use super::contents::{self, Approvable, Contents};
use super::files::{self, FileChanges};
use super::install::{Candidate, Held, find_again};
use super::record::{self, At, Installed, Listed, Origin, Places};
use super::source::Address;
use super::{PackageError, PackagesConfig, Ref, git, node};

/// The most versions that are remembered of one package.
const MANY: usize = 400;

/// A version that Servo has seen at the head of what a package follows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Seen {
    /// From [`version_of`].
    version: Sha256Hex,
    commit: String,
    /// The commit in the repository that the list leads to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    elsewhere: Option<String>,
    /// What it calls itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    number: Option<String>,
    /// When it was first seen, in RFC 3339.
    at: String,
}

impl Seen {
    /// When it is `age` old, which one with a time that cannot be read never is.
    fn from(&self, age: SignedDuration) -> Timestamp {
        let at = self.at.parse::<Timestamp>().ok();
        let from = at.and_then(|at| at.checked_add(age).ok());
        from.unwrap_or(Timestamp::MAX)
    }
}

/// What a look for another version of a package came to.
#[derive(Debug)]
pub enum Update {
    /// It has the version it would get.
    Current,
    /// The owner held it to a tag or a commit.
    Pinned,
    /// There is a newer one, which it may have from then on.
    TooYoung(Timestamp),
    Ready(Box<Newer>),
}

/// Another version of an installed package, which waits for the owner's answer. Dropping it
/// removes what was fetched.
#[derive(Debug)]
pub struct Newer {
    installed: Installed,
    candidate: Candidate,
    before: Option<Contents>,
    files: FileChanges,
    /// Whether it needs the npm packages that are there already.
    keeps_dependencies: bool,
}

/// What identifies a version of a package: its files, and what a list says of it. A commit
/// that changes neither is no other version.
fn version_of(
    digest: &Sha256Hex,
    entry: Option<&Map<String, Value>>,
    origin: &Origin,
) -> Sha256Hex {
    let place = place_of(origin);
    let whole = json!({
        "digest": digest,
        "entry": entry,
        "folder": place.map(|(folder, _)| folder),
        "address": place.and_then(|(_, address)| address),
    });
    crate::hash::sha256_hex(sorted(whole).to_string().as_bytes())
}

/// The folder and the other repository that a list leads to.
fn place_of(origin: &Origin) -> Option<(&str, Option<&str>)> {
    let Origin::Repository { listed, .. } = origin else {
        return None;
    };
    let Listed {
        folder, elsewhere, ..
    } = listed.as_ref()?;
    let address = elsewhere.as_ref().map(|it| it.address.as_str());
    Some((folder, address))
}

/// Look for the version that `installed` may have now, or for the newest one with `latest`.
///
/// Nothing of it runs, and nothing is installed. A package whose files are not the ones that
/// were approved gets those back first. It waits for git, so call it where blocking is
/// allowed.
///
/// # Errors
///
/// It cannot be fetched, or is no package any more.
pub fn look(
    home: &Path,
    config: &PackagesConfig,
    installed: &Installed,
    latest: bool,
    now: Timestamp,
) -> Result<Update, PackageError> {
    let places = Places::new(home);
    let copy = places.copy(&installed.name, &installed.digest);
    let intact = files::fingerprint(&copy, Some(&installed.brought))
        .is_ok_and(|now| now.sha256 == installed.digest);
    let ready = |candidate| {
        let newer = Newer::new(&places, installed, candidate, intact)?;
        Ok(Update::Ready(Box::new(newer)))
    };
    let (address, at, commit, listed) = match &installed.origin {
        Origin::Folder(folder) => {
            let candidate = Candidate::of_folder(&places, folder, installed.entry.as_ref())?;
            return match intact && candidate.digest() == &installed.digest {
                true => Ok(Update::Current),
                false => ready(candidate),
            };
        }
        Origin::Repository {
            address,
            at,
            commit,
            listed,
        } => (Address::stored(address)?, at, commit, listed.as_ref()),
    };
    git::check_installed()?;
    let name = listed.map(|listed| listed.name.as_str());
    if !intact {
        let elsewhere = listed.and_then(|listed| listed.elsewhere.as_ref());
        let held = Held {
            elsewhere: elsewhere.map(|elsewhere| elsewhere.commit.as_str()),
            by_owner: true,
        };
        let at = Ref::Commit(commit.clone());
        let mut candidate = find_again(&places, &address, &at, name, Some((commit, held)))?;
        if candidate.digest() != &installed.digest {
            return Err(PackageError::new(
                format!(
                    "the files that you approved for {} could not be fetched again",
                    installed.name
                ),
                format!(
                    "remove it with servo plugin rm {}, and add it again",
                    installed.name
                ),
            ));
        }
        candidate.set_origin(installed.origin.clone());
        return ready(candidate);
    }
    let follows = match at {
        At::Default(_) => Ref::Default,
        At::Branch(branch) => Ref::Branch(branch.clone()),
        At::Tag(_) | At::Commit => return Ok(Update::Pinned),
    };
    let head = find_again(&places, &address, &follows, name, None)?;
    let version = head.version();
    let seen = note(&places, installed, &head, &version, now)?;
    if version == installed.version_id() {
        return Ok(Update::Current);
    }
    if latest {
        return ready(head);
    }
    let days = config.min_age_days(&installed.name);
    let age = SignedDuration::from_hours(24 * i64::from(days));
    for old_enough in seen.iter().rev().filter(|seen| seen.from(age) <= now) {
        if old_enough.version == version {
            return ready(head);
        }
        let held = Held {
            elsewhere: old_enough.elsewhere.as_deref(),
            by_owner: false,
        };
        let held = Some((old_enough.commit.as_str(), held));
        // One that is not there any more was taken back, so the one before it counts.
        if let Ok(candidate) = find_again(&places, &address, &follows, name, held)
            && candidate.version() == old_enough.version
        {
            return ready(candidate);
        }
    }
    let first = seen
        .iter()
        .map(|seen| seen.from(age))
        .filter(|from| *from > now)
        .min();
    Ok(first.map_or(Update::Current, Update::TooYoung))
}

/// Write down that `head` is the version `version` of what `installed` follows, and answer
/// every version since the installed one that is known, the newest last.
fn note(
    places: &Places,
    installed: &Installed,
    head: &Candidate,
    version: &Sha256Hex,
    now: Timestamp,
) -> Result<Vec<Seen>, PackageError> {
    let Origin::Repository { commit, listed, .. } = head.origin() else {
        return Ok(Vec::new());
    };
    let elsewhere = listed.as_ref().and_then(|listed| listed.elsewhere.as_ref());
    record::change(places, |packages| {
        let package = same(packages, installed)?;
        package.checked_at = Some(now.to_string());
        package.waits = false;
        let known = package
            .seen
            .iter()
            .position(|seen| seen.version == *version);
        if *version == installed.version_id() {
            // What came between was taken back.
            package.seen.clear();
        } else if let Some(known) = known {
            package.seen.truncate(known + 1);
        } else {
            package.seen.push(Seen {
                version: version.clone(),
                commit: commit.clone(),
                elsewhere: elsewhere.map(|elsewhere| elsewhere.commit.clone()),
                number: head.contents().version.clone(),
                at: now.to_string(),
            });
            let too_many = package.seen.len().saturating_sub(MANY);
            package.seen.drain(..too_many);
        }
        Ok(package.seen.clone())
    })
}

/// The entry of `installed` in the record, when nobody changed it meanwhile.
fn same<'a>(
    packages: &'a mut [Installed],
    installed: &Installed,
) -> Result<&'a mut Installed, PackageError> {
    let mut packages = packages.iter_mut();
    let found = packages.find(|package| {
        package.name == installed.name
            && package.digest == installed.digest
            && package.origin == installed.origin
    });
    found.ok_or_else(|| {
        PackageError::new(
            format!("{} was changed or removed meanwhile", installed.name),
            "try again",
        )
    })
}

impl Installed {
    fn version_id(&self) -> Sha256Hex {
        version_of(&self.digest, self.entry.as_ref(), &self.origin)
    }

    /// The newest version that a look has found since the installed one: what it calls
    /// itself, and when Servo first saw it.
    #[must_use]
    pub fn newest(&self) -> Option<(Option<&str>, Timestamp)> {
        let newest = self.seen.last()?;
        Some((newest.number.as_deref(), newest.at.parse().ok()?))
    }

    /// Whether the last look by itself found a version that needs the owner's yes.
    #[must_use]
    pub fn waits(&self) -> bool {
        self.waits
    }
}

impl Candidate {
    fn version(&self) -> Sha256Hex {
        version_of(self.digest(), self.entry(), self.origin())
    }
}

impl Newer {
    fn new(
        places: &Places,
        installed: &Installed,
        candidate: Candidate,
        intact: bool,
    ) -> Result<Self, PackageError> {
        let copy = places.copy(&installed.name, &installed.digest);
        let entry = installed.entry.as_ref();
        let before = intact.then(|| contents::read(&copy, &installed.name, entry).ok());
        let files = files::changes(&copy, &installed.brought, &candidate.folder());
        let files = files.map_err(|error| {
            PackageError::new(
                format!(
                    "the files of {} could not be compared: {error}",
                    installed.name
                ),
                "try again",
            )
        })?;
        let needed = candidate.contents().dependencies.as_ref();
        let keeps_dependencies = installed.dependencies_installed == Some(true)
            && copy.join("node_modules").is_dir()
            && needed
                .is_some_and(|needed| node::needs_the_same(&copy, &candidate.folder(), needed));
        Ok(Self {
            installed: installed.clone(),
            candidate,
            before: before.flatten(),
            files,
            keeps_dependencies,
        })
    }

    /// What is installed now.
    #[must_use]
    pub fn installed(&self) -> &Installed {
        &self.installed
    }

    /// The version that would take its place.
    #[must_use]
    pub fn candidate(&self) -> &Candidate {
        &self.candidate
    }

    /// What is in the installed version, or `None` when its files are not the ones that were
    /// approved.
    #[must_use]
    pub fn before(&self) -> Option<&Contents> {
        self.before.as_ref()
    }

    /// Whether this is the approved version again, whose files were changed.
    #[must_use]
    pub fn restores(&self) -> bool {
        self.before.is_none() && *self.candidate.digest() == self.installed.digest
    }

    #[must_use]
    pub fn files(&self) -> &FileChanges {
        &self.files
    }

    /// How each of [`files`](Self::files) differs, as git compares them.
    ///
    /// # Errors
    ///
    /// Git is missing or failed.
    pub fn compare(&self) -> Result<Vec<Compared>, PackageError> {
        let old = (self.candidate.places()).copy(&self.installed.name, &self.installed.digest);
        let new = self.candidate.folder();
        let scratch = new.with_file_name("compared");
        super::compare::compare(&scratch, &old, &new, &self.files).map_err(|problem| {
            PackageError::new(
                format!("the files could not be compared: {problem}"),
                "try again",
            )
        })
    }

    /// Whether it needs npm packages that are not there yet.
    #[must_use]
    pub fn needs_packages(&self) -> bool {
        self.candidate.contents().dependencies.is_some() && !self.keeps_dependencies
    }

    /// Whether the owner has to see it first, because it changes what runs outside the
    /// sandbox, what that is given, or where it comes from.
    #[must_use]
    pub fn needs_owner(&self) -> bool {
        let Some(before) = &self.before else {
            return true;
        };
        let after = self.candidate.contents();
        let approved = |part: &Approvable| {
            self.installed.approved.iter().any(|known| match part.kind {
                // Its name is only its place among the others.
                "hook" => known.is_as(part),
                _ => known == part,
            })
        };
        let runs = |part: &Approvable| matches!(part.kind, "mcp" | "hook" | "program" | "harness");
        let names: BTreeSet<&String> = before.variables.keys().collect();
        after.is_empty()
            || after.name != self.installed.name
            || after.format != before.format
            || place_of(self.candidate.origin()) != place_of(&self.installed.origin)
            || after
                .approvable()
                .iter()
                .any(|part| runs(part) && !approved(part))
            || after.variables.keys().any(|name| !names.contains(name))
            || (self.needs_packages() && !self.same_dependencies(before))
    }

    /// Whether it lists the npm packages that the installed version lists, which the owner
    /// may have left out.
    fn same_dependencies(&self, before: &Contents) -> bool {
        self.installed.dependencies_installed == Some(false)
            && before.dependencies == self.candidate.contents().dependencies
    }

    /// Install the npm or Bun packages that it needs, which the owner has to have allowed.
    ///
    /// # Errors
    ///
    /// As for [`Candidate::install_dependencies`].
    pub fn install_dependencies(
        &mut self,
        env: &BTreeMap<String, String>,
    ) -> Result<(), PackageError> {
        self.candidate.install_dependencies(env)
    }

    /// Put it in the place of the installed version, with the parts that were shown.
    ///
    /// A session that runs keeps the version it has.
    ///
    /// # Errors
    ///
    /// It has another name, the package was changed or removed meanwhile, or the servo home
    /// cannot be written.
    pub fn install(self) -> Result<Installed, PackageError> {
        let old = self.installed;
        let name = &self.candidate.contents().name;
        if *name != old.name {
            return Err(PackageError::new(
                format!("{} is called {name} now", old.name),
                format!(
                    "remove it with servo plugin rm {}, and add it again",
                    old.name
                ),
            ));
        }
        let places = self.candidate.places().clone();
        if self.keeps_dependencies {
            let from = places.copy(&old.name, &old.digest).join("node_modules");
            let to = self.candidate.folder().join("node_modules");
            files::copy_tree(&from, &to).map_err(|error| {
                PackageError::new(
                    format!(
                        "the npm packages of {} could not be kept: {error}",
                        old.name
                    ),
                    "check the free space of the servo home",
                )
            })?;
        }
        let version = self.candidate.version();
        let (candidate, mut new) = self.candidate.approved()?;
        new.installed_at.clone_from(&old.installed_at);
        new.updated_at = Some(Timestamp::now().to_string());
        let new = record::change(&places, |packages| {
            let package = same(packages, &old)?;
            candidate.put_in_place(&new)?;
            let taken = package.seen.iter().position(|seen| seen.version == version);
            new.seen = match taken {
                Some(taken) => package.seen.split_off(taken + 1),
                // The approved version again has the same ones after it.
                None if version == old.version_id() => std::mem::take(&mut package.seen),
                None => Vec::new(),
            };
            new.checked_at = package.checked_at.take();
            *package = new.clone();
            Ok(new)
        })?;
        // Only now, so that the record never names a copy that is gone.
        super::install::sweep_old(&places, &new.name);
        Ok(new)
    }
}

/// What became of a package that Servo looked at by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ByItself {
    Updated(String),
    /// Its update needs the owner's yes.
    Waits(String),
}

/// Update each package that the owner lets update by itself.
///
/// What fails is left for the next time, without a word: nobody asked for it now.
#[must_use]
pub fn update_by_itself(home: &Path, config: &PackagesConfig, now: Timestamp) -> Vec<ByItself> {
    let places = Places::new(home);
    let installed = match record::exists(&places) {
        true => record::read(&places).unwrap_or_default(),
        false => Vec::new(),
    };
    let updates = |package: &Installed| {
        config.updates_by_itself(&package.name)
            && !config.is_disabled(&package.name)
            && matches!(package.origin, Origin::Repository { .. })
    };
    let mut done = Vec::new();
    for package in installed.into_iter().filter(updates) {
        let Ok(Update::Ready(newer)) = look(home, config, &package, false, now) else {
            continue;
        };
        if !newer.needs_owner() {
            if newer.install().is_ok() {
                done.push(ByItself::Updated(package.name));
            }
        } else if !newer.restores() {
            let _ = record::change(&places, |packages| {
                same(packages, &package)?.waits = true;
                Ok(())
            });
            done.push(ByItself::Waits(package.name));
        }
    }
    done
}

#[cfg(test)]
mod tests;
