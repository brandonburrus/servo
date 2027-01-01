//! Talking a suggestion over with a model, in a session that is opened for it.
//!
//! That session alone has the `reflect` command. It shows the suggestions that wait, and it
//! changes what one says or notes why the user does not want it. Whether one is accepted is
//! decided in `/reflect`, never here.

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::{
    AgentSources, Command, CommandEffect, CommandIo, CommandSpec, Error, FaultPolicy, FileDiff,
    Invocation, LineSide, Result, SessionCtx, SessionId, SessionOps, SkillSources,
    UserMessageAnswer, UserMessageHook, UserMessageInput, UserMessagePatch, WorkOrigin,
    WorkflowSources, display_safe,
};
use tokio::io::AsyncWriteExt as _;

use crate::always;
use crate::by_hand;
use crate::files;
use crate::helpers;
use crate::jobs;
use crate::kept::{Kept, Shown};
use crate::pass::Reflection;
use crate::settings::Change;
use crate::suggest::{self, Does, Edit, Flow, Helper, LINE, Skill, State, Suggestion};

/// What the session is opened for.
pub(crate) const PURPOSE: &str = "reflection-review";
pub(crate) const NAME: &str = "reflect";

const FILE: &str = "review.json";
/// The longest reason that is noted, in characters.
const WHY: usize = 300;

const SUMMARY: &str = "Use to show, reword, or note down the user's reasons about the suggestions \
                       that this review is for.";

const HELP: &str = "\
usage: reflect show [<id>]
       reflect revise <id> [--as <kind>]
       reflect note <id> <why>

Servo read finished sessions again and suggests changes to this project. This session is for
talking them over with the user.

show    Print the suggestions that wait, or one with its evidence and its exact change.
revise  Replace what a suggestion would write with the text on standard input. --as makes it
        another kind of change:
          context_files  the whole line for the project's instructions, such as AGENTS.md
          workflows      the whole WORKFLOW.md, only of a suggested workflow; `workflow guide`
                         says how one is written
          agents         the whole file of the agent definition, only of a suggested one
          skills         the whole SKILL.md, only of a suggested skill
          permissions    one entry: `deny <pattern>` or `ask <pattern>`, where the pattern is
                         the start of a command
        The command of a suggested hook is the user's to change.
note    Keep in one line why the user does not want a suggestion, in their sense.

Revise a suggestion when the user says what should be different, and tell them how it reads
now. Nothing here accepts or declines one: the user decides in /reflect, where they see the
new text beside the old one.

It works only on your own command line, with every argument written out, and not in a script,
a loop, or a job. Write standard input as a here-document.

Exit codes: 0 when done, 2 for bad usage, 1 when the change is refused, with the reason.";

/// What a review is about now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct About {
    /// The suggestion that the owner has in front of them.
    pub(crate) suggestion: String,
    /// Whether the model knows.
    pub(crate) told: bool,
}

impl Kept {
    fn review_file(&self, session: &SessionId) -> PathBuf {
        self.session_folder(session).join(FILE)
    }

    /// What the session is about, when it is a review.
    pub(crate) fn review(&self, session: &SessionId) -> Option<About> {
        files::read(&self.review_file(session)).ok().flatten()
    }

    pub(crate) fn set_review(&self, session: &SessionId, about: &About) -> io::Result<()> {
        match self.make_session_folder(session)? {
            true => files::write(&self.review_file(session), about),
            false => Err(io::ErrorKind::NotFound.into()),
        }
    }
}

/// How the model names `suggestion`: its ID without the session that it came from.
fn short(suggestion: &Suggestion) -> &str {
    let id = suggestion.id.strip_prefix(&suggestion.session);
    id.map_or(&*suggestion.id, |id| id.trim_start_matches('-'))
}

