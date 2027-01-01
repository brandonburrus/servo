//! What a `widget.json` says.

use serde::Deserialize;
use servo_agent_plugin_sdk::{CommandSpec, HostPort, WidgetPlace};

/// The file that makes a folder a widget.
pub(crate) const FILE: &str = "widget.json";

/// The longest name of a widget.
const NAME_MOST: usize = 32;
/// The longest text of one line, such as what a widget is about.
const LINE_MOST: usize = 120;
const SITES_MOST: usize = 8;
const ARGS_MOST: usize = 16;
/// The longest time between two ticks, in seconds.
const EVERY_MOST: u64 = 24 * 60 * 60;

/// Something that a widget can want to know.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Reads {
    Project,
    Turns,
    Commands,
    Files,
    Usage,
    PullRequest,
    Costs,
    Messages,
    Output,
}

impl Reads {
    /// Whether the owner is asked about it by itself.
    pub(crate) const fn is_private(self) -> bool {
        matches!(self, Self::Messages | Self::Output)
    }

    /// What the owner reads for it, to go on in the middle of a sentence.
    pub(crate) const fn says(self) -> &'static str {
        match self {
            Self::Project => "this project",
            Self::Turns => "when a turn starts and ends",
            Self::Commands => "the name and exit code of each command",
            Self::Files => "which files a turn changed",
            Self::Usage => "the tokens and cost of this session",
            Self::PullRequest => "the pull request, as Servo knows it",
            Self::Costs => "what all sessions cost together",
            Self::Messages => "your messages and the replies",
            Self::Output => "each command and what it prints",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Slash {
    pub(crate) name: String,
    pub(crate) about: String,
}

/// A `widget.json` that can be used.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Manifest {
    pub(crate) about: String,
    pub(crate) run: Vec<String>,
    /// Where it would have its line stand.
    #[serde(default)]
    pub(crate) line: Option<WidgetPlace>,
    #[serde(default)]
    pub(crate) entry: bool,
    #[serde(default)]
    pub(crate) page: Option<String>,
    #[serde(default)]
    pub(crate) command: Option<Slash>,
    #[serde(default)]
    pub(crate) reads: Vec<Reads>,
    #[serde(default)]
    pub(crate) sites: Vec<String>,
    /// Seconds between two ticks.
    #[serde(default)]
    pub(crate) every: Option<u64>,
}

impl Manifest {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let mut manifest: Self =
            serde_json::from_str(text).map_err(|error| format!("{FILE}: {error}"))?;
        manifest.reads.sort_unstable();
        manifest.reads.dedup();
        manifest.check().map_err(|why| format!("{FILE}: {why}"))?;
        Ok(manifest)
    }

    fn check(&self) -> Result<(), String> {
        one_line("about", &self.about)?;
        if self.run.is_empty() || self.run[0].trim().is_empty() {
            return Err("`run` names no program".to_owned());
        }
        if self.run.len() > ARGS_MOST || self.run.iter().any(|word| word.contains('\0')) {
            return Err(format!("`run` takes at most {ARGS_MOST} words"));
        }
        let program = &self.run[0];
        if program.contains('/') && !program.starts_with('/') {
            return Err(format!(
                "`run` starts with {program}, which is neither the name of a program on the \
                 PATH nor a whole path. Start a script with what runs it, such as \
                 [\"sh\", \"main.sh\"]"
            ));
        }
        if let Some(page) = &self.page {
            one_line("page", page)?;
            if self.command.is_none() {
                return Err("a page needs a `command` that opens it".to_owned());
            }
        }
        if let Some(command) = &self.command {
            one_line("the `about` of the command", &command.about)?;
            if !CommandSpec::is_valid_spelling(&command.name) {
                return Err(format!(
                    "{:?} cannot be the name of a command: use lowercase letters, digits, and -",
                    command.name
                ));
            }
        }
        if self.line.is_none() && !self.entry && self.command.is_none() {
            return Err("it needs a `line`, an `entry`, or a `command`".to_owned());
        }
        if self.sites.len() > SITES_MOST {
            return Err(format!("`sites` takes at most {SITES_MOST} hosts"));
        }
        if let Some(site) = self.sites.iter().find(|site| !is_site(site)) {
            return Err(format!(
                "{site:?} is no site: give the host alone, such as status.example.com"
            ));
        }
        match self.every {
            Some(every) if !(1..=EVERY_MOST).contains(&every) => {
                Err(format!("`every` is from 1 to {EVERY_MOST} seconds"))
            }
            _ => Ok(()),
        }
    }

