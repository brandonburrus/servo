//! Who let a command run or kept it from running, and why, in words.

use servo_agent_sdk::{
    Allowance, AllowedBy, ApprovalBy, EventPayload, InspectedStep, PagePart, PermissionAccess,
    PermissionCause, PermissionDecision, PermissionItem, PermissionMode, PermissionVerdict,
    ReviewAnswer, ReviewContext, ReviewResult, Role,
};

use super::book::Book;
use super::figures::{time, tokens};
use super::sheets::toned;
use super::words::{asked_reviewer, first};

/// The question that a yes to excuses a harm.
const ASKED_FOR: &str = "asked_for";

/// Why a command ran that nobody was asked about, as a sentence.
pub(super) fn ran_because(allowed: &Allowance) -> String {
    let auto = allowed.mode == Some(PermissionMode::Auto);
    let without = match auto {
        true => "It ran without a review",
        false => "It ran without a question",
    };
    let place = allowed
        .source
        .as_ref()
        .map_or_else(String::new, |source| format!(" in {source}"));
    let entry = allowed.entry.as_deref();
    let why = match (allowed.by, entry) {
        (AllowedBy::ReadOnly, _) => {
            "because it only reads, or changes nothing but the session".to_owned()
        }
        (AllowedBy::Entry, Some(entry)) => {
            format!("because the entry \"{entry}\"{place} allows it")
        }
        (AllowedBy::Entry, None) => "because an entry in your config allows it".to_owned(),
        (AllowedBy::Session, Some(entry)) => {
            format!("because you allowed \"{entry}\" for this session")
        }
        (AllowedBy::Session, None) => "because you allowed it for this session".to_owned(),
        (AllowedBy::Mode, _) if auto => {
            "because it only starts an agent, whose own commands are each checked".to_owned()
        }
        (AllowedBy::Mode, _) => {
            let mode = allowed.mode.map_or("all", PermissionMode::as_str);
            format!("because the permission mode is {mode}{place}")
        }
        (AllowedBy::ProjectEdit, _) => {
            "because it only edits the project's files, and the edit can be undone".to_owned()
        }
        (AllowedBy::Reviewer, _) => return "The reviewer let it run.".to_owned(),
        (AllowedBy::Owner, _) => return "You let it run.".to_owned(),
        _ => return "Something this version of Servo does not know let it run.".to_owned(),
    };
    format!("{without}, {why}.")
}

/// Who or what let the command of `step` run, when the log says so.
pub(super) fn let_run_by(step: &InspectedStep) -> Option<&'static str> {
    let allowed = step.events.iter().find_map(|event| match &event.payload {
        EventPayload::ToolStarted { allowed, .. } => allowed.as_ref(),
        _ => None,
    })?;
    match allowed.by {
        AllowedBy::ReadOnly => Some("Read only"),
        AllowedBy::Entry => Some("Rule"),
        AllowedBy::Mode => Some("Mode"),
        AllowedBy::ProjectEdit => Some("Project edit"),
        AllowedBy::Reviewer => Some("Reviewer"),
        AllowedBy::Session | AllowedBy::Owner => Some("You"),
        _ => None,
    }
}

/// What came of a review. `held` says that the command did not run for it.
pub(super) fn reviewed(review: &EventPayload, held: bool) -> Vec<PagePart> {
    let EventPayload::PermissionReviewed {
        context,
        answers,
        flag_above,
        result,
        reason,
        latency_ms,
        error,
        ..
    } = review
    else {
        return Vec::new();
    };
    let asked = !answers.is_empty();
    let (heading, tone) = match (result, held) {
        (ReviewResult::Allow, _) => ("Reviewed, and allowed", Role::User),
        (ReviewResult::Flag, true) if asked => ("Held back by the reviewer, not run", Role::Warn),
        (ReviewResult::Flag, true) => ("Held back without a review, not run", Role::Warn),
        (ReviewResult::Flag, false) if asked => ("Flagged by the reviewer", Role::Warn),
        (ReviewResult::Flag, false) => ("Flagged without a review", Role::Warn),
        _ => ("The review failed", Role::Warn),
    };
    let mut parts = vec![toned(heading, tone)];
    parts.extend(
        [reason, error]
            .into_iter()
            .flatten()
            .filter(|why| !why.is_empty())
            .map(|why| PagePart::text(sentence(why))),
    );
    if !asked {
        return parts;
    }
    answered(&mut parts, answers);
    let mut how = format!("answered in {}", time(*latency_ms));
    if let Some(cutoff) = flag_above {
        how = format!("{how}, counts a yes from {}", percent(*cutoff));
    }
    parts.push(PagePart::field("Reviewer", how));
    let saw = match context {
        ReviewContext::Minimal => "the command, your messages, and facts about the project",
        ReviewContext::Scripts => {
            "the command, your messages, facts about the project, earlier commands, and the \
             scripts it runs"
        }
        _ => "the command, your messages, facts about the project, and earlier commands",
    };
    parts.push(PagePart::field("It saw", saw));
    parts
}

