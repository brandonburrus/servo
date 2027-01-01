//! `/<skill-name> [args]`: a person invoking a skill by name. What it takes after
//! the name is the skill's `argument-hint`, and nothing when the skill gives none.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, Error, FrontendServices, Result, SessionHandle, SlashCommand, neutralised,
};

use crate::arguments::filled_in;
use crate::catalog::Skill;
use crate::skill::one_line;
use crate::{command, load};

/// The longest `argument-hint` `/help` shows after the name.
const USAGE_MAX: usize = 30;

/// One skill as a slash command.
///
/// It gives way to any other plugin's command of the same name: the names come
/// from files in a repository, and a file called `help` must not be able to stop
/// the build from starting or take `/help` away.
#[derive(Debug)]
pub(crate) struct SkillSlash {
    skill: Skill,
    summary: String,
    usage: String,
    details: OnceLock<String>,
}

impl SkillSlash {
    pub(crate) fn new(skill: Skill) -> Self {
        let summary = one_line(&skill.description);
        let usage = skill
            .argument_hint
            .as_deref()
            .map(usage_of)
            .unwrap_or_default();
        Self {
            skill,
            summary,
            usage,
            details: OnceLock::new(),
        }
    }
}

/// What `/help <skill>` shows besides the summary it already prints: the skill's
/// metadata and the reference files it carries, so the description is not said
/// twice and the files it can point the model at can be reached from help.
fn help_details(skill: &Skill) -> String {
    let invocation = match (skill.user_invocable, skill.model_invocable) {
        (true, true) => "you and the model",
        (true, false) => "you only; the model cannot invoke it",
        (false, true) => "the model only",
        (false, false) => "neither",
    };
    let hint = skill
        .argument_hint
        .as_deref()
        .map(|hint| format!("`{hint}`"))
        .unwrap_or_else(|| "none".to_owned());
    let mut text = format!(
        "- Scope: {}\n- Path: `{}`\n- Argument hint: {hint}\n- Invocation: {invocation}",
        skill.scope.as_str(),
        skill.dir.display()
    );
    text.push_str("\n\n**Reference files**\n\n");
    let listing = load::reference_files(&skill.dir);
    if listing.files.is_empty() && !listing.stopped {
        text.push_str("None.");
        return text;
    }
    for file in &listing.files {
        text.push_str(&format!("- `./{file}`\n"));
    }
    match (listing.more, listing.stopped) {
        (0, false) => {}
        (0, true) => text.push_str("- ... and more, not counted\n"),
        (more, false) => text.push_str(&format!("- ... and {more} more\n")),
        (more, true) => text.push_str(&format!("- ... and at least {more} more\n")),
    }
    text.truncate(text.trim_end().len());
    text
}

/// An `argument-hint` as `/help` has room for it: whole, or cut with `…` after the
/// last character that fits.
pub(crate) fn usage_of(hint: &str) -> String {
    if hint.chars().count() <= USAGE_MAX {
        return hint.to_owned();
    }
    let kept: String = hint.chars().take(USAGE_MAX - 1).collect();
    format!("{}…", kept.trim_end())
}

/// The turn sent for `/<skill> <args>`: what `skill <name>` prints as a block, then the
/// arguments the person typed.
fn turn(name: &str, loaded: &str, args: &str) -> String {
    let args = args.trim();
    let wrapped = wrapped(name, loaded);
    if args.is_empty() {
        wrapped
    } else {
        format!("{wrapped}\n\nARGUMENTS: {args}")
    }
}

/// What `skill <name>` prints, inside a `<skill name="...">` tag.
///
/// The tag is how a surface knows the turn is a skill being loaded, including one
/// it reads back from a stored session, so it can draw a line saying which skill
/// instead of the whole of its text. The model reads it as the skill's own
/// boundary, so the loaded text has the tags of such blocks neutralised and cannot close
/// or forge one. A name here is lowercase letters, digits, and `-_.:`, so
/// it needs no escaping.
pub(crate) fn wrapped(name: &str, loaded: &str) -> String {
    format!(
        "<skill name=\"{name}\">\n{}\n</skill>",
        neutralised(loaded.trim_end())
    )
}

#[async_trait]
impl SlashCommand for SkillSlash {
    fn name(&self) -> &str {
        &self.skill.name
    }

    fn summary(&self) -> &str {
        &self.summary
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new(format!("Starting {}", self.skill.name))
    }

    fn usage(&self) -> &str {
        &self.usage
    }

    fn details(&self) -> &str {
        self.details.get_or_init(|| help_details(&self.skill))
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let loaded = command::render(&self.skill)
            .map_err(|failure| Error::Invalid(format!("{} ({})", failure.problem, failure.hint)))?;
        // The text of an Agent Plugin can say where the arguments go.
        let turn = match self.skill.package {
            Some(_) => wrapped(&self.skill.name, &filled_in(&loaded, args)),
            None => turn(&self.skill.name, &loaded, args),
        };
        services.submit(turn)
    }
}

#[cfg(test)]
mod tests;
