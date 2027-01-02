//! Servo's questions as an editor puts them.
//!
//! The editor draws each one its own way, and may show no more than its title and the names
//! of the choices. So the title is Servo's, the text has the whole of what is asked about, and
//! each choice says all that it does. Nothing that the model or a repository wrote can be
//! taken for Servo's words: it is spelled out, and stands as code or is escaped.

use std::borrow::Cow;
use std::path::Path;

use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::protocol::rpc::TrustNeed;
use servo_agent_plugin_sdk::view::{GrantBlock, PermissionBlock, QuestionBlock, SandboxBlock};
use servo_agent_plugin_sdk::{
    ApprovalDecision, AskingAgent, Escalation, GrantDecision, GrantRequest, NetworkGrant,
    PermissionAccess, PermissionAnswer, PermissionCause, PermissionItem, PermissionKind,
    PermissionPattern, QuestionLook, QuestionReply, is_hidden, preview_of, question_in_brief,
};

use crate::acp::{ChoiceKind, FormAnswer, PermissionChoice, PermissionOutcome};
use crate::text::{block, code, plain, short, spelled};

/// How many paths and hosts a choice may open. More could not be read there.
const GRANT_MOST: usize = 4;
/// How many denials and files are named.
const NAMED_MOST: usize = 20;

const ONCE: &str = "once";
const SESSION: &str = "session";
const ALWAYS: &str = "always";
const PROJECT: &str = "project";
const NARROW: &str = "narrow";
const UNSANDBOXED: &str = "unsandboxed";
pub(crate) const NO: &str = "no";

/// A question with a few choices.
#[derive(Clone, Debug)]
pub(crate) struct Choosing {
    pub(crate) title: String,
    /// Markdown.
    pub(crate) text: String,
    pub(crate) choices: Vec<PermissionChoice>,
}

fn choice(option_id: &'static str, name: impl Into<String>, kind: ChoiceKind) -> PermissionChoice {
    PermissionChoice {
        option_id,
        name: name.into(),
        kind,
    }
}

fn no() -> PermissionChoice {
    choice(NO, "No", ChoiceKind::RejectOnce)
}

fn asks(agent: &AskingAgent) -> String {
    let (id, label) = (plain(&agent.id), plain(&agent.label));
    format!("Agent {id} ({label}) asks.")
}

/// Which of `offered` was chosen. Anything else is a no.
pub(crate) fn chosen(outcome: Option<PermissionOutcome>, offered: &[PermissionChoice]) -> &str {
    let Some(PermissionOutcome::Selected { option_id }) = outcome else {
        return NO;
    };
    let mut offered = offered.iter().map(|choice| choice.option_id);
    offered.find(|id| *id == option_id).unwrap_or(NO)
}

pub(crate) fn is_no(chosen: &str) -> bool {
    chosen == NO
}

// ---- May this line run? ----

pub(crate) fn permission(asked: &PermissionBlock) -> Choosing {
    let mut text = vec![block(&spelled(&asked.line), "sh")];
    if let Some(agent) = &asked.agent {
        text.push(asks(agent));
    }
    if let Some(view) = &asked.view {
        let (title, server) = (plain(&view.title), code(&format!("mcp-{}", view.server)));
        text.push(format!("The view {title} of {server} asks."));
    }
    if asked.rerun {
        text.push(
            "It already ran once and was stopped at a guarded file. The whole of it runs again, \
             so anything it did happens twice."
                .to_owned(),
        );
    }
    let mut dir = asked.agent.as_ref().and_then(|agent| agent.dir.as_deref());
    if let Some(shell) = &asked.shell {
        text.push(format!("It runs in the shell {}.", code(&shell.name)));
        dir = Some(&shell.dir);
        if !shell.changed.is_empty() {
            let changed: Vec<String> = shell.changed.iter().map(|name| code(name)).collect();
            text.push(format!(
                "Earlier commands in this shell changed {}.",
                changed.join(", ")
            ));
        }
    }
    if let Some(dir) = dir {
        text.push(format!("It runs in {}.", code(&short(Path::new(dir)))));
    }
    if let Some(why) = &asked.unreadable {
        text.push(format!(
            "It could not be read: {}. It can only be refused or run once.",
            plain(why)
        ));
    }
    let alone = asked.items.len() == 1;
    for item in &asked.items {
        let why = because(&item.cause);
        let is_whole = alone && item.kind == PermissionKind::Command && item.start.is_some();
        text.push(match is_whole {
            true => {
                let (first, rest) = why.split_at(why.ceil_char_boundary(1));
                format!("{}{rest}.", first.to_uppercase())
            }
            false => format!("- {}: {why}", named(asked, item)),
        });
    }
    let mut choices = vec![choice(ONCE, "Allow once", ChoiceKind::AllowOnce)];
    if let Some(patterns) = patterns(asked) {
        let names: Vec<String> = patterns.iter().map(pattern).collect();
        let names = names.join(", ");
        choices.push(choice(
            SESSION,
            format!("Allow {names} in this session"),
            ChoiceKind::AllowAlways,
        ));
        if asked.items.iter().all(PermissionItem::can_be_always) {
            choices.push(choice(
                ALWAYS,
                format!("Always allow {names}"),
                ChoiceKind::AllowAlways,
            ));
        }
    }
    choices.push(no());
    let begins = asked.items.iter().find_map(|item| match &item.cause {
        PermissionCause::Start { question, .. } => Some(plain(question)),
        _ => None,
    });
    Choosing {
        title: begins.unwrap_or_else(|| {
            let title = match asked.rerun {
                true => "Run this command again?",
                false => "Run this command?",
            };
            title.to_owned()
        }),
        text: text.join("\n\n"),
        choices,
    }
}

