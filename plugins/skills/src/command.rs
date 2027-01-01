//! The `skill` command: what the model runs, and what `servo skill` runs.

use servo_agent_plugin_sdk::json::sorted;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use servo_agent_plugin_sdk::{
    Command, CommandEffect, CommandIo, CommandSpec, Error, Invocation, Result,
};
use tokio::io::AsyncWriteExt;

use crate::catalog::{Catalog, Shadowed, Skill, Skipped};
use crate::load;
use crate::skill::one_line;

/// The name the model and the person both run.
pub(crate) const NAME: &str = "skill";

/// Which command-line shape a [`SkillCommand`] answers.
///
/// The model loads a skill by naming it; `servo skill` keeps the sub-commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    /// The model's `skill <name>`: one name, and it loads that skill.
    Model,
    /// `servo skill`: the `ls` and `load` sub-commands.
    Cli,
}

const MODEL_SUMMARY: &str = "Load a skill's instructions by name.";

const MODEL_HELP: &str = "\
usage: skill <name>

Print a skill's instructions, the path to its directory, and the other files it
carries. Read those files as the instructions call for them.

A skill is a directory holding a SKILL.md. The prompt lists each one by name and
description. `servo skill ls` lists every skill this session can load, and
`servo skill load <name>` prints one from the command line.";

const SUMMARY: &str =
    "List and load skills; the model runs `skill <name>` before a task a listed skill covers.";

const HELP: &str = "\
usage: skill [ls] [--json]
       skill load <name>

ls      List the skills this session can load, with where each came from and what
        was left out. This is the default. --json prints one versioned object.
load    Print a skill's instructions, the path to its directory, and the other
        files it carries. Read those files as the instructions call for them.

A skill is a directory holding a SKILL.md. The prompt lists each one by name and
description; `servo skill load <name>` is how its instructions reach you.";

/// Who is running the command, which decides what a skill that limits who may
/// invoke it looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Audience {
    /// The model, through its shim. A skill with `disable-model-invocation` is not
    /// listed to it and is refused when it asks for one.
    ///
    /// That is guidance and not a boundary: the model can still read the file with
    /// `cat`, as it can anything else its commands can reach.
    Model,
    /// A person, through `servo skill`. Every skill is listed and loads.
    Person,
}

/// Lays out rows under headers, one line break after each row.
pub type DrawTable = fn(Vec<String>, Vec<Vec<String>>) -> String;

/// The `skill` command over one session's catalog.
#[derive(Debug)]
pub(crate) struct SkillCommand {
    catalog: Arc<Catalog>,
    audience: Audience,
    form: Form,
    draw: DrawTable,
}

impl SkillCommand {
    pub(crate) fn new(catalog: Arc<Catalog>, audience: Audience, form: Form) -> Self {
        Self {
            catalog,
            audience,
            form,
            draw: plain_table,
        }
    }

    /// The same command, whose listing `draw` lays out.
    pub(crate) fn drawn_by(self, draw: DrawTable) -> Self {
        Self { draw, ..self }
    }

    /// The skills this audience is shown.
    fn visible(&self) -> impl Iterator<Item = &Skill> {
        self.catalog
            .skills
            .iter()
            .filter(|skill| self.audience == Audience::Person || skill.model_invocable)
    }

    /// The passed-over skills this audience is told about. The model is not told of
    /// one it may not load, nor of one held back that took the name from it: either
    /// would name, with its path, a skill it is meant not to know exists.
    fn visible_shadowed(&self) -> impl Iterator<Item = &Shadowed> {
        let commands = self.catalog.commands.shadowed.iter();
        let commands = commands.filter(|_| self.audience == Audience::Person);
        let skills = self.catalog.shadowed.iter().filter(|shadowed| {
            self.audience == Audience::Person
                || (shadowed.model_invocable
                    && self
                        .catalog
                        .find(&shadowed.name)
                        .is_some_and(|winner| winner.model_invocable))
        });
        skills.chain(commands)
    }

    /// What could not be used, of which the model is told the skills.
    fn visible_skipped(&self) -> impl Iterator<Item = &Skipped> {
        let commands = self.catalog.commands.skipped.iter();
        let commands = commands.filter(|_| self.audience == Audience::Person);
        self.catalog.skipped.iter().chain(commands)
    }