fn kind_in_words(suggestion: &Suggestion) -> &'static str {
    match &suggestion.does {
        Does::Rule { .. } => "a rule for a command",
        Does::Hook { .. } => "a hook, which runs a command at the end of each turn",
        Does::Workflow(flow) if flow.old.is_some() => "a change to a workflow of the project",
        Does::Workflow(_) => "a new workflow for the project",
        Does::Agent(helper) if helper.old.is_some() => "a change to an agent definition",
        Does::Agent(_) => "a new agent definition for the project",
        Does::Skill(skill) if skill.old.is_some() => "a change to a skill of the project",
        Does::Skill(_) => "a new skill for the project",
        Does::Correct(_) => {
            "a correction of something outside the project, which a session of its own makes \
             through an MCP server"
        }
        Does::Remove { .. } => "an entry to take out of the project's instructions",
        _ => "a line in the project's instructions",
    }
}

/// `text` with hidden characters written out, on as many lines as it has.
fn plain(text: &str) -> String {
    let lines = text.lines().map(|line| display_safe(line).into_owned());
    lines.collect::<Vec<_>>().join("\n")
}

/// How `edits` differ, with the path of each file from `root`.
fn in_diff(root: &Path, edits: &[Edit]) -> String {
    let mut text = String::new();
    for edit in edits {
        let path = edit.file.strip_prefix(root).unwrap_or(&edit.file);
        let _ = writeln!(text, "{}", display_safe(&path.to_string_lossy()));
        let FileDiff::Hunks { hunks } = suggest::diff(edit) else {
            continue;
        };
        for line in hunks.iter().flat_map(|hunk| &hunk.lines) {
            let mark = match line.side {
                LineSide::Before => '-',
                LineSide::After => '+',
                _ => ' ',
            };
            let _ = writeln!(text, "{mark} {}", display_safe(&line.text));
        }
    }
    text.trim_end().to_owned()
}

impl Reflection {
    /// The suggestions to decide on, in the order of the page.
    pub(crate) fn waiting(&self) -> Vec<Suggestion> {
        let mut waits = self.suggestions();
        waits.retain(|one| one.state == State::Waits);
        waits.sort_by_key(|one| (one.rank, one.at));
        waits
    }

    /// What `suggestion` rests on, while the session is there.
    fn rests_on(&self, suggestion: &Suggestion) -> Option<Shown> {
        let session = SessionId::from(suggestion.session.as_str());
        let passes = self.kept.about(&session).ok()?.passes;
        let mut offered = passes.into_iter().flat_map(|pass| pass.offered);
        offered
            .find(|one| one.id == suggestion.id)
            .map(|one| one.from)
    }

    /// The change that `suggestion` would make to files, as a diff in text. It reads them.
    fn change_in_words(&self, suggestion: &Suggestion) -> String {
        let project = match &suggestion.does {
            Does::Workflow(_) | Does::Agent(_) | Does::Skill(_) => {
                let Some(root) = &self.root else {
                    return "Nothing: there is no project here.".to_owned();
                };
                return match suggest::file_edit(root, &suggestion.does) {
                    Ok(Some(edit)) => in_diff(root, &[edit]),
                    Ok(None) => "Nothing: the file says it already.".to_owned(),
                    Err(why) => format!("Nothing: {why}"),
                };
            }
            Does::Rule { pattern, denies } => {
                let word = if *denies { "deny" } else { "ask" };
                return format!(".servo.json\n+ {word} {}", plain(pattern));
            }
            Does::Hook { command } => {
                let event = always::EVENT;
                return format!(".servo.json\n+ {event} {}", plain(command));
            }
            Does::Correct(fix) => return in_diff(Path::new(""), &[fix.edit()]),
            Does::Line { .. } | Does::Remove { .. } => self.project(),
        };
        let Some(project) = project else {
            return "Nothing: the context_files plugin is off.".to_owned();
        };
        let edits = match suggest::edits(&project, &suggestion.does) {
            Ok(Some(edits)) => edits,
            Ok(None) if matches!(suggestion.does, Does::Remove { .. }) => {
                return "Nothing: the entry or the reason is gone.".to_owned();
            }
            Ok(None) => return "Nothing: a file of the project says it already.".to_owned(),
            Err(why) => return format!("Nothing: {why}"),
        };
        in_diff(&project.root, &edits)
    }