pub(crate) fn permitted(asked: &PermissionBlock, chosen: &str) -> PermissionAnswer {
    match (chosen, patterns(asked)) {
        (ONCE, _) => PermissionAnswer::Once,
        (SESSION, Some(patterns)) => PermissionAnswer::Session(patterns),
        (ALWAYS, Some(patterns)) => PermissionAnswer::Always(patterns),
        _ => PermissionAnswer::deny(None),
    }
}

/// What to remember for an answer that outlasts the line, or nothing when some part of it has
/// no pattern that a person could read.
fn patterns(asked: &PermissionBlock) -> Option<Vec<PermissionPattern>> {
    if asked.unreadable.is_some() || asked.items.is_empty() {
        return None;
    }
    let mut patterns = Vec::new();
    for item in &asked.items {
        let glob = item.suggested.as_ref();
        let glob = glob.filter(|glob| !glob.contains(is_hidden))?;
        let pattern = match (item.kind, item.access) {
            (PermissionKind::Command, _) => PermissionPattern::command(glob),
            (_, Some(access)) => PermissionPattern::file(glob, access),
            _ => return None,
        };
        if !patterns.contains(&pattern) {
            patterns.push(pattern);
        }
    }
    Some(patterns)
}

fn pattern(pattern: &PermissionPattern) -> String {
    used(&format!("`{}`", pattern.pattern), pattern.access)
}

fn used(what: &str, access: Option<PermissionAccess>) -> String {
    match access {
        None => what.to_owned(),
        Some(PermissionAccess::Read) => format!("reading {what}"),
        Some(_) => format!("writing {what}"),
    }
}

/// A part of the line that raised the question.
fn named(asked: &PermissionBlock, item: &PermissionItem) -> String {
    if item.kind == PermissionKind::File {
        let path = item.path.as_deref().unwrap_or("a file");
        return used(&code(path), item.access);
    }
    let written = item.start.zip(item.end);
    let written = written.and_then(|(start, end)| asked.line.get(start..end));
    match written.filter(|text| !text.contains('\n')) {
        Some(written) => code(written),
        None => {
            let words = item.words.iter().map(|word| match word {
                None => "\u{2026}".to_owned(),
                Some(word) if word.is_empty() || word.contains(' ') => format!("'{word}'"),
                Some(word) => word.clone(),
            });
            code(&words.collect::<Vec<_>>().join(" "))
        }
    }
}

