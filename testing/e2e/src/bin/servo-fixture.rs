//! The test binary: the published CLI with the test-only fixture plugin linked.

use std::sync::Arc;

use servo_agent_core::{ChatCompletionsFactory, LocalExecutor};
use servo_agent_sdk::{
    ContentPart, ContextPolicy, Executor, ExecutorContext, ExecutorFactory, Manifest, Message,
    Plugin, PluginConfig, Registry, Result, SessionSnapshot,
};

fn main() -> std::process::ExitCode {
    let backend = std::env::var_os("SERVO_SECRETS_TEST_BACKEND")
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| "secrets-backend.json".into());
    let mut plugins = vec![
        servo_agent_fixture_plugin::fixture_plugin(),
        servo_agent_plugin_secrets::fixture_plugin(backend),
    ];
    if std::env::var_os("FIXTURE_CUSTOM_CORE").is_some() {
        plugins.push(Arc::new(CustomCore));
    }
    servo_agent::run("servo-fixture", plugins)
}

/// A `core` replacement whose only context policy marks every request, which is
/// how a scenario sees which sessions had the policy installed.
struct CustomCore;

#[async_trait::async_trait]
impl Plugin for CustomCore {
    fn manifest(&self) -> Manifest {
        Manifest::new("core", "0.0.0", "a core with its own context policy")
    }

    async fn register(&self, registry: &mut Registry, _: &PluginConfig) -> Result<()> {
        registry.executor(Arc::new(Local));
        registry.provider(Arc::new(ChatCompletionsFactory));
        registry.context_policy(Arc::new(Marking));
        Ok(())
    }
}

struct Local;

impl ExecutorFactory for Local {
    fn id(&self) -> &str {
        "none"
    }

    fn availability(&self) -> servo_agent_sdk::Result<()> {
        Ok(())
    }

    fn create(&self, _: &ExecutorContext) -> Result<Arc<dyn Executor>> {
        Ok(Arc::new(LocalExecutor::new()))
    }
}

struct Marking;

impl ContextPolicy for Marking {
    fn id(&self) -> &str {
        "marking"
    }

    fn wraps(&self) -> Option<&str> {
        Some(servo_agent_fixture_plugin::POLICY_ID)
    }

    fn view(&self, snapshot: &SessionSnapshot) -> Vec<Message> {
        let mut messages = snapshot.messages.clone();
        messages.push(Message::User {
            content: vec![ContentPart::Text {
                text: "context-policy-marker".to_owned(),
            }],
            name: None,
        });
        messages
    }
}
