//! Frozen encoder version 7: sends what agents answered in the `user` role, since an
//! answer must not carry the authority of the harness or of the system prompt.

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{ModelRequest, Result, WireRequest};

use super::base::{self, Rules};

const RULES: Rules = Rules {
    settings: true,
    one_choice: true,
    joins_tool_text: true,
    relayed: true,
};

pub(super) fn encode_body(
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<WireRequest> {
    base::encode_body(RULES, model, extra_body, req)
}

/// The body before its keys are put in order, and whether it asks for a stream.
pub(super) fn body(
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<(Value, bool)> {
    base::body(RULES, model, extra_body, req)
}
