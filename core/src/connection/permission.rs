//! A permission question answered by a client, and the config entry behind "always".

use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use futures::FutureExt as _;
use servo_agent_plugin_sdk::{
    Error, GlobCheck, PermissionAnswer, PermissionId, PermissionPattern, Result, SessionDriver,
    WarnParams, is_hidden,
};

use servo_agent_plugin_sdk::connection::CheckGlob;

use super::link::Link;
use super::server::Shared;
use crate::hooks::panic_message;
use crate::permissions::Allowed;

/// The longest glob a client can give, in bytes. Every later line is held against it.
const GLOB_MOST: usize = 4 * 1024;

/// The longest reason to refuse, in bytes. The model reads it and the log keeps it.
const REASON_MOST: usize = 4 * 1024;

/// Answer question `id` as the client at the other end of `link` asks. The session says
/// whether it still can be, and whether the answer fits it: a hook, an interrupt, and the
/// other clients settle questions too.
pub(super) async fn answer(
    host: Arc<Shared>,
    link: Arc<Link>,
    id: PermissionId,
    answer: PermissionAnswer,
) -> Result<()> {
    let session = Arc::clone(&host.session);
    match answer {
        PermissionAnswer::Session(patterns) => {
            let patterns = read(&patterns)?;
            session
                .resolve_permission(&id, PermissionAnswer::Session(patterns))
                .await
        }
        PermissionAnswer::Always(patterns) => {
            let patterns = read(&patterns)?;
            let entries = write(host, link, patterns.clone());
            session
                .resolve_permission_always(&id, patterns, entries.boxed())
                .await
        }
        PermissionAnswer::Deny {
            reason: Some(reason),
            ..
        } if reason.len() > REASON_MOST => Err(Error::Invalid(format!(
            "a reason cannot be longer than {REASON_MOST} bytes"
        ))),
        answer => session.resolve_permission(&id, answer).await,
    }
}

/// Whether the glob covers what the question asks about, or why no answer takes it.
pub(super) async fn check_glob(session: &dyn SessionDriver, asked: CheckGlob) -> Result<GlobCheck> {
    if let Err(error) = short(&asked.glob).and_then(|()| visible(&asked.glob)) {
        return Ok(GlobCheck::invalid(error.to_string()));
    }
    let item = usize::try_from(asked.item).unwrap_or(usize::MAX);
    session
        .check_glob(&asked.permission_id, item, &asked.glob)
        .await
}

fn short(glob: &str) -> Result<()> {
    if glob.len() > GLOB_MOST {
        return Err(Error::Invalid(format!(
            "a glob cannot be longer than {GLOB_MOST} bytes"
        )));
    }
    Ok(())
}

/// The terminal takes no other either: whoever reads the entry later would read another one.
fn visible(glob: &str) -> Result<()> {
    if glob.contains(is_hidden) {
        return Err(Error::Invalid(format!(
            "the glob {glob:?} has a character in it that cannot be seen"
        )));
    }
    Ok(())
}

/// `patterns` as they are remembered and written, with one space between two words.
fn read(patterns: &[PermissionPattern]) -> Result<Vec<PermissionPattern>> {
    let read = |pattern: &PermissionPattern| {
        short(&pattern.pattern)?;
        // Its own problem comes first: it says more of a line break than that it is hidden.
        let allowed = Allowed::read(pattern)?;
        visible(&pattern.pattern)?;
        Ok(allowed.pattern())
    };
    patterns.iter().map(read).collect()
}

/// Write an `allow` entry for each of `patterns`, and tell the client that answered when
/// that did not work.
async fn write(host: Arc<Shared>, link: Arc<Link>, patterns: Vec<PermissionPattern>) -> Result<()> {
    let mut added = 0;
    let written = AssertUnwindSafe(add(&host, &patterns, &mut added))
        .catch_unwind()
        .await
        .unwrap_or_else(|panic| Err(Error::Other(panic_message(&*panic))));
    written.inspect_err(|error| link.tell(&unwritten(&link, &patterns, added, error)))
}

/// Add each pattern to the user config, counting the ones that are there.
async fn add(host: &Shared, patterns: &[PermissionPattern], added: &mut usize) -> Result<()> {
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