    fn list(&self, json: bool) -> String {
        if json {
            let mut text = serde_json::to_string(&sorted(self.listing())).unwrap_or_default();
            text.push('\n');
            text
        } else if self.audience == Audience::Person {
            servo_agent_plugin_sdk::tilde_said(&self.table()).into_owned()
        } else {
            self.table()
        }
    }

    fn listing(&self) -> Value {
        let catalog = &self.catalog;
        json!({
            "schema_version": 1,
            "project_trusted": catalog.project_trusted,
            "skills": self.visible().map(|skill| json!({
                "name": skill.name,
                "description": one_line(&skill.description),
                "scope": skill.scope.as_str(),
                "path": skill.dir.to_string_lossy(),
                "argument_hint": skill.argument_hint,
                "model_invocable": skill.model_invocable,
                "user_invocable": skill.user_invocable,
            })).collect::<Vec<_>>(),
            "shadowed": self.visible_shadowed().map(|shadowed| json!({
                "name": shadowed.name,
                "scope": shadowed.scope.as_str(),
                "path": shadowed.dir.to_string_lossy(),
                "by": shadowed.by.to_string_lossy(),
            })).collect::<Vec<_>>(),
            "skipped": self.visible_skipped().map(|skipped| json!({
                "path": skipped.dir.to_string_lossy(),
                "problem": skipped.problem,
            })).collect::<Vec<_>>(),
        })
    }

    fn table(&self) -> String {
        let catalog = &self.catalog;
        let skills: Vec<&Skill> = self.visible().collect();
        let mut out = String::new();
        if skills.is_empty() {
            out.push_str("no skills found\n");
            if catalog.searched.is_empty() {
                out.push_str("no directories are searched\n");
            } else {
                out.push_str("searched:\n");
                for dir in &catalog.searched {
                    out.push_str(&format!("- {}\n", dir.display()));
                }
            }
        } else {
            let headers = ["NAME", "SCOPE", "PATH"].map(str::to_owned).to_vec();
            let rows = skills.iter().map(|skill| {
                vec![
                    skill.name.clone(),
                    skill.scope.as_str().to_owned(),
                    format!("{}{}", skill.dir.display(), self.limit(skill)),
                ]
            });
            out.push_str(&(self.draw)(headers, rows.collect()));
        }
        if self.visible_shadowed().next().is_some() {
            out.push_str("\nshadowed (an earlier skill has the name):\n");
            for shadowed in self.visible_shadowed() {
                out.push_str(&format!(
                    "- {} ({}) {} is shadowed by {}\n",
                    shadowed.name,
                    shadowed.scope.as_str(),
                    shadowed.dir.display(),
                    shadowed.by.display()
                ));
            }
        }
        if self.visible_skipped().next().is_some() {
            out.push_str("\nskipped:\n");
            for skipped in self.visible_skipped() {
                out.push_str(&format!(
                    "- {}: {}\n",
                    skipped.dir.display(),
                    skipped.problem
                ));
            }
        }
        if let Some(withheld) = &catalog.withheld {
            out.push_str(&format!(
                "\nnot loaded: {} project skill(s) under {}, which is not trusted; run servo trust grant there to load them\n",
                withheld.found,
                withheld.root.display()
            ));
        }
        out
    }

    /// What a listing says after the path about a skill that limits who may invoke it,
    /// for a person: the model is only shown skills it may load, so it is told nothing.
    fn limit(&self, skill: &Skill) -> &'static str {
        if self.audience == Audience::Model {
            return "";
        }
        match (skill.model_invocable, skill.user_invocable) {
            (true, true) => "",
            (false, true) => "  (user only)",
            (true, false) => "  (model only)",
            (false, false) => "  (neither)",
        }
    }

    fn load(&self, name: &str) -> std::result::Result<String, Failure> {
        let skill = self.catalog.find(name).ok_or_else(|| Failure {
            code: 1,
            problem: format!("no skill named {name}"),
            hint: "servo skill ls lists the skills this session can load".to_owned(),
        })?;
        if self.audience == Audience::Model && !skill.model_invocable {
            return Err(if skill.user_invocable {
                Failure {
                    code: 1,
                    problem: format!("the skill {name} can only be run by the user"),
                    hint: format!("ask them to type /{name}"),
                }
            } else {
                Failure {
                    code: 1,
                    problem: format!("the skill {name} is not available to the model"),
                    hint: "servo skill ls lists the skills this session can load".to_owned(),
                }
            });
        }
        render(skill)
    }
}

