//! Frozen encoder version 2: version 1, with a tool's parameters and a call's arguments in the
//! order they were written in.

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{ModelRequest, Result, WireRequest};

use crate::provider::order::{Places, each, wire};

const PLACES: Places = Places { schemas, arguments };

pub(super) fn encode_body(
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<WireRequest> {
    let (body, stream) = super::v1::body(extra_body, req)?;
    wire(body, stream, req, &PLACES)
}

fn schemas(body: &mut Value) -> Vec<&mut Value> {
    each(body, "tools")
        .filter_map(|tools| tools.get_mut("functionDeclarations")?.as_array_mut())
        .flatten()
        .filter_map(|tool| tool.get_mut("parametersJsonSchema"))
        .collect()
}

fn arguments(body: &mut Value) -> Vec<&mut Value> {
    each(body, "contents")
        .filter_map(|content| content.get_mut("parts")?.as_array_mut())
        .flatten()
        .filter_map(|part| part.get_mut("functionCall")?.get_mut("args"))
        .collect()
}
