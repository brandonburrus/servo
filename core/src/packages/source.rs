//! What the owner names after `servo plugin add`: a repository, or a folder.

use std::fmt;
use std::path::{Path, PathBuf};

use reqwest::Url;

use super::PackageError;

/// Where a package comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Repository { address: Address, at: Ref },
    Folder(PathBuf),
}

/// The `https` address of a git repository, without a login in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address(String);

/// Which commit of a repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ref {
    /// The newest one of its default branch.
    Default,
    /// What a tag or a branch of this name has.
    Named(String),
    /// The newest one of this branch, whether or not a tag has the same name.
    Branch(String),
    /// This one, by its whole SHA.
    Commit(String),
}

impl Source {
    /// Read `written` as the owner typed it in `cwd`.
    pub fn parse(written: &str, cwd: &Path, home: Option<&Path>) -> Result<Self, PackageError> {
        if let Some(folder) = folder(written, cwd, home) {
            return folder.map(Self::Folder);
        }
        let refuse = |problem: String| {
            PackageError::new(
                format!("{written} is not something Servo can install from: {problem}"),
                "name owner/repo, an https address of a git repository, or a folder that starts \
                 with ./, / or ~/",
            )
        };
        // Whatever is in front of the path can hold an @ of its own, which is refused below.
        let path = match written.split_once("://") {
            Some((scheme, rest)) => scheme.len() + 3 + rest.find('/').unwrap_or(rest.len()),
            None => 0,
        };
        let (address, at) = match written[path..].split_once('@') {
            Some((before, at)) => (&written[..path + before.len()], Some(at)),
            None => (written, None),
        };
        let address = match address.contains("://") {
            true => Address::parse(address),
            false => Address::github(address),
        };
        Ok(Self::Repository {
            address: address.map_err(refuse)?,
            at: match at {
                Some(at) => Ref::named(at).map_err(refuse)?,
                None => Ref::Default,
            },
        })
    }
}

/// The folder that `written` names, when it is written as one.
fn folder(written: &str, cwd: &Path, home: Option<&Path>) -> Option<Result<PathBuf, PackageError>> {
    if let Some(below) = written
        .strip_prefix("~/")
        .or((written == "~").then_some(""))
    {
        return Some(home.map(|home| home.join(below)).ok_or_else(|| {
            PackageError::new(
                format!("{written} needs a home folder, and HOME is not set"),
                "write the whole path of the folder",
            )
        }));
    }
    let is_path = matches!(written, "." | "..")
        || ["./", "../", "/"]
            .iter()
            .any(|start| written.starts_with(start));
    is_path.then(|| Ok(cwd.join(written)))
}

impl Address {
    /// The repository `owner/repo` on GitHub.
    pub(super) fn github(written: &str) -> Result<Self, String> {
        let part = |part: &str| {
            !part.is_empty()
                && !part.starts_with(['-', '.'])
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        };
        match written.split_once('/') {
            Some((owner, repo)) if part(owner) && part(repo) => {
                let repo = repo.strip_suffix(".git").unwrap_or(repo);
                Ok(Self(format!("https://github.com/{owner}/{repo}")))
            }
            _ => Err(format!("{written} is not owner/repo")),
        }
    }

    pub(super) fn parse(written: &str) -> Result<Self, String> {
        let url = Url::parse(written).map_err(|error| error.to_string())?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err("the address has a login in it, which would be stored".to_owned());
        }
        if url.scheme() != "https" {
            return Err("only https addresses are fetched".to_owned());
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err("the address has a ? or a # in it".to_owned());
        }
        if url.path().trim_matches('/').is_empty() {
            return Err("the address has no repository in it".to_owned());
        }
        Ok(Self(url.as_str().trim_end_matches('/').to_owned()))
    }

    /// An address that the record of installed packages has.
    pub(super) fn stored(written: &str) -> Result<Self, PackageError> {
        #[cfg(any(test, feature = "testing"))]
        if written.starts_with("file://") {
            return Ok(Self(written.to_owned()));
        }
        Self::parse(written).map_err(|problem| {
            PackageError::new(
                format!("{written} cannot be fetched from: {problem}"),
                "remove the plugin, and add it again",
            )
        })
    }

    /// An address that a test serves from its own files, which no input can make.
    #[cfg(test)]
    pub(super) fn local(path: &Path) -> Self {
        Self(format!("file://{}", path.display()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The last part of it, for a package that has no name.
    pub(super) fn last(&self) -> &str {
        let last = self.0.rsplit('/').next().unwrap_or_default();
        last.strip_suffix(".git").unwrap_or(last)
    }
}

impl fmt::Display for Address {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Ref {
    /// What stands after the `@`, or in the `ref` of a list.
    pub(super) fn named(written: &str) -> Result<Self, String> {
        if let Some(commit) = whole_commit(written) {
            return Ok(Self::Commit(commit));
        }
        // One that reads like a shortened commit can be a tag or a branch, which only the
        // repository can say.
        check_ref(written)?;
        Ok(Self::Named(written.to_owned()))
    }
}

/// `written` as a whole commit: 40 hex digits, or 64 in a repository with SHA-256.
pub(super) fn whole_commit(written: &str) -> Option<String> {
    let hex = written.chars().all(|c| c.is_ascii_hexdigit());
    (hex && matches!(written.len(), 40 | 64)).then(|| written.to_ascii_lowercase())
}

/// Whether `written` reads like the start of a commit, which is not taken for one.
pub(super) fn shortened_commit(written: &str) -> bool {
    let hex = written.chars().all(|c| c.is_ascii_hexdigit());
    hex && (7..64).contains(&written.len())
}

/// The rules that git has for the name of a branch, and no more.
pub(super) fn check_ref(name: &str) -> Result<(), String> {
    let bad = name.is_empty()
        || name.len() > 200
        || name.starts_with(['-', '/'])
        || name.ends_with(['/', '.'])
        || name.contains("..")
        || name.contains("//")
        || name.contains("@{")
        || name == "@"
        || name
            .split('/')
            .any(|part| part.starts_with('.') || part.ends_with(".lock"))
        || name
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || "~^:?*[\\".contains(c));
    match bad {
        true => Err(format!("{name} cannot be the name of a branch or a tag")),
        false => Ok(()),
    }
}

#[cfg(test)]
mod tests;
