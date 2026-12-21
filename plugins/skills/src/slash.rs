//! `/<skill-name> [args]`: a person invoking a skill by name. What it takes after
//! the name is the skill's `argument-hint`, and nothing when the skill gives none.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{Error, FrontendServices, Result, SessionHandle, SlashCommand};

use crate::catalog::Skill;
use crate::command;
use crate::skill::one_line;

/// The longest description a list is given before it is cut at a word.
const SUMMARY_MAX: usize = 80;

/// What kind of command a skill is, which a list of commands marks it with.
const KIND: &str = "Skill";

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
    usage: String,
    summary: String,
    details: String,
}

impl SkillSlash {
    pub(crate) fn new(skill: Skill) -> Self {
        let details = one_line(&skill.description);
        let summary = cut_at_word(&details, SUMMARY_MAX);
        let usage = skill
            .argument_hint
            .as_deref()
            .map(usage_of)
            .unwrap_or_default();
        Self {
            skill,
            usage,
            summary,
            details,
        }
    }
}

/// `text` cut to at most `max` characters at the last word that fits, with `…` for
/// what is left out. A word longer than half of what fits is cut where it is: a
/// list that keeps one word and drops the rest has said nothing.
fn cut_at_word(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max - 1).collect();
    let on_a_boundary = text.chars().nth(max - 1).is_some_and(char::is_whitespace);
    let kept = match kept.rfind(' ') {
        Some(space) if !on_a_boundary && space >= max / 2 => &kept[..space],
        _ => &kept,
    };
    let kept = kept.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ':'));
    format!("{kept}…")
}

/// An `argument-hint` as `/help` has room for it: whole, or cut with `…` after the
/// last character that fits.
fn usage_of(hint: &str) -> String {
    if hint.chars().count() <= USAGE_MAX {
        return hint.to_owned();
    }
    let kept: String = hint.chars().take(USAGE_MAX - 1).collect();
    format!("{}…", kept.trim_end())
}

/// The turn sent for `/<skill> <args>`: what `skill load` prints inside a
/// `<skill name="...">` tag, then the arguments the person typed.
///
/// The tag is how a surface knows the turn is a skill being loaded, including one
/// it reads back from a stored session, so it can draw a line saying which skill
/// instead of the whole of its text. The model reads it as the skill's own
/// boundary, so the loaded text has its `skill` tags neutralised and cannot close
/// or forge the block. A skill's name is lowercase letters, digits, and hyphens,
/// so it needs no escaping.
fn turn(name: &str, loaded: &str, args: &str) -> String {
    let args = args.trim();
    let wrapped = format!(
        "<skill name=\"{name}\">\n{}\n</skill>",
        neutralised(loaded.trim_end())
    );
    if args.is_empty() {
        wrapped
    } else {
        format!("{wrapped}\n\nARGUMENTS: {args}")
    }
}

/// `text` with its `<skill` and `</skill` tags turned into text that is not one,
/// in whatever letter case they are written: the model reads tags whatever case
/// they have.
fn neutralised(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        let tag = &rest[at..];
        let starts = |name: &str| {
            tag.get(..name.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(name))
        };
        if starts("</skill") {
            out.push_str("<\\/");
            rest = &tag[2..];
        } else if starts("<skill") {
            out.push_str("<\\");
            rest = &tag[1..];
        } else {
            out.push('<');
            rest = &tag[1..];
        }
    }
    out.push_str(rest);
    out
}

#[async_trait]
impl SlashCommand for SkillSlash {
    fn name(&self) -> &str {
        &self.skill.name
    }

    fn yields(&self) -> bool {
        true
    }

    fn kind(&self) -> Option<&str> {
        Some(KIND)
    }

    fn summary(&self) -> &str {
        &self.summary
    }

    fn usage(&self) -> &str {
        &self.usage
    }

    fn details(&self) -> &str {
        &self.details
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let loaded = command::render(&self.skill)
            .map_err(|failure| Error::Invalid(format!("{} ({})", failure.problem, failure.hint)))?;
        services.submit(turn(&self.skill.name, &loaded, args))
    }
}

#[cfg(test)]
mod tests;