    /// `suggestion` with all that there is to know about it, for the model.
    fn whole(&self, suggestion: &Suggestion) -> String {
        let mut text = format!(
            "{}: {}\n{}\n\nIt would change {}\n",
            short(suggestion),
            kind_in_words(suggestion),
            plain(&suggestion.says()),
            self.change_in_words(suggestion)
        );
        if let Some(before) = &suggestion.before {
            let before = plain(&suggest::said_before(before));
            let _ = writeln!(
                text,
                "\nBefore it was reworded in a review it said: {before}"
            );
        }
        if let Does::Remove { because, .. } = &suggestion.does {
            let (why, other) = because.in_words();
            let _ = writeln!(text, "\nWhy: {}", plain(&why));
            if let Some(other) = other {
                let _ = writeln!(text, "\"{}\"", plain(other));
            }
        }
        match self.rests_on(suggestion) {
            _ if suggestion.session.is_empty() => {}
            Some(Shown::Said(messages)) => {
                text.push_str("\nWhat the user said in an earlier session:\n");
                for message in messages {
                    let _ = writeln!(text, "\"{}\"", plain(&message));
                }
            }
            Some(Shown::Ran { failed, passed }) => {
                let (failed, passed) = (plain(&failed), plain(&passed));
                let _ = write!(
                    text,
                    "\nWhat ran in an earlier session:\n{failed}\nfailed, and this passed:\n{passed}\n"
                );
            }
            Some(Shown::Reply(reply)) => {
                let reply = plain(&reply);
                let _ = write!(
                    text,
                    "\nWhat a model said in an earlier session:\n{reply}\n"
                );
            }
            Some(Shown::Directed { what, said, .. }) => {
                let _ = writeln!(
                    text,
                    "\nWhat the user directed by hand, as a model says it:\n{}\n\nWhat they said \
                     the last time:",
                    plain(&what)
                );
                for message in said {
                    let _ = writeln!(text, "\"{}\"", plain(&message));
                }
            }
            Some(Shown::Again {
                rule,
                file,
                ran,
                said,
                ..
            }) => {
                let place = file.map_or("a memory".to_owned(), |file| plain(&file));
                let _ = writeln!(
                    text,
                    "\nThis did not help, which {place} says already:\n{}\n\nWhat ran all the \
                     same:\n{}\n\nWhat the user then said again:",
                    plain(&rule),
                    plain(&ran)
                );
                for message in said {
                    let _ = writeln!(text, "\"{}\"", plain(&message));
                }
            }
            Some(Shown::Agreed { asked, said }) => {
                let _ = writeln!(
                    text,
                    "\nWhat a model asked in an earlier session:\n{}\n\nWhat the user answered:",
                    plain(&asked)
                );
                for message in said {
                    let _ = writeln!(text, "\"{}\"", plain(&message));
                }
            }
            Some(Shown::Asked { what, said, .. }) => {
                let _ = writeln!(
                    text,
                    "\nThe helper that the user asked for by hand, as a model says it:\n{}\n\n\
                     What they said the last time:",
                    plain(&what)
                );
                for message in said {
                    let _ = writeln!(text, "\"{}\"", plain(&message));
                }
            }
            Some(Shown::Job { what, commands, .. }) => {
                let commands = commands.join("\n");
                let _ = writeln!(
                    text,
                    "\nThe job that an agent did more than once, as a model says it:\n{}\n\n\
                     What ran the last time:\n{}",
                    plain(&what),
                    plain(&commands)
                );
            }
            None => text.push_str("\nThe session that it came from was deleted.\n"),
        }
        if let Some(note) = &suggestion.note {
            let note = plain(note);
            let _ = writeln!(text, "\nNoted, why the user does not want it: {note}");
        }
        text
    }