/// The answers that decided a review, each on a line of its own, and the others together.
fn answered(parts: &mut Vec<PagePart>, answers: &[ReviewAnswer]) {
    let excuses = |answer: &ReviewAnswer| answer.id == ASKED_FOR || answer.id.starts_with("allow.");
    let concerned = answers.iter().any(|answer| answer.yes && !excuses(answer));
    let (mut told, rest): (Vec<_>, Vec<_>) = answers
        .iter()
        .partition(|answer| concerned && (answer.yes || answer.id == ASKED_FOR));
    told.sort_by(|one, other| {
        let key = |answer: &ReviewAnswer| answer.probability.unwrap_or_default();
        excuses(one)
            .cmp(&excuses(other))
            .then(key(other).total_cmp(&key(one)))
    });
    for answer in told {
        let said = if answer.yes { "Yes" } else { "No" };
        parts.push(PagePart::Field {
            name: match answer.probability {
                Some(likely) => format!("{said}, {}", percent(likely)),
                None => said.to_owned(),
            },
            value: asks(&answer.id),
            tone: match excuses(answer) == answer.yes {
                true => Role::Prose,
                false => Role::Warn,
            },
        });
    }
    // With nothing to excuse, whether it was asked for made no difference.
    let concerns: Vec<_> = rest.iter().filter(|answer| !excuses(answer)).collect();
    if concerns.is_empty() {
        return;
    }
    let most = concerns
        .iter()
        .filter_map(|answer| answer.probability)
        .max_by(f64::total_cmp);
    let count = concerns.len();
    parts.push(PagePart::Field {
        name: most.map_or_else(
            || "No".to_owned(),
            |most| format!("No, up to {}", percent(most)),
        ),
        value: match (concerned, count) {
            (true, 1) => "The other concern".to_owned(),
            (true, _) => format!("The other {count} concerns"),
            (false, 1) => "The one concern".to_owned(),
            (false, _) => format!("All {count} concerns"),
        },
        tone: Role::Dim,
    });
}

/// What the question `id` asks, in a few words. An id names it: `harm.rewrites_history`.
pub(crate) fn asks(id: &str) -> String {
    if id == ASKED_FOR {
        return "You asked for exactly this".to_owned();
    }
    let (kind, name) = id.split_once('.').unwrap_or(("", id));
    match kind {
        "allow" => return format!("Fits what your policy calls fine, entry {name}"),
        "flag" => return format!("Fits what your policy calls for care with, entry {name}"),
        _ => {}
    }
    sentence(&name.replace('_', " "))
        .trim_end_matches('.')
        .to_owned()
}

fn percent(likely: f64) -> String {
    format!("{:.0}%", likely.clamp(0.0, 1.0) * 100.0)
}

/// `text` with a capital first and a full stop last.
fn sentence(text: &str) -> String {
    let text = text.trim();
    let mut rest = text.chars();
    let text: String = rest
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .chain(rest)
        .collect();
    match text.ends_with(['.', '!', '?']) {
        true => text,
        false => format!("{text}."),
    }
}

impl Book {
    /// What the reviewer was sent about the command at `row`.
    pub(super) fn review(&self, row: usize) -> Vec<PagePart> {
        let Some((log, step)) = self.step(row) else {
            return Vec::new();
        };
        let mut parts = Vec::new();
        for req_id in asked_reviewer(step) {
            let model = step.events.iter().find_map(|event| match &event.payload {
                EventPayload::ModelSideRequest {
                    req_id: asked,
                    provider,
                    model,
                    ..
                } if asked == req_id => Some(format!("{provider}/{model}")),
                _ => None,
            });
            parts.extend(model.map(|model| PagePart::field("Model", self.names.text(&model))));
            let sent = match log.sent.review(req_id) {
                Ok(sent) => sent,
                Err(why) => {
                    parts.push(PagePart::note(why.to_string()));
                    continue;
                }
            };
            parts.push(PagePart::field("Size", tokens(sent.kept.len())));
            parts.push(PagePart::heading("What it was shown"));
            parts.push(PagePart::text(sent.state));
            parts.push(PagePart::heading("What it was asked"));
            for (id, text) in sent.questions {
                parts.push(PagePart::Fold {
                    name: asks(&id),
                    preview: first(&text),
                    size: id,
                    new: false,
                    open: false,
                    parts: vec![PagePart::text(text)],
                });
            }
            parts.push(PagePart::heading("How it was told to answer"));
            parts.push(PagePart::text(sent.instructions));
        }
        parts
    }

