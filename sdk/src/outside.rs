//! What the owner lets a project's programs do beyond what the model's commands may.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::HostContext;

/// The programs of projects that the owner runs outside the sandbox, by project folder.
///
/// It is a setting for the user config alone. Whether a name stands for a program or for a
/// configured entry is up to the plugin that reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct OutsideSandbox(BTreeMap<String, Vec<String>>);

impl OutsideSandbox {
    /// Whether the owner named `entry` for the project that `host` is in. A linked worktree
    /// counts as the checkout that lists it.
    #[must_use]
    pub fn has(&self, host: &HostContext, entry: &str) -> bool {
        let Some(project) = host.project_identity() else {
            return false;
        };
        self.0.iter().any(|(folder, entries)| {
            entries.iter().any(|named| named == entry) && is(folder, project, host.home())
        })
    }

    /// The first folder that is neither absolute nor starts with `~/`.
    #[must_use]
    pub fn unusable(&self) -> Option<&str> {
        let usable = |folder: &str| folder.starts_with("~/") || Path::new(folder).is_absolute();
        self.0.keys().map(String::as_str).find(|it| !usable(it))
    }
}

/// Whether the config's `folder` is `project`, whose path is canonical.
fn is(folder: &str, project: &Path, home: Option<&Path>) -> bool {
    let folder = match (folder.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        (Some(_), None) => return false,
        (None, _) => PathBuf::from(folder),
    };
    folder == project || folder.canonicalize().is_ok_and(|folder| folder == project)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(json: &str) -> OutsideSandbox {
        serde_json::from_str(json).expect("the setting is read")
    }

    #[test]
    fn an_entry_counts_only_in_the_project_it_is_named_for() {
        let host = HostContext::new()
            .with_home("/home/ada")
            .with_project("/home/ada/work/api", true);
        for (setting, counts) in [
            (r#"{"~/work/api": ["db"]}"#, true),
            (r#"{"/home/ada/work/api": ["db"]}"#, true),
            (r#"{"~/work/api": ["other"]}"#, false),
            (r#"{"~/work": ["db"]}"#, false),
            (r#"{"~/work/other": ["db"]}"#, false),
            ("{}", false),
        ] {
            assert_eq!(named(setting).has(&host, "db"), counts, "{setting}");
        }
        assert!(!named(r#"{"/": ["db"]}"#).has(&HostContext::new(), "db"));
    }

    #[test]
    fn a_linked_worktree_has_what_its_checkout_has() {
        let host = HostContext::new()
            .with_project("/trees/api/fix", true)
            .with_main_checkout("/work/api");

        assert!(named(r#"{"/work/api": ["db"]}"#).has(&host, "db"));
        assert!(!named(r#"{"/trees/api/fix": ["db"]}"#).has(&host, "db"));
    }

    #[test]
    fn a_link_to_the_project_names_it() {
        let dir = tempfile::tempdir().expect("a folder");
        let real = dir.path().canonicalize().expect("a real path");
        let link = real.join("link");
        std::fs::create_dir(real.join("api")).expect("a project");
        std::os::unix::fs::symlink(real.join("api"), &link).expect("a link");
        let host = HostContext::new().with_project(real.join("api"), true);

        let setting = format!(r#"{{"{}": ["db"]}}"#, link.display());

        assert!(named(&setting).has(&host, "db"));
    }

    #[test]
    fn a_folder_has_to_be_a_whole_path() {
        assert_eq!(named(r#"{"/a": [], "~/b": []}"#).unusable(), None);
        assert_eq!(named(r#"{"/a": [], "work": []}"#).unusable(), Some("work"));
    }
}
