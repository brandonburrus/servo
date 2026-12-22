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

#[tokio::test]
async fn the_built_in_executor_factory_is_always_available_and_runs_commands() {
    let factory = LocalExecutorFactory;
    assert_eq!(factory.id(), crate::config::DEFAULT_SANDBOX_MODE);
    factory.availability().expect("nothing to install");

    let executor = factory
        .create(&ExecutorContext::new(
            std::env::temp_dir(),
            None,
            None,
            None,
            std::env::temp_dir(),
        ))
        .expect("an executor");
    let mut child = executor
        .spawn(SpawnSpec {
            program: "/bin/sh".to_owned(),
            args: vec!["-c".to_owned(), "exit 3".to_owned()],
            cwd: std::env::temp_dir(),
            env: Vec::new(),
            stdin: servo_agent_sdk::Stdin::Null,
            command_id: None,
            grant: None,
        })
        .expect("spawns");

    assert_eq!(child.wait().await.expect("waits").code, Some(3));
    assert_eq!(
        LocalExecutor::default().id(),
        executor.id(),
        "one executor behind both"
    );
}
