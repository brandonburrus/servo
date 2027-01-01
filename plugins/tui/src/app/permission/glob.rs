//! A glob the owner settles on before something is remembered.

use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::{
    CommandGlob, PathGlob, PathPlaces, PermissionAccess, PermissionItem, PermissionPattern, Result,
};

use crate::input::Input;

/// One glob, and the parts of the line it was suggested for.
pub(crate) struct Field {
    /// How the file is used, or nothing for a command.
    access: Option<PermissionAccess>,
    pub(crate) input: Input,
    /// Each part, by the name the box gives it.
    parts: Vec<(String, PermissionItem)>,
    pub(crate) fit: Fit,
}

/// How a glob stands to the parts it was suggested for, in the words the box says.
pub(crate) enum Fit {
    Covers(String),
    /// It would be remembered, and what is asked about now would be asked again.
    Misses(String),
    Invalid(String),
}

enum Glob {
    Command(CommandGlob),
    File(PathGlob, PermissionAccess),
}

impl Field {
    /// One field for each suggestion, with the parts that share one together.
    pub(super) fn all(parts: Vec<(String, PermissionItem)>, workspace: &Path) -> Vec<Self> {
        let mut fields: Vec<Self> = Vec::new();
        for (name, item) in parts {
            let Some(suggested) = item.suggested.clone() else {
                continue;
            };
            let known = fields
                .iter_mut()
                .find(|field| field.access == item.access && field.input.text() == suggested);
            match known {
                Some(field) => field.parts.push((name, item)),
                None => {
                    let mut input = Input::default();
                    input.insert(&suggested);
                    fields.push(Self {
                        access: item.access,
                        input,
                        parts: vec![(name, item)],
                        fit: Fit::Covers(String::new()),
                    });
                }
            }
        }
        for field in &mut fields {
            field.check(workspace);
        }
        fields
    }

    /// Read what is typed, and hold it against what it was suggested for.
    pub(super) fn check(&mut self, workspace: &Path) {
        self.fit = match self.glob() {
            Err(error) => Fit::Invalid(error.to_string()),
            Ok(glob) => match self
                .parts
                .iter()
                .find(|(_, item)| !glob.covers(item, workspace))
            {
                Some((name, _)) => Fit::Misses(format!("does not cover {name}")),
                None if self.parts.len() > 1 => {
                    let what = if self.access.is_some() {
                        "files"
                    } else {
                        "commands"
                    };
                    Fit::Covers(match self.parts.len() {
                        2 => format!("covers both {what}"),
                        count => format!("covers all {count} {what}"),
                    })
                }
                None => Fit::Covers(format!(
                    "covers {}",
                    self.parts.first().map_or("", |(name, _)| name.as_str())
                )),
            },
        };
    }

    /// The pattern as it is remembered, when it is one.
    pub(crate) fn pattern(&self) -> Option<PermissionPattern> {
        Some(match self.glob().ok()? {
            Glob::Command(glob) => PermissionPattern::command(glob.as_str()),
            Glob::File(glob, access) => PermissionPattern::file(glob.as_str(), access),
        })
    }

    fn glob(&self) -> Result<Glob> {
        let text = self.input.text();
        match self.access {
            None => CommandGlob::parse(text).map(Glob::Command),
            Some(access) => PathGlob::parse(text).map(|glob| Glob::File(glob, access)),
        }
    }
}

impl Glob {
    fn covers(&self, item: &PermissionItem, workspace: &Path) -> bool {
        match self {
            Self::Command(glob) => glob.covers(&item.words),
            Self::File(glob, _) => {
                // What the surface can say, not what decides: the session reads a
                // `**` glob against every folder its sandbox lets a command write,
                // and this only against the checkout.
                let checkout = checkout_of(workspace);
                let home = std::env::var_os("HOME").map(PathBuf::from);
                let places = PathPlaces::new(&checkout, home.as_deref(), &[]);
                item.path.as_deref().is_some_and(|path| {
                    glob.resolve(&places)
                        .is_ok_and(|matcher| matcher.is_match(Path::new(path)))
                })
            }
        }
    }
}

/// The root of the checkout that holds `workspace`, or `workspace` outside one.
fn checkout_of(workspace: &Path) -> PathBuf {
    workspace
        .ancestors()
        .find(|folder| folder.join(".git").exists())
        .unwrap_or(workspace)
        .to_path_buf()
}
