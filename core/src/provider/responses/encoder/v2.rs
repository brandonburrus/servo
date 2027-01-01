//! Frozen encoder version 2: version 1, with a tool's parameters in the
//! order they were written in.

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{ModelRequest, Result, WireRequest};

use crate::provider::order::{Places, each, wire};

const PLACES: Places = Places { schemas, arguments };

pub(super) fn encode_body(
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<WireRequest> {
    let (body, stream) = super::v1::body(model, extra_body, req)?;
    wire(body, stream, req, &PLACES)
}

fn schemas(body: &mut Value) -> Vec<&mut Value> {
    each(body, "tools")
        .filter_map(|tool| tool.get_mut("parameters"))
        .collect()
}

/// None: this API takes them as the text the model wrote.
fn arguments(_: &mut Value) -> Vec<&mut Value> {
    Vec::new()
}
