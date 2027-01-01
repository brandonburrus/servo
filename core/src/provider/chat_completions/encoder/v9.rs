//! Frozen encoder version 9: version 8, with a tool's parameters in the
//! order they were written in. A picture in a tool's result follows the results in a user
//! message, since this API takes only text there. No version wrote such a request before.

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{ModelRequest, Result, WireRequest};

use crate::provider::mark_shared_prompt;
use crate::provider::order::{Places, each, wire};

const PLACES: Places = Places { schemas, arguments };

pub(super) fn encode_body(
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<WireRequest> {
    let req = &req.with_pictures_after_results();
    let extra_body = super::v8::with_cache_key(extra_body, req);
    let (mut body, stream) = super::v7::body(model, &extra_body, req)?;
    mark_shared_prompt(body.pointer_mut("/messages/0/content"), req);
    wire(body, stream, req, &PLACES)
}

fn schemas(body: &mut Value) -> Vec<&mut Value> {
    each(body, "tools")
        .filter_map(|tool| tool.get_mut("function")?.get_mut("parameters"))
        .collect()
}

/// None: this API takes them as the text the model wrote.
fn arguments(_: &mut Value) -> Vec<&mut Value> {
    Vec::new()
}