    /// `suggestion` as the owner reads it when a review starts, in Markdown.
    pub(crate) fn opening(&self, suggestion: &Suggestion) -> String {
        let fenced = |kind: &str, text: &str| {
            let mut fence = "```".to_owned();
            while text.contains(&fence) {
                fence.push('`');
            }
            format!("{fence}{kind}\n{text}\n{fence}\n")
        };
        let mut text = "**Review together with Servo**\n\n".to_owned();
        text.push_str(&fenced("diff", &self.change_in_words(suggestion)));
        if let Does::Remove { because, .. } = &suggestion.does {
            let (why, other) = because.in_words();
            let _ = write!(text, "\n{}\n", fenced("text", &plain(&why)));
            if let Some(other) = other {
                let _ = write!(text, "\n{}", fenced("text", &plain(other)));
            }
        }
        match self.rests_on(suggestion) {
            Some(Shown::Said(messages)) => {
                let said: Vec<String> = messages.iter().map(|it| plain(it)).collect();
                let _ = write!(text, "\nYou said:\n\n{}", fenced("text", &said.join("\n")));
            }
            Some(Shown::Directed { said, .. }) => {
                let said: Vec<String> = said.iter().map(|it| plain(it)).collect();
                let said = fenced("text", &said.join("\n"));
                let _ = write!(text, "\nYou directed this by hand:\n\n{said}");
            }
            Some(Shown::Job { commands, .. }) => {
                let ran = fenced("sh", &plain(&commands.join("\n")));
                let _ = write!(text, "\nThe model did this more than once:\n\n{ran}");
            }
            Some(Shown::Asked { said, .. }) => {
                let said: Vec<String> = said.iter().map(|it| plain(it)).collect();
                let said = fenced("text", &said.join("\n"));
                let _ = write!(text, "\nYou asked for it by hand:\n\n{said}");
            }
            Some(Shown::Again {
                rule,
                file,
                ran,
                said,
                ..
            }) => {
                let place = file.map_or("A memory".to_owned(), |file| plain(&file));
                let said: Vec<String> = said.iter().map(|it| plain(it)).collect();
                let _ = write!(
                    text,
                    "\n{place} says this already:\n\n{}\nThis ran all the same:\n\n{}\nYou \
                     said:\n\n{}",
                    fenced("text", &plain(&rule)),
                    fenced("sh", &plain(&ran)),
                    fenced("text", &said.join("\n"))
                );
            }
            Some(Shown::Agreed { asked, said }) => {
                let said: Vec<String> = said.iter().map(|it| plain(it)).collect();
                let _ = write!(
                    text,
                    "\nThe model asked:\n\n{}\nYou said:\n\n{}",
                    fenced("text", &plain(&asked)),
                    fenced("text", &said.join("\n"))
                );
            }
            Some(Shown::Ran { failed, passed }) => {
                let _ = write!(
                    text,
                    "\nThis failed:\n\n{}\nThis passed:\n\n{}",
                    fenced("sh", &plain(&failed)),
                    fenced("sh", &plain(&passed))
                );
            }
            Some(Shown::Reply(reply)) => {
                let _ = write!(
                    text,
                    "\nThe model said:\n\n{}",
                    fenced("text", &plain(&reply))
                );
            }
            None => {}
        }
        text.push_str(
            "\nSay what you think of it, and Servo can reword it. You accept or decline it in \
             `/reflect`.",
        );
        text
    }
}

/// Tells the model which suggestion the owner has in front of them, with their next message.
pub(crate) struct Tells(pub(crate) Arc<Reflection>);

#[async_trait]
impl UserMessageHook for Tells {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, input: UserMessageInput, ctx: &SessionCtx) -> Result<UserMessageAnswer> {
        let unchanged = Ok(UserMessageAnswer::unchanged());
        let id = ctx.session_id().clone();
        let about = self.0.kept.review(&id).filter(|about| !about.told);
        let (Some(about), None) = (about, &input.from) else {
            return unchanged;
        };
        let suggestion = about.suggestion.clone();
        let reflection = Arc::clone(&self.0);
        let found = tokio::task::spawn_blocking(move || {
            let waiting = reflection.waiting();
            let one = waiting.iter().find(|one| one.id == about.suggestion)?;
            Some((short(one).to_owned(), reflection.whole(one)))
        });
        let Some((short, whole)) = found.await.ok().flatten() else {
            return unchanged;
        };
        let reflection = Arc::clone(&self.0);
        let patch = UserMessagePatch::new(input.input)
            .with_note(Some(told(&short)))
            .with_context(Some(whole))
            .with_quiet(true)
            .when_told(move || {
                // Another one can be in front of the owner by now, which was not told.
                let about = reflection.kept.review(&id);
                if let Some(mut about) = about.filter(|about| about.suggestion == suggestion) {
                    about.told = true;
                    let _ = reflection.kept.set_review(&id, &about);
                }
            });
        Ok(UserMessageAnswer::Continue { patch: Some(patch) })
    }
}