    /// Whether it wants to know something that the owner is asked about by itself.
    pub(crate) fn is_private(&self) -> bool {
        self.reads.iter().any(|reads| reads.is_private())
    }
}

/// A host by its full name, without wildcards, a port, or an address in numbers.
fn is_site(site: &str) -> bool {
    let is_name = site.len() <= 253
        && site.contains('.')
        && site.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        });
    let is_number = site
        .rsplit('.')
        .next()
        .is_some_and(|last| last.bytes().all(|byte| byte.is_ascii_digit()));
    is_name && !is_number && HostPort::parse(site).is_some()
}

fn one_line(what: &str, text: &str) -> Result<(), String> {
    let count = text.chars().count();
    if text.trim().is_empty() || count > LINE_MOST || text.chars().any(char::is_control) {
        return Err(format!(
            "{what} takes one line of 1 to {LINE_MOST} characters"
        ));
    }
    Ok(())
}

/// Whether `name` can be the name of a widget, and so of its folder.
pub(crate) fn check_name(name: &str) -> Result<(), String> {
    let fits = (1..=NAME_MOST).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    match fits {
        true => Ok(()),
        false => Err(format!(
            "{name:?} cannot be the name of a widget: use 1 to {NAME_MOST} lowercase letters, \
             digits, and -"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(extra: &str) -> Result<Manifest, String> {
        Manifest::parse(&format!(
            r#"{{"about":"Which version runs","run":["python3","main.py"]{extra}}}"#
        ))
    }

    #[test]
    fn a_whole_file_is_read() {
        let all = parsed(
            r#","line":"above_field","entry":true,"page":"Staging",
            "command":{"name":"staging","about":"Look at staging"},
            "reads":["output","project","project"],"sites":["status.example.com"],"every":30"#,
        )
        .unwrap();
        assert_eq!(all.line, Some(WidgetPlace::AboveField));
        assert_eq!(all.reads, [Reads::Project, Reads::Output]);
        assert!(all.is_private());
        assert_eq!(all.every, Some(30));
    }

    #[test]
    fn what_cannot_be_used_says_why() {
        for (extra, says) in [
            ("", "needs a `line`"),
            (r#","line":"middle""#, "unknown variant"),
            (r#","line":"top","colour":1"#, "unknown field"),
            (r#","entry":true,"page":"Files""#, "needs a `command`"),
            (
                r#","command":{"name":"A B","about":"x"}"#,
                "name of a command",
            ),
            (r#","entry":true,"sites":["*.example.com"]"#, "is no site"),
            (r#","entry":true,"sites":["127.0.0.1"]"#, "is no site"),
            (r#","entry":true,"sites":["example.com:22"]"#, "is no site"),
            (r#","entry":true,"every":0"#, "`every`"),
        ] {
            let why = parsed(extra).unwrap_err();
            assert!(why.contains(says), "{extra}: {why}");
        }
        let run =
            |run: &str| Manifest::parse(&format!(r#"{{"about":"x","entry":true,"run":{run}}}"#));
        assert!(run("[]").unwrap_err().contains("no program"));
        assert!(
            run(r#"["./main.sh"]"#)
                .unwrap_err()
                .contains("what runs it")
        );
        assert!(run(r#"["/bin/sh","main.sh"]"#).is_ok());
        let long = format!(
            r#"{{"about":"{}","entry":true,"run":["sh"]}}"#,
            "x".repeat(121)
        );
        assert!(Manifest::parse(&long).unwrap_err().contains("one line"));
    }

    #[test]
    fn a_name_is_one_that_a_folder_can_have() {
        for name in ["pr-checks", "a", "2048"] {
            assert!(check_name(name).is_ok(), "{name}");
        }
        for name in ["", "-x", "..", "a/b", "Staging", "ä", &"x".repeat(33)] {
            assert!(check_name(name).is_err(), "{name}");
        }
    }
}
