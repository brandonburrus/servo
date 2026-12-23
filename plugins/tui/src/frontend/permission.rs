//! Permission answers and the mode, between the surface and the session.

use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use futures::FutureExt;
use servo_agent_sdk::{
    ConfigAdmin, Error, EventPayload, FrontendServices, PermissionAnswer, PermissionId,
    PermissionPattern, Result, SessionHandle, StreamItem, Warning,
};
use tokio::task::{JoinError, JoinSet};

use super::{Attended, panicked};
use crate::surface::Shared;

/// "Always" answers on their way to the config file, each with what to tell the
/// person once it is settled.
pub(super) type Saving = JoinSet<Vec<Warning>>;

/// Keep the status row's permission mode in step with the session.
///
/// The session is asked rather than the log: a mode set before the first turn is in
/// no log yet, and an event names the mode without the one the project asks for.
pub(super) async fn refresh(shared: &Shared, session: &dyn SessionHandle) {
    if let Ok(report) = session.permissions().await {
        shared.app().permitted(&report);
    }
}

/// Whether folding `item` can change what the status row says about the mode.
pub(super) fn touches_mode(item: &StreamItem) -> bool {
    matches!(
        item,
        StreamItem::Event { event, .. }
            if matches!(
                &event.payload,
                EventPayload::PermissionModeChanged { .. }
                    | EventPayload::SessionCreated { .. }
                    | EventPayload::SessionResumed { .. }
                    | EventPayload::SessionReloaded { .. }
            )
    )
}

/// Move the session to the mode after the one it is on.
pub(super) async fn cycle(shared: &Shared, session: &dyn SessionHandle) {
    let changed = match session.permissions().await {
        Ok(report) => session.set_permission_mode(report.mode.next()).await,
        Err(error) => Err(error),
    };
    if let Err(error) = changed {
        let hint = crate::error_hint::hint(
            &error,
            "/permissions shows the mode in force; set permissions.mode in your config to choose \
             one for new sessions",
        );
        shared.app().report(
            format!("the permission mode could not be changed: {error}"),
            hint,
        );
    }
    refresh(shared, session).await;
}

/// Give the session `answer`.
///
/// The box closed when the answer was picked, so a question the session goes on
/// asking has nobody left to answer it: one whose answer is not taken is refused.
async fn resolve(
    session: &dyn SessionHandle,
    id: &PermissionId,
    answer: PermissionAnswer,
) -> Result<()> {
    let taken = session.resolve_permission(id, answer).await;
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

/// Write an `allow` entry for each of `patterns`, then answer. A write that fails
/// still lets the line run, and the answer holds for this session only.
async fn always(
    session: Arc<dyn SessionHandle>,
    config: Option<Arc<dyn ConfigAdmin>>,
    id: PermissionId,
    patterns: Vec<PermissionPattern>,
) -> Vec<Warning> {
    let mut added = 0;
    let writing = AssertUnwindSafe(write(&session, config, &patterns, &mut added)).catch_unwind();
    // A writer that panicked must not leave the question waiting.
    let written = writing
        .await
        .unwrap_or_else(|panic| Err(Error::Other(panicked(&*panic).to_owned())));
    let mut warnings = Vec::new();
    let answer = match written {
        Ok(()) => PermissionAnswer::Always(patterns),
        Err(error) => {
            warnings.push(unwritten(&patterns, added, &error));
            PermissionAnswer::Session(patterns)
        }
    };
    if let Err(error) = resolve(&*session, &id, answer).await {
        warnings.push(Warning::new(error.to_string(), NOT_PENDING));
    }
    warnings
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

impl Attended<'_> {
    /// Send an answer on. "Always" goes by way of the config file, on a task of its
    /// own: the write is synced to disk, and the loop has frames to draw meanwhile.
    pub(super) async fn answer_permission(&mut self, id: PermissionId, answer: PermissionAnswer) {
        if let PermissionAnswer::Always(patterns) = answer {
            let session = Arc::clone(self.session);
            self.saving
                .spawn(always(session, self.shared.config(), id, patterns));
        } else if let Err(error) = resolve(&**self.session, &id, answer).await {
            let hint = crate::error_hint::hint(&error, NOT_PENDING);
            self.shared.app().report(error.to_string(), hint);
        }
    }

    /// Say what a settled "always" answer had to say. One that was cut off, which
    /// only leaving does, has nobody to say it to.
    pub(super) fn saved(&mut self, saved: std::result::Result<Vec<Warning>, JoinError>) {
        for warning in saved.unwrap_or_default() {
            self.shared.warn(&warning);
        }
        self.dirty = true;
    }
}

#[cfg(test)]
mod tests;