fn told(id: &str) -> String {
    format!(
        "The user is looking at suggestion {id} of Servo's for this project, which is below, and \
         wants to talk it over. When they say what should be different, change it with `reflect \
         revise {id}`. Only the user accepts or declines it, in /reflect. `reflect --help` says \
         more."
    )
}

#[derive(Debug, PartialEq, Eq)]
enum Request {
    Show(Option<String>),
    Revise(String, Option<Change>),
    Note(String, String),
}

/// What a call that did not work is told, and its exit code.
#[derive(Debug)]
struct Refusal {
    code: i32,
    text: String,
}

fn refused(text: impl Into<String>) -> Refusal {
    Refusal {
        code: 1,
        text: text.into(),
    }
}

fn misused(text: impl Into<String>) -> Refusal {
    Refusal {
        code: 2,
        text: format!("{}\nhint: reflect --help says how it is used", text.into()),
    }
}

type Outcome<T> = std::result::Result<T, Refusal>;

fn read(argv: &[String]) -> Outcome<Request> {
    let words: Vec<&str> = argv.iter().map(String::as_str).collect();
    let kind = |word: &str| match word {
        "context_files" => Ok(Change::ContextFiles),
        "permissions" => Ok(Change::Permissions),
        "workflows" => Ok(Change::Workflows),
        "agents" => Ok(Change::Agents),
        "skills" => Ok(Change::Skills),
        "hooks" => Err(misused(
            "a suggestion cannot become a hook here; only the user says which command one runs",
        )),
        "memory" => Err(misused(
            "a suggestion cannot become a memory here; the user can ask you to save one with \
             `memory`",
        )),
        _ => Err(misused(format!(
            "there is no kind {word}: say context_files, permissions, workflows, agents, \
             or skills"
        ))),
    };
    match *words.as_slice() {
        ["show"] => Ok(Request::Show(None)),
        ["show", id] => Ok(Request::Show(Some(id.to_owned()))),
        ["revise", id] if !id.starts_with('-') => Ok(Request::Revise(id.to_owned(), None)),
        ["revise", id, "--as", word] | ["revise", "--as", word, id] => {
            Ok(Request::Revise(id.to_owned(), Some(kind(word)?)))
        }
        ["note", id, why] => Ok(Request::Note(id.to_owned(), why.to_owned())),
        ["note", ..] => Err(misused(
            "reflect note takes an ID and one line in quotes that says why",
        )),
        ["revise", ..] => Err(misused("reflect revise takes an ID, and --as <kind>")),
        _ => Err(misused("say show, revise, or note")),
    }
}

/// The workflow that `text` makes of a suggestion, which did `now`.
fn rewritten(now: &Does, text: &str, sources: Option<&dyn WorkflowSources>) -> Outcome<Does> {
    let Does::Workflow(was) = now else {
        return Err(refused("only a suggested workflow can be changed as one"));
    };
    if text.trim().is_empty() {
        return Err(misused("standard input has to hold the new text"));
    }
    let sources = sources.ok_or_else(|| refused("the workflows plugin is off"))?;
    let text = match was.old {
        // That one has the limits that somebody chose for it.
        Some(_) => format!("{}\n", text.trim()),
        None => by_hand::with_limits(text, by_hand::requests_of(&was.text))
            .ok_or_else(|| refused(by_hand::NO_FRONT))?,
    };
    let flow = by_hand::checked(sources, &text, was.old.clone()).map_err(refused)?;
    if was.old.is_some() && flow.name != was.name {
        return Err(refused(format!("the name has to stay {}", was.name)));
    }
    let had = sources.check(&was.text).map(|draft| draft.commands);
    let had = had.unwrap_or_default();
    let had: Vec<&str> = had.iter().map(String::as_str).collect();
    by_hand::may_run(&flow, &had, sources).map_err(|_| {
        refused(
            "it runs a command that the suggestion does not have, so only the user can write \
             that: they can change the file once they accepted it",
        )
    })?;
    Ok(Does::Workflow(flow))
}