/// The text a load prints for `skill`, as a failure a caller can show.
pub(crate) fn render(skill: &Skill) -> std::result::Result<String, Failure> {
    load::render(skill).map_err(|problem| Failure {
        code: 1,
        problem: format!("the skill {} could not be loaded: {problem}", skill.name),
        hint: "check its SKILL.md, or run servo skill ls".to_owned(),
    })
}

/// A column wide enough for its header and every value.
/// The table as the model reads it: aligned, and as wide as it is.
pub(crate) fn plain_table(headers: Vec<String>, rows: Vec<Vec<String>>) -> String {
    let widths: Vec<usize> = (0..headers.len())
        .map(|at| {
            let cells = rows.iter().chain([&headers]).filter_map(|row| row.get(at));
            cells.map(String::len).max().unwrap_or(0)
        })
        .collect();
    let mut out = String::new();
    for row in std::iter::once(&headers).chain(&rows) {
        let cells = row.iter().zip(&widths);
        let line: String = cells
            .map(|(cell, width)| format!("{cell:width$}  "))
            .collect();
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// An `error:` and `hint:` pair, and the exit code that goes with it.
#[derive(Debug)]
pub(crate) struct Failure {
    pub(crate) code: i32,
    pub(crate) problem: String,
    pub(crate) hint: String,
}

impl Failure {
    fn usage(problem: impl Into<String>, hint: &str) -> Self {
        Self {
            code: 2,
            problem: problem.into(),
            hint: hint.to_owned(),
        }
    }
}

#[async_trait]
impl Command for SkillCommand {
    fn spec(&self) -> CommandSpec {
        match self.form {
            Form::Model => CommandSpec::new(NAME, MODEL_SUMMARY, MODEL_HELP),
            Form::Cli => CommandSpec::new(NAME, SUMMARY, HELP),
        }
    }

    // It only reads.
    fn honors_read_only(&self) -> bool {
        true
    }

    /// Every form prints what is on disk. Loading a skill runs none of the scripts
    /// it carries: the model runs those itself, as commands that are checked.
    async fn effect(&self, _argv: &[String]) -> CommandEffect {
        CommandEffect::Session
    }

    /// It does its work inside Servo, and what it starts is held to the session's own network.
    fn has_network(&self) -> bool {
        false
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let argv: Vec<&str> = invocation.argv.iter().map(String::as_str).collect();
        let usage = match self.form {
            Form::Model => "run skill --help",
            Form::Cli => "run servo skill --help",
        };
        let outcome = match self.form {
            Form::Model => match argv.as_slice() {
                [name] => self.load(name),
                [] => Err(Failure::usage("skill needs the name of a skill", usage)),
                [..] => Err(Failure::usage("skill takes one skill name", usage)),
            },
            Form::Cli => match argv.as_slice() {
                [] | ["ls"] => Ok(self.list(false)),
                ["ls", "--json"] | ["--json"] => Ok(self.list(true)),
                ["load", name] => self.load(name),
                ["load"] => Err(Failure::usage(
                    "skill load needs the name of a skill",
                    usage,
                )),
                ["load", ..] => Err(Failure::usage("skill load takes one skill name", usage)),
                [other, ..] => Err(Failure::usage(
                    format!("{other} is not a skill command"),
                    usage,
                )),
            },
        };
        match outcome {
            Ok(text) => {
                write(io.stdout(), &text).await?;
                Ok(0)
            }
            Err(failure) => {
                let text = format!("error: {}\nhint: {}\n", failure.problem, failure.hint);
                write(io.stderr(), &text).await?;
                Ok(failure.code)
            }
        }
    }
}

async fn write(sink: &mut (dyn tokio::io::AsyncWrite + Send + Unpin), text: &str) -> Result<()> {
    sink.write_all(text.as_bytes())
        .await
        .map_err(|error| Error::Other(format!("could not write the output: {error}")))
}

#[cfg(test)]
mod tests;