/// What asked, as a sentence without its subject.
fn because(cause: &PermissionCause) -> String {
    let from = |source: &Option<String>| match source.as_deref() {
        None => String::new(),
        Some("-c") => " from -c".to_owned(),
        Some(file) => format!(" in {}", code(&short(Path::new(file)))),
    };
    match cause {
        PermissionCause::Entry { entry, source, .. } => {
            format!("asked by the entry {}{}", code(entry), from(source))
        }
        PermissionCause::Mode { mode, source, .. } => {
            format!("asked by permission mode {}{}", mode.as_str(), from(source))
        }
        PermissionCause::Guard { reason, .. } => plain(reason),
        PermissionCause::Reviewer {
            reason,
            failed: true,
            ..
        } => format!(
            "the permission reviewer could not check it: {}",
            plain(reason)
        ),
        PermissionCause::Reviewer {
            reason, flagged, ..
        } => {
            let before = match flagged.saturating_sub(1) {
                0 => String::new(),
                1 => ", after 1 other command".to_owned(),
                others => format!(", after {others} other commands"),
            };
            format!(
                "flagged by the permission reviewer{before}: {}",
                plain(reason)
            )
        }
        PermissionCause::Start { about, .. } => match about.first() {
            Some(first) => plain(first),
            None => "you are asked each time".to_owned(),
        },
        _ => "asked by a permission rule".to_owned(),
    }
}

// ---- May it run past the sandbox? ----

/// `line` is the command that was stopped, when it is known.
pub(crate) fn sandbox(asked: &SandboxBlock, line: Option<&str>) -> Choosing {
    let detail = &asked.detail;
    let before = detail.denials.is_empty() && detail.exit_code.is_none();
    let mut text = Vec::new();
    text.extend(line.map(|line| block(&spelled(line), "sh")));
    if before {
        text.push("It reads a secret, which the sandbox blocks.".to_owned());
    } else {
        text.push("The sandbox stopped it at:".to_owned());
        let named = detail.denials.iter().take(NAMED_MOST);
        let mut denials: Vec<String> = named
            .map(|denial| format!("- {} {}", plain(&denial.operation), code(&denial.target)))
            .collect();
        if detail.denials.len() > NAMED_MOST {
            denials.push(format!("- and {} more", detail.denials.len() - NAMED_MOST));
        }
        text.push(denials.join("\n"));
        text.push("The whole of it runs again, so what it already did happens twice.".to_owned());
    }
    if detail.guarded {
        text.push("A deny rule covers part of it, so it stays in the sandbox.".to_owned());
    }
    let mut choices = Vec::new();
    if let Some(grant) = grant(detail) {
        choices.push(choice(
            NARROW,
            format!("Run again with {grant}"),
            ChoiceKind::AllowOnce,
        ));
    }
    if !detail.guarded {
        let name = match before {
            true => "Run without the sandbox",
            false => "Run again without the sandbox",
        };
        choices.push(choice(UNSANDBOXED, name, ChoiceKind::AllowOnce));
    }
    choices.push(no());
    Choosing {
        title: match before {
            true => "Run this command without the sandbox?",
            false => "The sandbox stopped this command. Run it again?",
        }
        .to_owned(),
        text: text.join("\n\n"),
        choices,
    }
}

pub(crate) fn approved(chosen: &str) -> ApprovalDecision {
    match chosen {
        NARROW => ApprovalDecision::AllowOnce,
        UNSANDBOXED => ApprovalDecision::AllowUnsandboxed,
        _ => ApprovalDecision::Deny,
    }
}

/// What the narrow choice opens, unless that is too much to read.
fn grant(detail: &Escalation) -> Option<String> {
    let grant = detail.grant.as_ref()?;
    let mut opens: Vec<String> = grant
        .write
        .iter()
        .map(|path| format!("writing {}", code(path)))
        .collect();
    match &grant.network {
        None => {}
        Some(NetworkGrant::Open) => opens.push("the network open".to_owned()),
        Some(NetworkGrant::Hosts(hosts)) => opens.extend(hosts.iter().map(|host| code(host))),
        // One that this build cannot name is not one to take unread.
        Some(_) => return None,
    }
    (!opens.is_empty() && opens.len() <= GRANT_MOST).then(|| opens.join(", "))
}

// ---- May a job have what the sandbox keeps from it? ----

