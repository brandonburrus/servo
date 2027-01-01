//! Frozen encoder version 6: flattens a tool result's text parts into one string
//! and ignores its error flag, since Chat Completions has no field for either. Also refuses
//! a request for more than one choice.

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{ModelRequest, Result, WireRequest};

use super::base::{self, Rules};

const RULES: Rules = Rules {
    settings: true,
    one_choice: true,
    joins_tool_text: true,
    relayed: false,
};

pub(super) fn encode_body(
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<WireRequest> {
    base::encode_body(RULES, model, extra_body, req)
}
