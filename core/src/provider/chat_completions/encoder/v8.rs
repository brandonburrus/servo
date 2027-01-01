//! Frozen encoder version 8: version 7, plus the key that names the conversation a
//! prompt cache belongs to, for the providers that take one.

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{ModelRequest, Result, WireRequest};

pub(super) fn encode_body(
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<WireRequest> {
    super::v7::encode_body(model, &with_cache_key(extra_body, req), req)
}

/// `extra_body` with the key of the conversation, unless it has one of its own.
pub(super) fn with_cache_key(
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Map<String, Value> {
    let mut body = extra_body.clone();
    let Some(key) = &req.cache_key else {
        return body;
    };
    body.entry("prompt_cache_key")
        .or_insert_with(|| Value::String(key.clone()));
    // A `null` asks for none.
    if body.get("prompt_cache_key").is_some_and(Value::is_null) {
        body.remove("prompt_cache_key");
    }
    body
}