    /// The same, as it is kept.
    pub(super) fn review_body(&self, row: usize) -> Vec<PagePart> {
        let Some((log, step)) = self.step(row) else {
            return Vec::new();
        };
        asked_reviewer(step)
            .flat_map(|req_id| match log.sent.review(req_id) {
                Ok(sent) => vec![
                    PagePart::note(format!(
                        "What was sent as {req_id}, as it is kept. The format that the model's \
                         API puts around it is not in it."
                    )),
                    PagePart::Output { text: sent.kept },
                ],
                Err(why) => vec![PagePart::note(why.to_string())],
            })
            .collect()
    }
}

pub(super) fn who(by: ApprovalBy) -> &'static str {
    match by {
        ApprovalBy::User => "You",
        ApprovalBy::Hook => "A plugin",
        _ => "The rules",
    }
}

pub(super) fn decided(answer: PermissionDecision, by: ApprovalBy) -> PagePart {
    let who = who(by);
    match (answer, by) {
        (PermissionDecision::Deny, ApprovalBy::User) => {
            toned("You were asked, and said no", Role::Alert)
        }
        (PermissionDecision::Deny, _) => toned(format!("{who} refused it"), Role::Warn),
        (PermissionDecision::Session, _) => {
            toned(format!("{who} allowed it for this session"), Role::User)
        }
        (PermissionDecision::Always, _) => {
            toned(format!("{who} allowed it from now on"), Role::User)
        }
        _ => toned(format!("{who} allowed it"), Role::User),
    }
}

/// Why Servo asked about a line, as a sentence. `reviewed` says that a review of it was not
/// a yes, which stands over this.
pub(super) fn asked_because(
    items: &[PermissionItem],
    unreadable: Option<&str>,
    rerun: bool,
    reviewed: bool,
) -> Option<String> {
    if rerun {
        return Some(
            "Servo asked because the command had already run once, and was stopped at a guarded \
             file."
                .to_owned(),
        );
    }
    if let Some(why) = unreadable {
        return Some(format!(
            "Servo asked because it could not read the command: {why}."
        ));
    }
    let by_reviewer = items.iter().find_map(|item| match &item.cause {
        PermissionCause::Reviewer {
            reason,
            flagged,
            failed,
            ..
        } => Some((reason.trim_end_matches('.'), *flagged, *failed)),
        _ => None,
    });
    if let Some((reason, flagged, failed)) = by_reviewer {
        return Some(match (failed, reviewed) {
            (true, true) => "Servo asked because the reviewer gave no answer.".to_owned(),
            (true, false) => {
                format!("Servo asked because the reviewer gave no answer: {reason}.")
            }
            (false, true) if flagged > 1 => format!(
                "Servo asked because the reviewer flagged this, and {flagged} commands since \
                 your last message."
            ),
            (false, true) => "Servo asked because the reviewer flagged this.".to_owned(),
            // It was held back the first time, and is not reviewed again.
            (false, false) => format!(
                "Servo asked because the agent ran the same command again after it was held \
                 back: {reason}."
            ),
        });
    }
    // What one cause asked about is said together.
    let mut asked: Vec<(&PermissionCause, Vec<String>)> = Vec::new();
    for item in items {
        if item.verdict != PermissionVerdict::Ask {
            continue;
        }
        let name = item_name(item);
        match asked.iter_mut().find(|(cause, _)| *cause == &item.cause) {
            Some((_, names)) if names.contains(&name) => {}
            Some((_, names)) => names.push(name),
            None => asked.push((&item.cause, vec![name])),
        }
    }
    let reasons: Vec<String> = asked
        .into_iter()
        .map(|(cause, names)| {
            let names = names.join(", ");
            match cause {
                PermissionCause::Entry { entry, source, .. } => {
                    let place = source
                        .as_ref()
                        .map_or_else(String::new, |source| format!(" in {source}"));
                    format!("the entry \"{entry}\"{place} asks about {names}")
                }
                PermissionCause::Mode { mode, .. } => {
                    let mode = mode.as_str();
                    format!("the permission mode is {mode}, and no entry covers {names}")
                }
                PermissionCause::Guard { reason, .. } => format!("of {reason}"),
                PermissionCause::Start { .. } => format!("{names} starts work of its own"),
                _ => format!("a permission rule asks about {names}"),
            }
        })
        .collect();
    (!reasons.is_empty()).then(|| format!("Servo asked because {}.", reasons.join("; and ")))
}

/// What a question was about: a command by its first words, or a file by its use.
fn item_name(item: &PermissionItem) -> String {
    if let Some(path) = &item.path {
        return match item.access {
            Some(PermissionAccess::Read) => format!("reading {path}"),
            _ => format!("writing {path}"),
        };
    }
    let words = item.words.iter().map(|word| word.as_deref().unwrap_or("…"));
    first(&words.collect::<Vec<_>>().join(" "))
}
