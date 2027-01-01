//! Permission answers and the mode, between the surface and the session.

use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, PoisonError};

use futures::FutureExt;
use servo_agent_plugin_sdk::{
    ConfigAdmin, Error, EventPayload, FrontendServices, PermissionAnswer, PermissionId,
    PermissionMode, PermissionPattern, PermissionReport, Result, RowValue, SessionHandle,
    StreamItem, Warning,
};

use super::{Attended, panicked};
use crate::app::App;
use crate::calls::{Came, Kind};
use crate::held::Position;

/// Whether folding `item` can change what the status row says about the mode.
pub(super) fn touches_mode(item: &StreamItem) -> bool {
    matches!(
        item,
        StreamItem::Event { event, .. }
            if matches!(
                &event.payload,
                EventPayload::PermissionModeChanged { .. }
                    | EventPayload::SessionHeld { .. }
                    | EventPayload::SessionReleased { .. }
                    | EventPayload::SessionCreated { .. }
                    | EventPayload::SessionResumed { .. }
                    | EventPayload::SessionReloaded { .. }
            )
    )
}

/// Move `session` to the mode after the one it is on. Answers with that mode, and with
/// why `auto` was passed over when it cannot start.
async fn cycle(session: &dyn SessionHandle) -> Result<(PermissionMode, Option<String>)> {
    let next = session.permissions().await?.mode.next();
    match session.set_permission_mode(next).await {
        Err(Error::Invalid(problem)) if next == PermissionMode::Auto => {
            let after = next.next();
            session.set_permission_mode(after).await?;
            Ok((after, Some(problem)))
        }
        set => set.map(|()| (next, None)),
    }
}

/// The mode the person moved a session to while the one that takes its place was on the
/// way, once the session has taken it.
#[derive(Clone, Default)]
pub(super) struct Chosen(Arc<Mutex<Option<PermissionMode>>>);

impl Chosen {
    pub(super) fn of(mode: PermissionMode) -> Self {
        Self(Arc::new(Mutex::new(Some(mode))))
    }

    fn is(&self, mode: PermissionMode) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(mode);
    }

    /// Put `next` in that mode too.
    pub(super) async fn carry(&self, next: &dyn SessionHandle) -> Result<()> {
        let mode = *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match mode {
            Some(mode) => next.set_permission_mode(mode).await,
            None => Ok(()),
        }
    }
}

/// Refuse question `id` if its answer was not `taken`.
///
/// The box closed when the answer was picked, so a question the session goes on
/// asking has nobody left to answer it.
async fn or_refuse(
    session: &dyn SessionHandle,
    id: &PermissionId,
    taken: Result<()>,
) -> Result<()> {
    if taken.is_err() {
        // Already settled is the usual reason, and then this one is refused too.
        let _ = session
            .resolve_permission(id, PermissionAnswer::deny(None))
            .await;
    }
    taken
}

const NOT_PENDING: &str =
    "the question is no longer pending; answer the prompt that is on screen, or ask again";

/// Answer with "always". The session has an `allow` entry written for each of `patterns`
/// once the question is this answer's: here, or by its host when it runs in another
/// process. A write that fails still lets the line run, and the answer holds for this
/// session only.
pub(super) async fn always(
    session: Arc<dyn SessionHandle>,
    config: Option<Arc<dyn ConfigAdmin>>,
    id: PermissionId,
    patterns: Vec<PermissionPattern>,
) -> Vec<Warning> {
    let failed = Arc::new(Mutex::new(None));
    let entries = {
        let (session, patterns, failed) =
            (Arc::clone(&session), patterns.clone(), Arc::clone(&failed));
        async move {
            let mut added = 0;
            // A writer that panicked must not leave the question waiting.
            let writing = write(&session, config, &patterns, &mut added);
            let written = AssertUnwindSafe(writing)
                .catch_unwind()
                .await
                .unwrap_or_else(|panic| Err(Error::Other(panicked(&*panic).to_owned())));
            written.inspect_err(|error| {
                let warning = unwritten(&patterns, added, error);
                *failed.lock().unwrap_or_else(PoisonError::into_inner) = Some(warning);
            })
        }
    };
    let taken = session
        .resolve_permission_always(&id, patterns, entries.boxed())
        .await;
    let taken = or_refuse(&*session, &id, taken).await;
    let failed = failed.lock().unwrap_or_else(PoisonError::into_inner).take();
    let refused = taken.err();
    let refused = refused.map(|error| Warning::new(error.to_string(), NOT_PENDING));
    failed.into_iter().chain(refused).collect()
}

/// Answer question `id` of a session that is not the one on screen, and say what went wrong.
pub(crate) async fn settle(
    session: Arc<dyn SessionHandle>,
    config: Option<Arc<dyn ConfigAdmin>>,
    id: PermissionId,
    answer: PermissionAnswer,
) -> Result<Vec<Warning>> {
    if let PermissionAnswer::Always(patterns) = answer {
        return Ok(always(session, config, id, patterns).await);
    }
    let taken = session.resolve_permission(&id, answer).await;
    or_refuse(&*session, &id, taken).await.map(|()| Vec::new())
}

