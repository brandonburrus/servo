//! Whether a glob the owner is still writing covers what a question asks about.

use std::path::Path;

use servo_agent_plugin_sdk::{GlobCheck, PathPlaces, PermissionItem, PermissionPattern};

use super::examine::Surroundings;
use super::policy::Allowed;

/// Hold `glob` against `item` as the next line is held against an answer.
pub(crate) fn check_glob(item: &PermissionItem, glob: &str, around: &Surroundings) -> GlobCheck {
    let pattern = match item.access {
        Some(access) => PermissionPattern::file(glob, access),
        None => PermissionPattern::command(glob),
    };
    match Allowed::read(&pattern) {
        Err(error) => GlobCheck::invalid(error.to_string()),
        Ok(Allowed::Command(glob)) => {
            GlobCheck::new(glob.covers(&item.words) && names_it(item, glob.as_str()))
        }
        Ok(Allowed::File(glob, _)) => {
            let places =
                PathPlaces::new(&around.checkout, around.home.as_deref(), &around.writable);
            match glob.resolve(&places) {
                Err(error) => GlobCheck::invalid(error.to_string()),
                Ok(matcher) => GlobCheck::new(
                    item.path
                        .as_deref()
                        .is_some_and(|path| matcher.is_match(Path::new(path))),
                ),
            }
        }
    }
}

/// A glob that names `cargo` does not allow `./x/cargo`, unless that is the file `cargo`
/// runs. The question found that out: only then does it suggest the short name.
fn names_it(item: &PermissionItem, glob: &str) -> bool {
    let has_path = |text: Option<&str>| {
        text.and_then(|text| text.split(' ').next())
            .is_some_and(|name| name.contains('/'))
    };
    let written = item.words.first().and_then(Option::as_deref);
    has_path(Some(glob)) || !has_path(written) || !has_path(item.suggested.as_deref())
}

#[cfg(test)]
mod tests;
