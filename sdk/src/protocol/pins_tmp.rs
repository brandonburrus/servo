#[test]
fn pins() {
    assert_eq!(crate::GrantDecision::Deny.as_str(), "deny");
    assert_eq!(crate::GrantDecision::Once.as_str(), "once");
    assert_eq!(crate::GrantDecision::Session.as_str(), "session");
    assert_eq!(crate::GrantDecision::Project.as_str(), "project");
    assert_eq!(crate::CacheTtl::FiveMinutes.as_str(), "5m");
    assert_eq!(crate::CacheTtl::OneHour.as_str(), "1h");
    assert_eq!(crate::QuestionOutcome::Answered.as_str(), "answered");
    assert_eq!(crate::QuestionOutcome::Declined.as_str(), "declined");
    assert_eq!(crate::QuestionOutcome::Cancelled.as_str(), "cancelled");
    assert_eq!(crate::Withdrawal::Taken.as_str(), "taken");
    assert_eq!(crate::Withdrawal::Dropped.as_str(), "dropped");
    assert_eq!(crate::Withdrawal::Refused.as_str(), "refused");
    assert_eq!(crate::Withdrawal::Interrupted.as_str(), "interrupted");
    assert_eq!(crate::AgentState::Queued.as_str(), "queued");
    assert_eq!(crate::AgentState::Running.as_str(), "running");
    assert_eq!(crate::AgentState::Finished.as_str(), "finished");
    assert_eq!(crate::AgentState::Failed.as_str(), "failed");
    assert_eq!(crate::AgentState::Limited.as_str(), "limited");
    assert_eq!(crate::AgentState::Stopped.as_str(), "stopped");
    assert_eq!(crate::AgentState::Interrupted.as_str(), "interrupted");
    assert_eq!(crate::HookPoint::SessionStart.as_str(), "session_start");
    assert_eq!(crate::HookPoint::SessionEnd.as_str(), "session_end");
    assert_eq!(crate::HookPoint::TurnStart.as_str(), "turn_start");
    assert_eq!(crate::HookPoint::UserMessage.as_str(), "user_message");
    assert_eq!(crate::HookPoint::ModelRequest.as_str(), "model_request");
    assert_eq!(crate::HookPoint::ModelResponse.as_str(), "model_response");
    assert_eq!(crate::HookPoint::ToolBefore.as_str(), "tool_before");
    assert_eq!(crate::HookPoint::ToolAfter.as_str(), "tool_after");
    assert_eq!(crate::HookPoint::Headless.as_str(), "headless");
    assert_eq!(
        crate::HookPoint::InstructionsLoaded.as_str(),
        "instructions_loaded"
    );
    assert_eq!(crate::HookPoint::PreTurnEnd.as_str(), "pre_turn_end");
    assert_eq!(crate::HookPoint::TurnEnd.as_str(), "turn_end");
    assert_eq!(crate::HookPoint::Interrupt.as_str(), "interrupt");
    assert_eq!(crate::HookPoint::PreCompaction.as_str(), "pre_compaction");
    assert_eq!(crate::HookPoint::PostCompaction.as_str(), "post_compaction");
    assert_eq!(
        crate::HookPoint::PermissionRequest.as_str(),
        "permission_request"
    );
    assert_eq!(crate::HookPoint::WorktreeCreate.as_str(), "worktree_create");
    assert_eq!(crate::HookPoint::WorktreeRemove.as_str(), "worktree_remove");
    assert_eq!(
        crate::HookPoint::PreModelSwitch.as_str(),
        "pre_model_switch"
    );
    assert_eq!(
        crate::HookPoint::PostModelSwitch.as_str(),
        "post_model_switch"
    );
    assert_eq!(crate::HookPoint::McpElicitation.as_str(), "mcp_elicitation");
    assert_eq!(
        crate::HookPoint::McpElicitationResult.as_str(),
        "mcp_elicitation_result"
    );
    assert_eq!(crate::ContextOp::Drop.as_str(), "drop");
    assert_eq!(crate::ContextOp::Summarize.as_str(), "summarize");
    assert_eq!(crate::ContextOp::Pin.as_str(), "pin");
    assert_eq!(crate::ContextOp::Unpin.as_str(), "unpin");
    assert_eq!(crate::PermissionMode::All.as_str(), "all");
    assert_eq!(crate::PermissionMode::Auto.as_str(), "auto");
    assert_eq!(crate::PermissionMode::Manual.as_str(), "manual");
    assert_eq!(crate::PermissionVerdict::Allow.as_str(), "allow");
    assert_eq!(crate::PermissionVerdict::Ask.as_str(), "ask");
    assert_eq!(crate::PermissionVerdict::Deny.as_str(), "deny");
    assert_eq!(crate::PermissionKind::Command.as_str(), "command");
    assert_eq!(crate::PermissionKind::File.as_str(), "file");
    assert_eq!(crate::PermissionAccess::Read.as_str(), "read");
    assert_eq!(crate::PermissionAccess::Write.as_str(), "write");
    assert_eq!(crate::ReviewResult::Allow.as_str(), "allow");
    assert_eq!(crate::ReviewResult::Flag.as_str(), "flag");
    assert_eq!(crate::ReviewResult::Failed.as_str(), "failed");
    assert_eq!(crate::ReviewContext::Minimal.as_str(), "minimal");
    assert_eq!(crate::ReviewContext::Commands.as_str(), "commands");
    assert_eq!(crate::ReviewContext::Scripts.as_str(), "scripts");
    assert_eq!(crate::PermissionDecision::Deny.as_str(), "deny");
    assert_eq!(crate::PermissionDecision::Once.as_str(), "once");
    assert_eq!(crate::PermissionDecision::Session.as_str(), "session");
    assert_eq!(crate::PermissionDecision::Always.as_str(), "always");
    assert_eq!(crate::WorkflowState::Preparing.as_str(), "preparing");
    assert_eq!(crate::WorkflowState::Running.as_str(), "running");
    assert_eq!(crate::WorkflowState::Blocked.as_str(), "blocked");
    assert_eq!(crate::WorkflowState::Interrupted.as_str(), "interrupted");
    assert_eq!(crate::WorkflowState::Limited.as_str(), "limited");
    assert_eq!(crate::WorkflowState::Finished.as_str(), "finished");
    assert_eq!(crate::WorkflowState::Failed.as_str(), "failed");
    assert_eq!(crate::WorkflowState::Stopped.as_str(), "stopped");
    assert_eq!(crate::AgentProgram::ClaudeCode.as_str(), "claude-code");
    assert_eq!(crate::AgentProgram::Codex.as_str(), "codex");
    assert_eq!(crate::ModelRole::Default.as_str(), "default");
    assert_eq!(crate::ModelRole::Summarizer.as_str(), "summarizer");
    assert_eq!(crate::ApprovalDecision::AllowOnce.as_str(), "allow_once");
    assert_eq!(
        crate::ApprovalDecision::AllowUnsandboxed.as_str(),
        "allow_unsandboxed"
    );
    assert_eq!(crate::ApprovalDecision::Deny.as_str(), "deny");
    assert_eq!(crate::ApprovalBy::User.as_str(), "user");
    assert_eq!(crate::ApprovalBy::Policy.as_str(), "policy");
    assert_eq!(crate::ApprovalBy::Hook.as_str(), "hook");
    assert_eq!(crate::ApprovalPolicy::Never.as_str(), "never");
    assert_eq!(crate::ApprovalPolicy::Always.as_str(), "always");
    assert_eq!(crate::ErrorCode::Connect.as_str(), "connect");
    assert_eq!(crate::ErrorCode::Timeout.as_str(), "timeout");
    assert_eq!(crate::ErrorCode::ProviderStatus.as_str(), "provider_status");
    assert_eq!(
        crate::ErrorCode::ProviderRefused.as_str(),
        "provider_refused"
    );
    assert_eq!(crate::ErrorCode::Stream.as_str(), "stream");
    assert_eq!(crate::ErrorCode::Decode.as_str(), "decode");
    assert_eq!(crate::ErrorCode::Process.as_str(), "process");
    assert_eq!(crate::ErrorCode::Invalid.as_str(), "invalid");
    assert_eq!(crate::ErrorCode::Reentrant.as_str(), "reentrant");
    assert_eq!(crate::ErrorCode::Locked.as_str(), "locked");
    assert_eq!(crate::ErrorCode::Secret.as_str(), "secret");
    assert_eq!(crate::ErrorCode::Plugin.as_str(), "plugin");
    assert_eq!(crate::ErrorCode::NotOpen.as_str(), "not_open");
    assert_eq!(crate::ErrorCode::TooMany.as_str(), "too_many");
    assert_eq!(crate::ErrorCode::NotFound.as_str(), "not_found");
    assert_eq!(crate::ErrorCode::Exists.as_str(), "exists");
    assert_eq!(crate::ErrorCode::Denied.as_str(), "denied");
    assert_eq!(crate::ErrorCode::Changed.as_str(), "changed");
    assert_eq!(crate::ErrorCode::Untrusted.as_str(), "untrusted");
    assert_eq!(crate::ErrorCode::Busy.as_str(), "busy");
    assert_eq!(crate::ErrorCode::NotAvailable.as_str(), "not_available");
    assert_eq!(crate::ErrorCode::Other.as_str(), "other");
}
