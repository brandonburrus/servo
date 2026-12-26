//! What a person can do about a failure the surface is showing.
//!
//! A `Hint:` row is required on every warning and error in the transcript, so
//! the error carries the cause where it knows one. Generic failures cannot name
//! a remedy on their own: the callsite that knows the operation supplies one.

use servo_agent_sdk::{Error, ErrorKind};

/// The specific next step for `error`, or `fallback` when the error is too
/// generic to name one.
pub(crate) fn hint(error: &Error, fallback: &str) -> String {
    match error {
        Error::Connect(_) => {
            "check the provider's base URL, network connection, and proxy settings, then retry"
                .to_owned()
        }
        Error::Timeout(_) => {
            "retry when the endpoint is responsive, or raise the provider's timeout setting"
                .to_owned()
        }
        Error::Status { .. } => status_hint(error, fallback),
        Error::Stream(_) => {
            "retry the request; if the stream keeps breaking, check the provider's streaming support and network connection"
                .to_owned()
        }
        Error::Decode(_) => {
            "check the provider's response format and the command's arguments, then retry"
                .to_owned()
        }
        Error::Process(_) => {
            "check that the program exists and can run in this workspace, then retry".to_owned()
        }
        Error::Invalid(_) => fallback.to_owned(),
        Error::Reentrant(_) => {
            "start a child session to ask for another turn; a command cannot start one from inside the running session"
                .to_owned()
        }
        Error::Locked(_) => {
            "close the other Servo process using this session, then retry".to_owned()
        }
        Error::Secret { hint, .. } => hint.clone(),
        Error::Plugin { plugin, .. } => format!(
            "check the {plugin} plugin's configuration, or update or disable it, then retry"
        ),
        _ => fallback.to_owned(),
    }
}

fn status_hint(error: &Error, fallback: &str) -> String {
    if error.is_quota() {
        return "add API credit or raise the provider's quota, then retry".to_owned();
    }
    if error.is_context_length() {
        return "run /compact or start a fresh session with less context, then retry".to_owned();
    }
    match error.status() {
        Some(401 | 403) => "check the provider's API key and permissions, then retry".to_owned(),
        Some(404) => {
            "check the provider's base URL and model name in the configuration, then retry"
                .to_owned()
        }
        Some(408) => {
            "retry the request; if it keeps timing out, raise the provider's timeout setting"
                .to_owned()
        }
        Some(409) => {
            "retry; if the conflict keeps happening, check the provider's concurrent request limits"
                .to_owned()
        }
        Some(429) => match error.retry_after() {
            Some(wait) => format!(
                "wait {}s for the rate limit to reset, then retry",
                wait.as_secs().max(1)
            ),
            None => "wait for the provider's rate limit to reset, then retry".to_owned(),
        },
        Some(status) if (400..500).contains(&status) => match error.param() {
            Some(param) => {
                format!("fix the {param} setting the provider rejected, then retry")
            }
            None => "check the request settings and provider configuration, then retry".to_owned(),
        },
        Some(status) if (500..600).contains(&status) => {
            "wait a moment and retry; if it persists, switch providers with /model".to_owned()
        }
        _ => fallback.to_owned(),
    }
}

/// The next step for a request the model's endpoint failed, from what the log
/// says of it: the error itself does not cross the event.
pub(crate) fn model_error(kind: &ErrorKind, status: Option<u16>) -> &'static str {
    match (kind.as_str(), status) {
        (ErrorKind::QUOTA, _) => {
            "add API credit or raise the provider's quota, then retry the turn; /model switches providers"
        }
        (ErrorKind::RATE_LIMIT, _) | (_, Some(429)) => {
            "wait for the provider's limit to reset, or raise it, then retry the turn; /model switches providers"
        }
        (ErrorKind::OVERLOADED | ErrorKind::SERVER, _) => {
            "the provider is having trouble: wait a moment, then retry the turn; /model switches providers"
        }
        (ErrorKind::INVALID_KEY, _) => {
            "check the provider's API key, then retry the turn; /model switches providers"
        }
        _ => {
            "check the provider's credentials, model name, and connection, then retry the turn; /model switches providers"
        }
    }
}

/// The part of a failure's `message` that says why, for a row with no room for
/// the rest.
///
/// A status failure is `HTTP 429: <url>: <what the endpoint said>`, and the person
/// knows which endpoint they chose. One that said nothing is only its status.
pub(crate) fn reason(message: &str) -> String {
    let message = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let Some((status, rest)) = message
        .split_once(": ")
        .filter(|(status, _)| status.starts_with("HTTP "))
    else {
        return message;
    };
    if !rest.starts_with("http://") && !rest.starts_with("https://") {
        return rest.to_owned();
    }
    rest.split_once(": ")
        .map_or(status, |(_, said)| said)
        .to_owned()
}

/// The hint for a plugin command that panicked.
pub(crate) fn panic_hint(name: &str) -> String {
    format!(
        "disable or update the {name} plugin, then retry; report the panic with the message above"
    )
}

#[cfg(test)]
mod tests;
