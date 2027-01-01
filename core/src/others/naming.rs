//! What an `&` in a message can name: another session, by its title or its ID.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    Completion, CompletionKind, Completions, NameNote, NameSign, NameSource, NamedLine,
    NamedSession, OtherSession, OtherSessions, OtherState, Reference, Result, SessionOps,
    session_note_line,
};

use super::finding::{Matching, Scope};

/// The names after an `&`. The rows for them come from the session, which knows which others
/// there are.
pub(crate) struct Named;

#[async_trait]
impl NameSource for Named {
    fn id(&self) -> &str {
        "sessions"
    }

    fn sign(&self) -> NameSign {
        NameSign::And
    }

    fn holds(&self, _name: &str, _quoted: bool) -> bool {
        true
    }

    async fn complete(&self, _typed: &str) -> Completions {
        Completions::default().with_absent(true)
    }

    async fn resolve(&self, _name: &str) -> Result<Option<Reference>> {
        Ok(None)
    }

    async fn note(&self, line: &NamedLine, session: Arc<dyn SessionOps>) -> Option<NameNote> {
        // One that takes no part in this has nothing that an `&` could name.
        let others = session.other_sessions().ok()?;
        let names = line.names.iter();
        let written: Vec<&str> = names
            .filter_map(|name| line.text.get(name.range.clone()))
            .collect();
        note(&written, &*others).await.map(NameNote::new)
    }
}

/// How the note about named sessions begins, before a line for each.
pub(super) const NOTE_BEGINS: &str = "The user's message names these sessions:\n";

/// What the model is told of the names `written`, each with its `&`.
pub(super) async fn note(written: &[&str], others: &dyn OtherSessions) -> Option<String> {
    let mut found: Vec<(&str, NamedSession)> = Vec::new();
    for name in written {
        if found.iter().any(|(before, _)| before == name) {
            continue;
        }
        let bare = name.trim_start_matches('&');
        let title = bare.strip_prefix('"').and_then(|it| it.strip_suffix('"'));
        let named = others.named(title.unwrap_or(bare), title.is_none()).await;
        let named = named.unwrap_or_default().into_iter();
        found.extend(named.map(|session| (*name, session)));
    }
    told(&found)
}

/// What the model is told of the sessions `found`, each with how the owner wrote its name.
/// The owner approves every word of it.
fn told(found: &[(&str, NamedSession)]) -> Option<String> {
    let mut text = NOTE_BEGINS.to_owned();
    for (written, NamedSession { session, .. }) in found {
        let state = match session.state {
            OtherState::Working => "is working",
            OtherState::NeedsUser => "waits for the user",
            OtherState::Idle => "is idle",
            _ => "is saved and not open",
        };
        let _ = writeln!(
            text,
            "{}",
            session_note_line(written, &session.short, state)
        );
    }
    let (one, id) = match found {
        [] => return None,
        [(_, only)] => ("it", only.session.short.as_str()),
        _ => ("one", "<id>"),
    };
    let all = match found.iter().any(|(_, named)| named.is_elsewhere) {
        true => " --all",
        false => "",
    };
    let _ = write!(
        text,
        "Ask what {one} knows with: session ask {id} \"<question>\"{all}"
    );
    // A saved one gets no message and is finished already.
    if found
        .iter()
        .any(|(_, named)| named.session.state != OtherState::Saved)
    {
        let _ = write!(
            text,
            "\nTell {one} something with: session send {id} \"<message>\"{all}\nWait until {one} \
             is done with: wake {id}{all}"
        );
    }
    Some(text)
}

/// The rows of `matching`, for a list after an `&`.
pub(super) fn rows(matching: Matching, scope: Scope) -> Completions {
    let mut rows: Vec<Completion> = matching
        .sessions
        .into_iter()
        .map(|(session, has_own_title)| row(&session, has_own_title, scope))
        .collect();
    if let Some(more) = matching.elsewhere {
        rows.push(Completion::new("", more).with_kind(Some(CompletionKind::Elsewhere)));
    }
    let nothing_here = rows.is_empty() && !matching.has_any;
    Completions::new(rows).with_absent(nothing_here)
}

fn row(session: &OtherSession, has_own_title: bool, scope: Scope) -> Completion {
    let title = session.title.as_deref();
    let quoted = title.map(|title| format!("\"{title}\""));
    let value = match &quoted {
        Some(quoted) if has_own_title => quoted.clone(),
        _ => session.short.clone(),
    };
    let project = Path::new(&session.cwd).file_name();
    let project = project.filter(|_| scope == Scope::Everywhere);
    let detail: Vec<String> = project
        .map(|name| crate::host::one_line(&name.to_string_lossy(), 40))
        .into_iter()
        .chain([session.state.as_str().to_owned(), session.short.clone()])
        .collect();
    let row = Completion::new(value, detail.join(" · "));
    match quoted {
        Some(quoted) => row.with_label(quoted),
        None => row,
    }
}
