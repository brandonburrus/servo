//! What the `tool_before` hooks and handlers make of a command, whoever wants to run it.

use super::*;

/// Who refused a command and why, scrubbed.
pub(super) struct RefusedByHook {
    pub(super) plugin: String,
    pub(super) reason: String,
}

/// Show `call` to the hooks and then to the configured handlers. Answers the call as the
/// hooks left it, and who refused it when one did. `payload` says whose the call is, and
/// the rest is filled in here.
///
/// None of them can stop the turn at this point, so a refusal is all there is.
pub(super) async fn show_to_hooks(
    hooks: &HookChain,
    redaction: &RedactionBoundary,
    mut payload: HookPayload,
    call: BashCall,
    cancel: &CancellationToken,
) -> (BashCall, Option<RefusedByHook>) {
    if !hooks.has(HookPoint::ToolBefore) {
        return (call, None);
    }
    let input = ToolBeforeInput::new(call);
    let (ToolBeforeInput { call, .. }, mut verdict) =
        hooks.run_tool_before(input, Some(cancel)).await;
    if matches!(verdict, Verdict::Continue) {
        payload.call_id = Some(call.call_id.to_string());
        payload.tool_name = Some("bash".to_owned());
        payload.tool_input = serde_json::to_value(&call.args).ok();
        verdict = hooks.observe(payload, Some(cancel)).await;
    }
    let (Verdict::Deny { plugin, reason } | Verdict::Block { plugin, reason }) = verdict else {
        return (call, None);
    };
    let refused = RefusedByHook {
        plugin: redaction.redact_text(&plugin),
        reason: redaction.redact_text(&reason),
    };
    (call, Some(refused))
}
