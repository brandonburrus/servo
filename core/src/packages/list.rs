//! A list of packages: the `marketplace.json` of a repository.

use serde_json::{Map, Value};

use super::source::{Address, Ref, whole_commit};
use super::{PackageError, contents, files};

/// Where a repository can have one, the first that is there.
const PLACES: [&str; 2] = [
    ".claude-plugin/marketplace.json",
    ".agents/plugins/marketplace.json",
];

/// The packages that a repository offers.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct List {
    entries: Vec<Map<String, Value>>,
    /// The folder that a source without a `./` is in.
    folder: Option<String>,
}

/// Where the package of an entry is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// In the repository of the list, in this folder. Empty for its root.
    Here(String),
    /// In a repository of its own.
    Elsewhere(Elsewhere),
}

/// A repository that the entry of a list leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Elsewhere {
    pub(super) address: Address,
    pub(super) at: Ref,
    /// The commit that the entry holds it to.
    pub(super) commit: Option<String>,
    pub(super) folder: String,
}

fn broken(problem: &str) -> PackageError {
    PackageError::new(
        format!("the list of plugins could not be read: {problem}"),
        "report it to whoever publishes the list",
    )
}

impl List {
    /// The list of a repository whose files `read` opens, when it has one.
    pub(super) fn read(
        read: &dyn Fn(&str) -> Result<Option<String>, String>,
    ) -> Result<Option<Self>, PackageError> {
        for place in PLACES {
            let file = read(place)
                .and_then(|text| text.map(|text| contents::object(&text)).transpose())
                .map_err(|problem| broken(&format!("{place}: {problem}")))?;
            if let Some(file) = file {
                return Self::of(&file)
                    .map(Some)
                    .map_err(|problem| broken(&format!("{place}: {problem}")));
            }
        }
        Ok(None)
    }

    fn of(file: &Map<String, Value>) -> Result<Self, String> {
        let entries = file.get("plugins").and_then(Value::as_array);
        let entries = entries.ok_or("it has no list called plugins")?;
        let folder = file
            .get("metadata")
            .and_then(|metadata| metadata.get("pluginRoot"))
            .and_then(Value::as_str)
            .map(|folder| match folder.starts_with('.') {
                true => files::path_within(folder),
                false => files::path_within(&format!("./{folder}")),
            })
            .transpose()?;
        Ok(Self {
            // One that is broken does not take the others with it.
            entries: entries
                .iter()
                .filter_map(Value::as_object)
                .filter(|entry| entry.get("name").is_some_and(Value::is_string))
                .cloned()
                .collect(),
            folder,
        })
    }

    /// The names in it, sorted.
    pub(super) fn names(&self) -> Vec<String> {
        let names = self.entries.iter().filter_map(name_of);
        let mut names: Vec<String> = names.map(str::to_owned).collect();
        names.sort();
        names.dedup();
        names
    }

    pub(super) fn find(&self, name: &str) -> Option<&Map<String, Value>> {
        self.entries
            .iter()
            .find(|entry| name_of(entry) == Some(name))
    }

    /// Where the package of `entry` is.
    pub(super) fn place(&self, entry: &Map<String, Value>) -> Result<Place, PackageError> {
        self.placed(entry).map_err(|problem| {
            PackageError::new(
                format!(
                    "{} cannot be installed from that list: {problem}",
                    name_of(entry).unwrap_or_default()
                ),
                "Servo installs plugins from git repositories and from folders in them",
            )
        })
    }

    fn placed(&self, entry: &Map<String, Value>) -> Result<Place, String> {
        let source = match entry.get("source") {
            None => return Err("it does not say where it is".to_owned()),
            Some(Value::String(path)) => return self.here(path).map(Place::Here),
            Some(Value::Object(source)) => source,
            Some(_) => return Err("its source is not a path or an object".to_owned()),
        };
        let text = |key: &str| match source.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.as_str())),
            Some(_) => Err(format!("its {key} is not text")),
        };
        let kind = text("source")?.unwrap_or_default();
        let (address, folder) = match kind {
            "github" => {
                let repo = text("repo")?.ok_or("it has no repo")?;
                (Address::github(repo), String::new())
            }
            "url" => (
                Address::parse(text("url")?.ok_or("it has no url")?),
                String::new(),
            ),
            "git-subdir" => {
                let path = text("path")?.ok_or("it has no path")?;
                let path = match path.starts_with('.') {
                    true => files::path_within(path)?,
                    false => files::path_within(&format!("./{path}"))?,
                };
                // Written as `owner/repo` too.
                let url = text("url")?.ok_or("it has no url")?;
                (Address::parse(url).or_else(|_| Address::github(url)), path)
            }
            kind => return Err(format!("Servo does not have the source {kind}")),
        };
        let commit = text("sha")?.map(|sha| {
            whole_commit(sha).ok_or_else(|| format!("its sha {sha} is not a whole commit"))
        });
        Ok(Place::Elsewhere(Elsewhere {
            address: address?,
            at: match text("ref")? {
                Some(name) => Ref::named(name)?,
                None => Ref::Default,
            },
            commit: commit.transpose()?,
            folder,
        }))
    }

    /// The folder that `path` names in the repository of the list.
    fn here(&self, path: &str) -> Result<String, String> {
        if path == "." || path.starts_with("./") {
            return files::path_within(path);
        }
        // A bare name is one only below the folder that the list gives for those.
        match &self.folder {
            Some(folder) => {
                files::path_within(&format!("./{path}")).map(|path| files::join(folder, &path))
            }
            None => Err(format!("the path {path} does not start with ./")),
        }
    }
}

fn name_of(entry: &Map<String, Value>) -> Option<&str> {
    entry.get("name").and_then(Value::as_str)
}
