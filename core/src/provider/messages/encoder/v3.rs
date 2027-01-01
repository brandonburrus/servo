//! Frozen encoder version 3: version 2, with Servo's own messages between `<harness>` tags.

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{ModelRequest, Result, WireRequest};

use crate::provider::mark_shared_prompt;

pub(super) fn encode_body(
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<WireRequest> {
    let req = &req.with_harness_tags();
    let (mut body, stream) = super::v1::body(model, extra_body, req)?;
    mark_shared_prompt(body.get_mut("system"), req);
    super::v2::write(body, stream, req)
}
