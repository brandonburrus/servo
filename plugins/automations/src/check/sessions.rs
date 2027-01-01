//! Sessions of the owner's that ended.

use std::time::SystemTime;

use serde_json::Value;
use servo_agent_plugin_sdk::{RunItem, SessionId};

use super::{Found, Known, Place, Source, TAKEN, only};

const EXAMPLE: &str = "`session: { ends: true }`";

pub(super) fn read(value: &Value) -> Result<Source, String> {
    match only(value.clone(), "ends", EXAMPLE) {
        Ok(Value::Bool(true)) => Ok(Source::Session),
        Ok(other) => Err(format!("on: session: ends is {other}, and must be true")),
        Err(why) => Err(format!("on: session: {why}")),
    }
}

pub(super) async fn ask(place: &Place<'_>, before: Option<&Known>) -> Result<Found, String> {
    let since = SystemTime::try_from(place.before.unwrap_or(place.now));
    let since = since.unwrap_or(SystemTime::UNIX_EPOCH);
    let was: &[SessionId] = match before {
        Some(Known::Sessions(open)) => open,
        _ => &[],
    };
    let sessions = place.host.sessions(place.cwd, since, was).await;
    let sessions = sessions.map_err(|error| format!("the sessions cannot be read: {error}"))?;
    let theirs = sessions.iter().filter(|session| !session.automation);
    let (open, over): (Vec<_>, Vec<_>) = theirs.partition(|session| session.open);
    let mut open: Vec<_> = open.iter().map(|session| session.id.clone()).collect();
    if before.is_none() {
        return Ok(Found::nothing(Known::Sessions(open)));
    }
    // One that began and ended since the last look was never seen open.
    let ended = over
        .into_iter()
        .filter(|session| session.changed > since || was.contains(&session.id));
    let mut items = Vec::new();
    for session in ended {
        if items.len() == TAKEN {
            open.push(session.id.clone());
            continue;
        }
        let title = match &session.title {
            Some(title) => format!("A session ended: {title}"),
            None => "A session ended".to_owned(),
        };
        let text = format!("Session ID: {}", session.id);
        items.push(RunItem::new(session.id.to_string(), title).with_text(text));
    }
    Ok(Found {
        items,
        ..Found::nothing(Known::Sessions(open))
    })
}