/// The agent definition that `text` makes of a suggestion, which did `now`.
fn redefined(now: &Does, text: &str, sources: Option<&dyn AgentSources>) -> Outcome<Does> {
    let Does::Agent(was) = now else {
        return Err(refused(
            "only a suggested agent definition can be changed as one",
        ));
    };
    if text.trim().is_empty() {
        return Err(misused("standard input has to hold the new text"));
    }
    let sources = sources.ok_or_else(|| refused("the agents plugin is off"))?;
    let text = format!("{}\n", text.trim());
    let helper = helpers::rewritten(sources, was, &text).map_err(refused)?;
    Ok(Does::Agent(helper))
}

/// The skill that `text` makes of a suggestion, which did `now`.
fn reskilled(now: &Does, text: &str, sources: Option<&dyn SkillSources>) -> Outcome<Does> {
    let Does::Skill(was) = now else {
        return Err(refused("only a suggested skill can be changed as one"));
    };
    if text.trim().is_empty() {
        return Err(misused("standard input has to hold the new text"));
    }
    let sources = sources.ok_or_else(|| refused("the skills plugin is off"))?;
    let text = format!("{}\n", text.trim());
    let skill = jobs::rewritten(sources, was, &text).map_err(refused)?;
    Ok(Does::Skill(skill))
}

/// What `text` makes of a suggestion, which did `now`.
fn revised(now: &Does, kind: Change, text: &str) -> Outcome<Does> {
    let text = text.trim();
    if text.is_empty() {
        return Err(misused("standard input has to hold the new text"));
    }
    if text.contains('\n') {
        return Err(misused("the new text has to be one line"));
    }
    if display_safe(text) != text {
        return Err(refused("the text has hidden characters"));
    }
    if kind == Change::Permissions {
        let (word, pattern) = text.split_once(' ').unwrap_or((text, ""));
        let denies = match word {
            "deny" => true,
            "ask" => false,
            _ => return Err(misused("a rule is `deny <pattern>` or `ask <pattern>`")),
        };
        return suggest::rule(pattern, denies)
            .ok_or_else(|| misused("the pattern has to be the start of a command"));
    }
    let line = ["- ", "* "].iter().find_map(|mark| text.strip_prefix(mark));
    let line = line.unwrap_or(text).trim();
    let long = line.chars().count();
    if long > LINE {
        return Err(refused(format!(
            "the line has {long} characters, and {LINE} is the most"
        )));
    }
    let line = line.to_owned();
    Ok(match now {
        Does::Line {
            folder, instead_of, ..
        } => Does::Line {
            line,
            folder: folder.clone(),
            instead_of: instead_of.clone(),
        },
        Does::Remove { from, .. } => Does::Line {
            line,
            folder: None,
            instead_of: Some(from.clone()),
        },
        Does::Rule { .. }
        | Does::Hook { .. }
        | Does::Workflow(_)
        | Does::Agent(_)
        | Does::Skill(_)
        | Does::Correct(_) => Does::Line {
            line,
            folder: None,
            instead_of: None,
        },
    })
}

const HOOK: &str = "only the user can say which command a hook runs: they can edit it with e in \
                    /reflect. With --as context_files it becomes a line in the instructions";
const DECIDED: &str = "the user has decided on it already";

/// One call, in the session it came from. It reads and writes files.
struct Call {
    reflection: Arc<Reflection>,
    session: Arc<dyn SessionOps>,
    stdin: Vec<u8>,
}

