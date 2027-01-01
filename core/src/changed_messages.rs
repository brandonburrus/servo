//! What a request sent, told as what differs from the log.
//!
//! A hook, a secret learned late, or a context policy of a plugin can make a request
//! differ from the conversation that the log gives back. The log then cites a blob with
//! only the messages that differ and their places, because the conversation goes out again
//! with every request.

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::{ContextPolicy, Message, SessionSnapshot};

/// How far apart the two lists may be before what is left of them is taken as changed. It
/// bounds the time that two long lists with nothing in common take.
const REACH: usize = 128;

/// What a stored blob holds: an object, where an older one is the JSON array of every
/// message sent.
///
/// It leaves out how many messages there are, so that the same change in a later, longer
/// request has the same address and is stored once.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Changed<M> {
    changes: Vec<Change<M>>,
}

/// `messages` stand where the log's view has `removed` messages from `at` on.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change<M> {
    at: usize,
    removed: usize,
    messages: M,
}

/// The messages that the log alone gives for a request, which a change is told against.
///
/// Recording and replaying a request both use this, so a stored change is put back into
/// the list it was taken from. A policy that is not built in is read as the edit policy.
pub(crate) fn logged_view(snapshot: SessionSnapshot, policy: Option<&str>) -> Vec<Message> {
    match policy {
        None | Some(servo_agent_plugin_sdk::IDENTITY_CONTEXT_POLICY_ID) => snapshot.messages,
        Some(_) => servo_agent_plugin_sdk::EditContextPolicy.view(&snapshot),
    }
}

/// The blob for a request that sent `sent` where the log gives `logged`.
pub(crate) fn to_bytes(logged: &[Message], sent: &[Message]) -> serde_json::Result<Vec<u8>> {
    serde_json::to_vec(&Changed {
        changes: changes(logged, sent),
    })
}

/// The messages sent, from the blob that a request cites. `logged` is asked for only
/// when the blob is not the whole list.
pub(crate) fn from_bytes<E>(
    bytes: &[u8],
    logged: impl FnOnce() -> Result<Vec<Message>, E>,
    unreadable: impl Fn(String) -> E,
) -> Result<Vec<Message>, E> {
    let not_read = |error: serde_json::Error| unreadable(format!("not the recorded list: {error}"));
    if bytes.trim_ascii_start().starts_with(b"[") {
        return serde_json::from_slice(bytes).map_err(not_read);
    }
    let changed: Changed<Vec<Message>> = serde_json::from_slice(bytes).map_err(not_read)?;
    applied(logged()?, changed.changes)
        .ok_or_else(|| unreadable("its changes do not fit the messages in the log".to_owned()))
}

/// `logged` with `changes` made, or `None` when they are out of order or past its end.
fn applied(logged: Vec<Message>, changes: Vec<Change<Vec<Message>>>) -> Option<Vec<Message>> {
    let mut left = logged.into_iter();
    let mut sent = Vec::with_capacity(left.len());
    let mut at = 0;
    for change in changes {
        let kept = change.at.checked_sub(at)?;
        if kept.checked_add(change.removed)? > left.len() {
            return None;
        }
        sent.extend(left.by_ref().take(kept));
        left.by_ref().take(change.removed).for_each(drop);
        sent.extend(change.messages);
        at = change.at + change.removed;
    }
    sent.extend(left);
    Some(sent)
}

/// What to change in `logged` to get `sent`. Correct for any two lists, and short for two
/// that differ in a few places.
fn changes<'a>(logged: &[Message], sent: &'a [Message]) -> Vec<Change<&'a [Message]>> {
    let same_end = |logged: &[Message], sent: &[Message]| {
        let pairs = logged.iter().rev().zip(sent.iter().rev());
        pairs.take_while(|(logged, sent)| logged == sent).count()
    };
    let end = same_end(logged, sent);
    let logged = &logged[..logged.len() - end];
    let sent = &sent[..sent.len() - end];

    let mut changes = Vec::new();
    let (mut at, mut next) = (0, 0);
    while at < logged.len() || next < sent.len() {
        if at < logged.len() && logged.get(at) == sent.get(next) {
            at += 1;
            next += 1;
            continue;
        }
        let (removed, added) = until_equal(&logged[at..], &sent[next..]);
        changes.push(Change {
            at,
            removed,
            messages: &sent[next..next + added],
        });
        at += removed;
        next += added;
    }
    changes
}

/// How many messages to pass over in each list to reach the nearest one they share.
fn until_equal(logged: &[Message], sent: &[Message]) -> (usize, usize) {
    for apart in 1..=REACH {
        for removed in 0..=apart {
            let added = apart - removed;
            if let (Some(logged), Some(sent)) = (logged.get(removed), sent.get(added))
                && logged == sent
            {
                return (removed, added);
            }
        }
    }
    (logged.len(), sent.len())
}

#[cfg(test)]
mod tests;