pub(crate) fn granting(asked: &GrantBlock) -> Choosing {
    let mut text = Vec::new();
    let language = match asked.request {
        GrantRequest::Listen { .. } => "sh",
        GrantRequest::Script { .. } => "js",
        _ => "",
    };
    text.extend(
        asked
            .request
            .detail()
            .map(|line| block(&spelled(&line), language)),
    );
    if let Some(agent) = &asked.agent {
        text.push(asks(agent));
    }
    let mut choices: Vec<_> = asked
        .request
        .choices()
        .iter()
        .filter_map(|decision| match decision {
            GrantDecision::Once if matches!(asked.request, GrantRequest::PageSite { .. }) => {
                Some(choice(ONCE, "Allow for this page", ChoiceKind::AllowOnce))
            }
            GrantDecision::Once => Some(choice(ONCE, "Allow once", ChoiceKind::AllowOnce)),
            GrantDecision::Session => Some(choice(
                SESSION,
                "Allow in this session",
                ChoiceKind::AllowAlways,
            )),
            GrantDecision::Project => Some(choice(
                PROJECT,
                "Always allow in this project",
                ChoiceKind::AllowAlways,
            )),
            _ => None,
        })
        .collect();
    choices.push(no());
    Choosing {
        title: plain(&asked.request.question()),
        text: text.join("\n\n"),
        choices,
    }
}

pub(crate) fn granted(chosen: &str) -> GrantDecision {
    match chosen {
        ONCE => GrantDecision::Once,
        SESSION => GrantDecision::Session,
        PROJECT => GrantDecision::Project,
        _ => GrantDecision::Deny,
    }
}

// ---- A question of the model ----

pub(crate) const ANSWER: &str = "answer";
pub(crate) const CHOICE: &str = "choice";

/// What a form says above its fields, and its fields.
pub(crate) struct Form {
    pub(crate) message: String,
    pub(crate) schema: Value,
}

/// Where to answer a question that comes with a page.
pub(crate) fn elsewhere(asked: &QuestionBlock, session: &str) -> String {
    let resume = code(&format!("servo session resume {session}"));
    format!(
        "Servo waits for an answer that takes a terminal, because there is a page to read \
         first: {} Run {resume} there to answer it, or cancel this turn.",
        plain(&asked.question)
    )
}

/// What the chat says of a question that waits, whose form comes when the turn is over.
pub(crate) fn waits(asked: &QuestionBlock) -> String {
    let named = named_question(asked);
    format!("Servo has a question for you and goes on with its work: {named}")
}

fn named_question(asked: &QuestionBlock) -> String {
    match asked.steps.is_empty() {
        true => brief(&asked.question, &asked.look),
        false => {
            let steps = asked.steps.iter();
            let words = steps.map(|step| brief(&step.question, &step.look));
            words.collect::<Vec<_>>().join(" ")
        }
    }
}

/// The words of a question on one line.
fn brief(question: &str, look: &QuestionLook) -> String {
    match look.markdown {
        true => plain(&question_in_brief(question)),
        false => plain(question),
    }
}

/// What the choices look like, for the chat above the form, which has no place for it.
pub(crate) fn previews(asked: &QuestionBlock) -> Option<String> {
    let parts = parts(asked);
    let shown = parts.iter().flat_map(|part| {
        let shown = part.choices.iter().zip(&part.look.previews);
        let shown = shown.filter(|(_, preview)| !preview.trim().is_empty());
        shown.map(|(choice, preview)| {
            let (text, language) = preview_of(preview);
            let is_word = |c: char| c.is_ascii_alphanumeric() || "+-#".contains(c);
            let language = language.filter(|it| it.chars().all(is_word));
            let lines: Vec<String> = text.lines().map(spelled).collect();
            let lines = lines.join("\n");
            // Markdown goes into the chat as it is, which shows it.
            let is_written = part.look.markdown && text.len() == preview.len();
            let shown = match is_written {
                true => lines,
                false => block(&lines, language.unwrap_or_default()),
            };
            format!("Preview of {}:\n\n{shown}", code(choice))
        })
    });
    let shown: Vec<String> = shown.collect();
    (!shown.is_empty()).then(|| shown.join("\n\n"))
}

/// The questions that are asked together, each as if it was asked by itself.
fn parts(asked: &QuestionBlock) -> Vec<Cow<'_, QuestionBlock>> {
    if asked.steps.is_empty() {
        return vec![Cow::Borrowed(asked)];
    }
    let parts = asked.steps.iter().map(|step| {
        let (id, call) = (asked.question_id.clone(), asked.call_id.clone());
        let mut part = QuestionBlock::new(id, call, step.question.clone());
        part.title = Some(step.title.clone());
        part.choices.clone_from(&step.choices);
        part.multiple = step.multiple;
        part.own_words = step.own_words;
        part.look = step.look.clone();
        Cow::Owned(part)
    });
    parts.collect()
}

