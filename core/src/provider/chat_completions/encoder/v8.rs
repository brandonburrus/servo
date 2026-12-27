//! Frozen encoder version 8: version 7, plus the key that names the conversation a
//! prompt cache belongs to, for the providers that take one.

use serde_json::{Map, Value};
use servo_agent_sdk::{ModelRequest, Result, WireRequest};

pub(super) fn encode_body(
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<WireRequest> {
    let Some(key) = &req.cache_key else {
        return super::v7::encode_body(model, extra_body, req);
    };
    let mut body = extra_body.clone();
    body.entry("prompt_cache_key")
        .or_insert_with(|| Value::String(key.clone()));
    // A `null` asks for none.
    if body.get("prompt_cache_key").is_some_and(Value::is_null) {
        body.remove("prompt_cache_key");
    }
    super::v7::encode_body(model, &body, req)
}
