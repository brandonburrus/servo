//! A permission question answered by a client, and the config entry behind "always".
//!
//! The entry has to be written before the session is answered, so everything the session
//! would refuse is refused here first: a client must not be able to leave an `allow`
//! entry behind that answered nothing.

use std::collections::HashSet;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures::FutureExt as _;
use servo_agent_sdk::{
    Error, EventPayload, PermissionAnswer, PermissionId, PermissionItem, PermissionPattern, Result,
    SessionHandle, WarnParams, WatchFrom,
};

use super::link::Link;
use super::server::Shared;
use crate::hooks::panic_message;
use crate::permissions::Allowed;

/// The questions that have an answer, or are being given one.
///
/// A question whose answer was taken stays here: the session's record of it comes a
/// moment later, and a second answer in between must not write an entry.
#[derive(Default)]
pub(super) struct Answered(Mutex<HashSet<PermissionId>>);

impl Answered {
    fn ids(&self) -> MutexGuard<'_, HashSet<PermissionId>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The one answer a question is being given. Dropping it lets another be given.
struct Claim {
    host: Arc<Shared>,
    id: PermissionId,
    taken: bool,
}

impl Claim {
    fn on(host: Arc<Shared>, id: PermissionId) -> Result<Self> {
        if !host.answered.ids().insert(id.clone()) {
            return Err(Error::Invalid(format!(
                "permission {id} is being answered or has been"
            )));
        }
        Ok(Self {
            host,
            id,
            taken: false,
        })
    }

    async fn give(&mut self, answer: PermissionAnswer) -> Result<()> {
        self.host
            .session
            .resolve_permission(&self.id, answer)
            .await?;
        self.taken = true;
        Ok(())
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if !self.taken {
            self.host.answered.ids().remove(&self.id);
        }
    }
}

/// Answer question `id` as the client at the other end of `link` asks. The first answer
/// counts, and one the session cannot take leaves the question as it was.
pub(super) async fn answer(
    host: Arc<Shared>,
    link: Arc<Link>,
    id: PermissionId,
    answer: PermissionAnswer,
) -> Result<()> {
    let mut claim = Claim::on(host, id)?;
    match answer {
        PermissionAnswer::Session(patterns) => {
            let patterns = checked(&claim, &patterns, false).await?;
            claim.give(PermissionAnswer::Session(patterns)).await
        }
        PermissionAnswer::Always(patterns) => {
            let patterns = checked(&claim, &patterns, true).await?;
            // In a task of its own: a client that leaves while its entries are written has
            // answered all the same, and nobody else can.
            tokio::spawn(always(claim, link, patterns))
                .await
                .map_err(|error| Error::Other(format!("the answer was cut short: {error}")))?
        }
        answer => claim.give(answer).await,
    }
}

/// `patterns` as they are remembered, if the owner could be offered them for the
/// question: one glob at most for each thing it asks about, and of its kind.
async fn checked(
    claim: &Claim,
    patterns: &[PermissionPattern],
    always: bool,
) -> Result<Vec<PermissionPattern>> {
    let id = &claim.id;
    let (items, unreadable) = question(&*claim.host.session, id).await?;
    let memorable = !unreadable && items.iter().all(|item| item.suggested.is_some());
    if !memorable || patterns.is_empty() {
        return Err(Error::Invalid(format!(
            "permission {id} can only be refused or allowed once"
        )));
    }
    if always && !items.iter().all(PermissionItem::can_be_always) {
        return Err(Error::Invalid(format!(
            "an allow entry would not settle permission {id}"
        )));
    }
    if patterns.len() > items.len() {
        return Err(Error::Invalid(format!(
            "there are more globs than permission {id} asks about"
        )));
    }
    patterns
        .iter()
        .map(|pattern| {
            let pattern = Allowed::read(pattern)?.pattern();
            items
                .iter()
                .any(|item| item.kind == pattern.kind && item.access == pattern.access)
                .then_some(pattern.clone())
                .ok_or_else(|| {
                    Error::Invalid(format!(
                        "permission {id} does not ask what the {} glob {} would allow",
                        pattern.kind.as_str(),
                        quoted(&pattern.pattern)
                    ))
                })
        })
        .collect()
}

/// What question `id` asks about, as every client was told it, and whether part of the
/// line could not be read.
async fn question(
    session: &dyn SessionHandle,
    id: &PermissionId,
) -> Result<(Vec<PermissionItem>, bool)> {
    let watched = session.watch(WatchFrom::Newest(1)).await?;
    watched
        .moment
        .waiting
        .into_iter()
        .find_map(|event| match event.payload {
            EventPayload::PermissionRequested {
                permission_id,
                items,
                unreadable,
                ..
            } if permission_id == *id => Some((items, unreadable.is_some())),
            _ => None,
        })
        .ok_or_else(|| Error::Invalid(format!("no permission {id} is pending")))
}

/// Write an `allow` entry for each of `patterns`, then answer. A write that fails still
/// lets the line run, and the answer holds for this session only.
async fn always(mut claim: Claim, link: Arc<Link>, patterns: Vec<PermissionPattern>) -> Result<()> {
    let mut added = 0;
    // A writer that panicked must not leave the question waiting.
    let written = AssertUnwindSafe(write(&claim.host, &patterns, &mut added))
        .catch_unwind()
        .await
        .unwrap_or_else(|panic| Err(Error::Other(panic_message(&*panic))));
    match written {
        Ok(()) => claim.give(PermissionAnswer::Always(patterns)).await,
        Err(error) => {
            let warning = unwritten(&link, &patterns, added, &error);
            claim.give(PermissionAnswer::Session(patterns)).await?;
            link.tell(&warning);
            Ok(())
        }
    }
}

/// Add each pattern to the user config, counting the ones that are there.
async fn write(host: &Shared, patterns: &[PermissionPattern], added: &mut usize) -> Result<()> {
    let config = host
        .frontend
        .config()
        .ok_or_else(|| Error::Invalid("this host cannot write the config".to_owned()))?;
    for pattern in patterns {
        let key = format!("permissions.commands.{}", quoted(&pattern.pattern));
        config
            .config_set_for_session(&host.session, &key, "allow")
            .await?;
        *added += 1;
    }
    Ok(())
}

/// `text` as the config file writes it: a JSON string, which is also how a key with a
/// space or a dot in it is spelled.
fn quoted(text: &str) -> String {
    serde_json::Value::String(text.to_owned()).to_string()
}

fn unwritten(
    link: &Link,
    patterns: &[PermissionPattern],
    added: usize,
    error: &Error,
) -> WarnParams {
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
    WarnParams::new(
        link.session(),
        format!(
            "{missing} could not be added to your config, so it is allowed only for this session: \
             {error}"
        ),
        hint,
    )
}