/// The name of a field of the question at `at`, when several are asked.
fn field_of(name: &str, at: Option<usize>) -> String {
    match at {
        Some(at) => format!("{name}_{}", at + 1),
        None => name.to_owned(),
    }
}

pub(crate) fn question(asked: &QuestionBlock) -> Form {
    let parts = parts(asked);
    let is_several = !asked.steps.is_empty();
    let agent = asked.agent.iter();
    let agent = agent.map(|agent| spelled(&format!("Agent {} ({})", agent.id, agent.label)));
    let mut message: Vec<String> = agent.collect();
    let mut fields = Map::new();
    let mut required = Vec::new();
    for (at, part) in parts.iter().enumerate() {
        let said = [&part.title, &part.look.warning].into_iter().flatten();
        message.extend(said.map(|text| spelled(text)));
        message.push(spelled(&part.question));
        ask_for(part, is_several.then_some(at), &mut fields, &mut required);
    }
    // Each of several can be left out.
    if is_several {
        required.clear();
    }
    Form {
        message: message.join("\n\n"),
        schema: json!({"type": "object", "properties": fields, "required": required}),
    }
}

/// The fields of the question `asked`, which is the one at `at` when several are asked.
fn ask_for(
    asked: &QuestionBlock,
    at: Option<usize>,
    fields: &mut Map<String, Value>,
    required: &mut Vec<String>,
) {
    let titled_as = |name: &str| match (at, &asked.title) {
        (Some(_), Some(title)) => format!("{}: {name}", spelled(title)),
        _ => name.to_owned(),
    };
    let (answer, choice) = (field_of(ANSWER, at), field_of(CHOICE, at));
    if asked.choices.is_empty() {
        let field = json!({"type": "string", "title": titled_as("Answer")});
        fields.insert(answer.clone(), field);
        if !asked.allow_blank {
            required.push(answer);
        }
        return;
    }
    let offered: Vec<Value> = asked
        .choices
        .iter()
        .enumerate()
        .map(|(at, choice)| json!({"const": choice, "title": titled(asked, at)}))
        .collect();
    let needs_one = at.is_none() && !takes_words(asked);
    let mut field = match asked.multiple {
        true => json!({
            "type": "array", "title": titled_as("Choices"), "minItems": usize::from(needs_one),
            "items": {"anyOf": offered},
        }),
        false => json!({"type": "string", "title": titled_as("Choice"), "oneOf": offered}),
    };
    let picked = asked.look.picked.iter();
    let picked: Vec<_> = picked.filter_map(|at| asked.choices.get(*at)).collect();
    if asked.multiple && !picked.is_empty() {
        field["default"] = json!(picked);
    }
    fields.insert(choice.clone(), field);
    if !asked.look.only_choices {
        let title = titled_as(match asked.own_words {
            true => "Anything to add, or an answer in your own words",
            false => "Anything to add",
        });
        fields.insert(answer, json!({"type": "string", "title": title}));
    }
    if needs_one {
        required.push(choice);
    }
}

/// The choice at `at` with all that is said of it, because a form has no other place for that.
fn titled(asked: &QuestionBlock, at: usize) -> String {
    let look = &asked.look;
    let said = [&asked.choices, &look.groups, &look.about, &look.details];
    let said = said.into_iter().filter_map(|texts| texts.get(at));
    let said: Vec<String> = said
        .filter(|text| !text.is_empty())
        .map(|text| spelled(text))
        .collect();
    let mut said = said;
    if let Some(choice) = said.first_mut().filter(|_| look.recommended == Some(at)) {
        choice.push_str(" (recommended)");
    }
    said.join(" · ")
}

/// Whether an answer needs none of the choices.
fn takes_words(asked: &QuestionBlock) -> bool {
    asked.own_words && !asked.look.only_choices
}

/// The owner's reply. A form that is closed, or that does not say enough, is a no.
pub(crate) fn replied(asked: &QuestionBlock, answer: Option<FormAnswer>) -> QuestionReply {
    let Some(FormAnswer::Accept { content }) = answer else {
        return QuestionReply::Declined;
    };
    let content = content.unwrap_or_default();
    if asked.steps.is_empty() {
        return replied_to(asked, None, &content);
    }
    let parts = parts(asked);
    let replies = parts.iter().enumerate();
    let replies = replies.map(|(at, part)| match replied_to(part, Some(at), &content) {
        QuestionReply::Declined => None,
        reply => Some(reply),
    });
    let replies: Vec<_> = replies.collect();
    match replies.iter().any(Option::is_some) {
        true => QuestionReply::AnsweredSteps(replies),
        false => QuestionReply::Declined,
    }
}

