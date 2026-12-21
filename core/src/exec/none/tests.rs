use servo_agent_sdk::HostPort;

use super::*;

#[test]
fn the_executor_says_it_confines_nothing() {
    let executor = LocalExecutor::new();
    assert_eq!(executor.id(), DEFAULT_SANDBOX_MODE);
    let info = executor.info();
    assert!(!info.sandboxed, "commands run with the user's own files");
    assert!(info.summary.contains("no sandbox"), "{info:?}");
}

#[test]
fn the_posture_reports_the_network_the_executor_actually_enforces() {
    let mut context =
        ExecutorContext::new(std::env::temp_dir(), None, None, None, std::env::temp_dir());
    let enforced = NetworkPolicy {
        mode: NetworkMode::Open,
        allow: Vec::new(),
        deny: Vec::new(),
    };
    for policy in [
        NetworkPolicy::default(),
        NetworkPolicy {
            mode: NetworkMode::Allowlist,
            allow: vec![HostPort::parse("api.example.com:443").expect("a valid allow rule")],
            deny: vec![HostPort::parse("blocked.example.com").expect("a valid deny rule")],
        },
    ] {
        context.policy = policy;
        let posture = LocalExecutor::with_context(context.clone()).posture();
        assert!(!posture.sandboxed);
        assert_eq!(
            posture.network, enforced,
            "the none executor enforces no configured network rules"
        );
    }
}
