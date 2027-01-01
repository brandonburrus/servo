//! Frozen encoder version 2: version 1, with a tool's parameters and a call's arguments in the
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
    write(body, stream, req)
}

pub(super) fn write(body: Value, stream: bool, req: &ModelRequest) -> Result<WireRequest> {
    wire(body, stream, req, &PLACES)
}

fn schemas(body: &mut Value) -> Vec<&mut Value> {
    each(body, "tools")
        .filter_map(|tool| tool.get_mut("input_schema"))
        .collect()
}

fn arguments(body: &mut Value) -> Vec<&mut Value> {
    each(body, "messages")
        .filter_map(|message| message.get_mut("content")?.as_array_mut())
        .flatten()
        .filter(|block| block["type"] == "tool_use")
        .filter_map(|block| block.get_mut("input"))
        .collect()
}