impl Call {
    fn run(&self, request: Request) -> Outcome<String> {
        match request {
            Request::Show(None) => Ok(self.list()),
            Request::Show(Some(id)) => Ok(self
                .session
                .redact_text(&self.reflection.whole(&self.find(&id)?))),
            Request::Revise(id, kind) => self.revise(&id, kind),
            Request::Note(id, why) => self.note(&id, &why),
        }
    }

    fn list(&self) -> String {
        let waiting = self.reflection.waiting();
        if waiting.is_empty() {
            return "nothing waits for the user's decision\n".to_owned();
        }
        let line = |one: &Suggestion| format!("{}  {}\n", short(one), plain(&one.says()));
        let lines: String = waiting.iter().map(line).collect();
        self.session.redact_text(&lines)
    }

    fn find(&self, id: &str) -> Outcome<Suggestion> {
        let there = self.reflection.suggestions();
        let mut named = there
            .into_iter()
            .filter(|one| short(one) == id || one.id == id);
        match (named.next(), named.next()) {
            (Some(one), None) if one.state == State::Waits => Ok(one),
            (Some(_), None) => Err(refused(DECIDED)),
            (Some(_), Some(_)) => Err(refused(format!("{id} stands for more than one"))),
            (None, _) => Err(refused(format!(
                "there is no suggestion {id}; reflect show has them all"
            ))),
        }
    }

    fn may_write(&self) -> Outcome<()> {
        match self.session.work_origin() {
            Some(WorkOrigin::Owner) => Ok(()),
            _ => Err(refused(
                "only a turn that the user started, with nothing from outside in it, can change a \
                 suggestion",
            )),
        }
    }

    fn has_no_secret(&self, text: &str) -> Outcome<()> {
        match self.session.redact_text(text) == text {
            true => Ok(()),
            false => Err(refused("it holds a secret that Servo knows")),
        }
    }

    fn revise(&self, id: &str, kind: Option<Change>) -> Outcome<String> {
        self.may_write()?;
        let now = self.find(id)?;
        if matches!(now.does, Does::Correct(_)) {
            // Others read it under the owner's name.
            return Err(refused(
                "only the user can change what is right there: they can edit it with e in \
                 /reflect",
            ));
        }
        let kind = kind.unwrap_or(now.kind());
        if kind == Change::Hooks {
            return Err(refused(HOOK));
        }
        if !self.reflection.may(kind) {
            return Err(refused(
                "the user has turned that kind of suggestion off in reflection.changes",
            ));
        }
        let text = std::str::from_utf8(&self.stdin).map_err(|_| misused("it has to be text"))?;
        let sources = self.reflection.workflows.get();
        let does = match kind {
            Change::Workflows => rewritten(&now.does, text, sources.as_deref())?,
            Change::Agents => {
                let sources = self.reflection.agents.get();
                redefined(&now.does, text, sources.as_deref())?
            }
            Change::Skills => {
                let sources = self.reflection.skills.get();
                reskilled(&now.does, text, sources.as_deref())?
            }
            _ => revised(&now.does, kind, text)?,
        };
        if does == now.does {
            return Ok(format!("{id} says that already\n"));
        }
        let says = suggest::says(&does);
        self.has_no_secret(&says)?;
        if let Does::Workflow(Flow { text, .. })
        | Does::Agent(Helper { text, .. })
        | Does::Skill(Skill { text, .. }) = &does
        {
            self.has_no_secret(text)?;
            let root = self.reflection.root.as_deref();
            let root = root.ok_or_else(|| refused("there is no project here"))?;
            suggest::file_edit(root, &does).map_err(refused)?;
        }
        if let Does::Line { .. } = does {
            if let Some(why) = crate::weaken::weakens(&now.says(), &says) {
                return Err(refused(format!(
                    "{why}, so only the user can write that: they can edit it with e in /reflect"
                )));
            }
            let project = self.reflection.project();
            let project = project.ok_or_else(|| refused("the context_files plugin is off"))?;
            match suggest::edits(&project, &does) {
                Ok(Some(_)) => {}
                Ok(None) => return Err(refused(suggest::SAID)),
                Err(why) => return Err(refused(why)),
            }
        }
        let was = suggest::said_before(&now.does);
        self.change(&now, |there, at| {
            match suggest::standing(there, &does, Some(&now.id)) {
                Some(State::Declined) => return Err("the user declined that before"),
                Some(_) => return Err("another suggestion says that already"),
                None => {}
            }
            let one = &mut there[at];
            let before = std::mem::replace(&mut one.does, does);
            one.before.get_or_insert(before);
            Ok(())
        })?;
        Ok(format!(
            "changed {id}; it said: {}\nIt waits for the user in /reflect.\n",
            plain(&was)
        ))
    }