/// Add each pattern to the user config, counting the ones that are there.
async fn write(
    session: &Arc<dyn SessionHandle>,
    config: Option<Arc<dyn ConfigAdmin>>,
    patterns: &[PermissionPattern],
    added: &mut usize,
) -> Result<()> {
    let Some(config) = config else {
        return Err(Error::Invalid(
            "this surface cannot write the config".to_owned(),
        ));
    };
    for pattern in patterns {
        let key = format!("permissions.commands.{}", quoted(&pattern.pattern));
        config
            .config_set_for_session(session, &key, "allow")
            .await?;
        *added += 1;
    }
    Ok(())
}

/// `text` as the config file writes it: a JSON string, which is also how a key with
/// a space or a dot in it is spelled.
fn quoted(text: &str) -> String {
    serde_json::Value::String(text.to_owned()).to_string()
}

fn unwritten(patterns: &[PermissionPattern], added: usize, error: &Error) -> Warning {
    let named: Vec<String> = patterns
        .iter()
        .map(|pattern| quoted(&pattern.pattern))
        .collect();
    let (there, missing) = named.split_at(added.min(named.len()));
    let missing = missing.first().map_or("the entry", String::as_str);
    let mut hint = format!("add {missing}: \"allow\" to permissions.commands in your config");
    if !there.is_empty() {
        let verb = if there.len() == 1 { "was" } else { "were" };
        hint.push_str(&format!("; {} {verb} added", there.join(", ")));
    }
    Warning::new(
        format!(
            "{missing} could not be added to your config, so it is allowed only for this session: \
             {error}"
        ),
        hint,
    )
}

/// Say that the session is not in the mode that was asked for.
pub(super) fn mode_refused(app: &mut App, error: &Error) {
    let hint = crate::error_hint::hint(
        error,
        "/permissions shows the mode in force; set permissions.mode in your config to choose \
         one for new sessions",
    );
    app.report(
        format!("the permission mode could not be changed: {error}"),
        hint,
    );
}

impl Attended<'_> {
    /// Keep the status row's permission mode in step with the session.
    ///
    /// The session is asked rather than the log: a mode set before the first turn is in
    /// no log yet, and an event names the mode without the one the project asks for.
    pub(super) fn refresh_permissions(&mut self) {
        self.ask_for_mode(Kind::Refresh);
    }

    /// Move the session to the mode after the one it is on.
    pub(super) fn next_mode(&mut self) {
        // What is at work can put another session up, which has to be in the mode that
        // the person last saw.
        self.chosen = self
            .running
            .is_some()
            .then(|| self.chosen.take().unwrap_or_default());
        self.ask_for_mode(Kind::Mode);
    }

    /// Ask for the mode, after moving on from it when that is what `kind` asks for.
    ///
    /// One at a time, in the order they were asked for: a press moves on from the mode the
    /// press before it chose, and the row ends on the last answer.
    fn ask_for_mode(&mut self, kind: Kind) {
        let since = self.shared.app().waiting.position();
        let modes = Arc::clone(&self.monitor.modes);
        let chosen = self.chosen.clone();
        self.call(kind, |session| async move {
            let _turn = modes.lock().await;
            let mut skipped = None;
            let changed = match kind {
                Kind::Mode => cycle(&*session).await.map(|(mode, passed)| {
                    skipped = passed;
                    if let Some(chosen) = chosen {
                        chosen.is(mode);
                    }
                    true
                }),
                _ => Ok(false),
            };
            Came::Mode {
                changed,
                skipped,
                report: session.permissions().await.ok().map(Box::new),
                since,
            }
        });
    }

    /// Show the mode the session is in, and say why it is not the one asked for. A line
    /// sent since the key was meant for that mode, so it does not go in the old one.
    pub(super) fn mode_settled(
        &mut self,
        changed: Result<bool>,
        skipped: Option<String>,
        report: Option<Box<PermissionReport>>,
        since: Position,
    ) {
        let mut app = self.shared.app();
        if let Some(report) = report {
            app.permitted(&report);
        }
        if let Some(problem) = skipped {
            app.report(
                format!("permission mode auto was skipped: {problem}"),
                "/permissions auto tries it again once that is fixed",
            );
        }
        let shown = crate::readout::wants(&app.look.rows, &[RowValue::PermissionMode]);
        match changed {
            Err(error) => {
                mode_refused(&mut app, &error);
                app.give_back_since(since, crate::app::ERROR_ABOVE);
            }
            // The key did something, and no line on screen shows it.
            Ok(true) if !shown => app.say_mode(),
            Ok(_) => {}
        }
    }

    /// Send an answer on. "Always" goes by way of the config file, on a task of its
    /// own: the write is synced to disk, and the loop has frames to draw meanwhile.
    pub(super) fn answer_permission(&mut self, id: PermissionId, answer: PermissionAnswer) {
        if let PermissionAnswer::Always(patterns) = answer {
            let config = self.shared.config();
            self.call(Kind::Ask, |session| {
                let saving = tokio::spawn(always(session, config, id, patterns));
                async move { Came::Saved(saving.await.unwrap_or_default()) }
            });
        } else {
            self.call(Kind::Ask, |session| async move {
                let taken = session.resolve_permission(&id, answer).await;
                Came::Permitted(or_refuse(&*session, &id, taken).await)
            });
        }
    }

    pub(super) fn permitted(&self, taken: Result<()>) {
        if let Err(error) = taken {
            let hint = crate::error_hint::hint(&error, NOT_PENDING);
            self.shared.app().report(error.to_string(), hint);
        }
    }
}

#[cfg(test)]
mod tests;