/// The reply to the question `asked`, which is the one at `at` when several are asked.
fn replied_to(
    asked: &QuestionBlock,
    at: Option<usize>,
    content: &Map<String, Value>,
) -> QuestionReply {
    let typed = content.get(&field_of(ANSWER, at)).and_then(Value::as_str);
    if asked.choices.is_empty() {
        return match typed.unwrap_or_default() {
            blank if blank.trim().is_empty() && !asked.allow_blank => QuestionReply::Declined,
            answer => QuestionReply::Answered(answer.to_owned()),
        };
    }
    let picked: Vec<&str> = match content.get(&field_of(CHOICE, at)) {
        Some(Value::String(one)) => vec![one],
        Some(Value::Array(several)) => several.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    let offered = asked.choices.iter();
    let mut choices: Vec<String> = offered
        .filter(|choice| picked.contains(&choice.as_str()))
        .cloned()
        .collect();
    if !asked.multiple {
        choices.truncate(1);
    }
    let context = typed.filter(|text| !asked.look.only_choices && !text.trim().is_empty());
    if choices.is_empty() && !(takes_words(asked) && context.is_some()) {
        return QuestionReply::Declined;
    }
    QuestionReply::AnsweredChoices {
        choices,
        context: context.map(str::to_owned),
    }
}

// ---- A question of a command ----

/// A form for one line of text, which `servo` asks for itself.
pub(crate) fn line(question: &str) -> Form {
    Form {
        message: spelled(question),
        schema: json!({
            "type": "object",
            "properties": {ANSWER: {"type": "string", "title": "Answer"}},
            "required": [ANSWER],
        }),
    }
}

pub(crate) fn typed(answer: Option<FormAnswer>) -> Option<String> {
    let Some(FormAnswer::Accept {
        content: Some(content),
    }) = answer
    else {
        return None;
    };
    content
        .get(ANSWER)
        .and_then(Value::as_str)
        .map(str::to_owned)
}

// ---- Is this project to be trusted? ----

const TRUST: &str = "trust";
const YES: &str = "yes";

pub(crate) fn trust(need: &TrustNeed) -> Form {
    let mut message = vec![format!("Trust the project {}?", code(&short(&need.root)))];
    message.push(
        match need.files.is_empty() && need.keys.is_empty() {
            true => {
                "It has no configuration of its own. Servo asks again when it gets some, which \
                 could run commands on your computer."
            }
            false => {
                "It has configuration of its own, which can run commands on your computer and \
                 change what Servo may do."
            }
        }
        .to_owned(),
    );
    message.extend(need.why.as_deref().map(plain));
    for (what, names) in [("Files", &need.files), ("Settings", &need.keys)] {
        if names.is_empty() {
            continue;
        }
        let mut lines: Vec<String> = names
            .iter()
            .take(NAMED_MOST)
            .map(|name| code(name))
            .collect();
        if names.len() > NAMED_MOST {
            lines.push(format!("and {} more", names.len() - NAMED_MOST));
        }
        let lines = lines.join("\n- ");
        message.push(format!("{what} ({}):\n- {lines}", names.len()));
    }
    message.push(match need.opens_without {
        true => "Without trust, the session opens without this configuration.".to_owned(),
        false => "Without trust, the session does not open.".to_owned(),
    });
    let offered = json!([
        {"const": YES, "title": "Trust"},
        {"const": NO, "title": "Don't trust"},
    ]);
    Form {
        message: message.join("\n\n"),
        schema: json!({
            "type": "object",
            "properties": {TRUST: {"type": "string", "title": "This project", "oneOf": offered}},
            "required": [TRUST],
        }),
    }
}

/// Whether the owner trusts the project. A form that was closed or left as it was says no.
pub(crate) fn trusted(answer: Option<FormAnswer>) -> bool {
    matches!(answer, Some(FormAnswer::Accept { content: Some(content) })
        if content.get(TRUST).and_then(Value::as_str) == Some(YES))
}

#[cfg(test)]
mod tests;