    fn note(&self, id: &str, why: &str) -> Outcome<String> {
        self.may_write()?;
        let now = self.find(id)?;
        let why = crate::line(why, WHY);
        if why.is_empty() {
            return Err(misused("the reason is empty"));
        }
        self.has_no_secret(&why)?;
        self.change(&now, |there, at| {
            there[at].note = Some(why);
            Ok(())
        })?;
        Ok(format!(
            "noted for {id}; the user can decline it in /reflect\n"
        ))
    }

    /// Change the suggestion that is `now`, when it still is.
    fn change(
        &self,
        now: &Suggestion,
        change: impl FnOnce(&mut Vec<Suggestion>, usize) -> std::result::Result<(), &'static str> + Send,
    ) -> Outcome<()> {
        let reflection = &self.reflection;
        let done = reflection
            .kept
            .change_suggestions(&reflection.project, |there| {
                let at = there.iter().position(|one| one.id == now.id);
                match at.map(|at| (at, &there[at])) {
                    Some((at, one)) if one.state == State::Waits && one.does == now.does => {
                        change(there, at)
                    }
                    Some((_, one)) if one.state == State::Waits => {
                        Err("the user changed it at the same time; look at it again")
                    }
                    _ => Err(DECIDED),
                }
            });
        // This is on a thread that may wait.
        let done = tokio::runtime::Handle::current().block_on(done);
        done.map_err(|error| refused(format!("it could not be written down: {error}")))?
            .map_err(refused)
    }
}

pub(crate) struct ReflectCommand(pub(crate) Arc<Reflection>);

/// Whether `argv` only asks how the command is used.
fn asks_help(argv: &[Option<String>]) -> bool {
    matches!(argv, [Some(word)] if word == "--help" || word == "-h")
}

#[async_trait]
impl Command for ReflectCommand {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new(NAME, SUMMARY, HELP)
    }

    fn purpose(&self) -> Option<&str> {
        Some(PURPOSE)
    }

    /// A suggestion is not the project, and it is all that this writes.
    fn honors_read_only(&self) -> bool {
        true
    }

    async fn effect(&self, _: &[String]) -> CommandEffect {
        CommandEffect::Session
    }

    fn model_only(&self, argv: &[Option<String>]) -> bool {
        !asks_help(argv)
    }

    fn has_model_only(&self) -> bool {
        true
    }

    /// It does its work inside Servo, and what it starts is held to the session's own network.
    fn has_network(&self) -> bool {
        false
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let outcome = match (read(&invocation.argv), invocation.session.clone()) {
            (Err(refusal), _) => Err(refusal),
            (Ok(_), None) => Err(refused("reflect works only in a session")),
            (Ok(request), Some(session)) => {
                let call = Call {
                    reflection: Arc::clone(&self.0),
                    session,
                    stdin: invocation.stdin.unwrap_or_default(),
                };
                tokio::task::spawn_blocking(move || call.run(request))
                    .await
                    .map_err(|error| Error::Other(format!("reflect stopped: {error}")))?
            }
        };
        let (code, written) = match outcome {
            Ok(text) => (0, io.stdout().write_all(text.as_bytes()).await),
            Err(Refusal { code, text }) => {
                let text = format!("error: {text}\n");
                (code, io.stderr().write_all(text.as_bytes()).await)
            }
        };
        written.map_err(|error| Error::Other(format!("could not write the output: {error}")))?;
        Ok(code)
    }
}

#[cfg(test)]
mod tests;
