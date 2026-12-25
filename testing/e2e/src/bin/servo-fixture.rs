//! The test binary: the published CLI with the test-only fixture plugin linked.

use std::path::PathBuf;
use std::sync::Arc;

use servo_agent_core::connection::Server;
use servo_agent_core::{ChatCompletionsFactory, LocalExecutor};
use servo_agent_sdk::{
    ContentPart, ContextPolicy, CreateOpts, Executor, ExecutorContext, ExecutorFactory, Frontend,
    FrontendHost, FrontendStart, Manifest, Message, Plugin, PluginConfig, Registry, Result,
    ResumeOpts, SessionSnapshot,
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
    if let Some(socket) = std::env::var_os("FIXTURE_CONNECTION") {
        plugins.push(Arc::new(Served(socket.into())));
    }
    if std::env::var_os("FIXTURE_HOLDING").is_some() {
        plugins.push(Arc::new(Holding));
    }
    servo_agent::run("servo-fixture", plugins)
}

/// A `tui` replacement that draws nothing: it opens the session bare `servo` would and
/// serves it over the session connection until a client stops it, so a test can be a
/// surface in another process. The test names the socket, and is told with a line on
/// stdout once it is there.
#[derive(Clone)]
struct Served(PathBuf);

#[async_trait::async_trait]
impl Plugin for Served {
    fn manifest(&self) -> Manifest {
        Manifest::new("tui", "0.0.0", "a surface that is somewhere else")
    }

    async fn register(&self, registry: &mut Registry, _: &PluginConfig) -> Result<()> {
        registry.frontend(Arc::new(self.clone()));
        Ok(())
    }
}

#[async_trait::async_trait]
impl Frontend for Served {
    fn id(&self) -> &str {
        "tui"
    }

    async fn run(&self, host: FrontendHost, start: FrontendStart) -> Result<u8> {
        let opened = match start.resume {
            Some(target) => {
                let cwd = std::env::current_dir().expect("a working directory");
                host.sessions().resume(ResumeOpts::new(target, cwd)).await?
            }
            None => host.sessions().create(CreateOpts::none()).await?,
        };
        let server = Server::new(opened.session, host, env!("CARGO_PKG_VERSION"));
        let listener = server.listen(&self.0)?;
        println!("listening");
        listener.serve().await;
        Ok(0)
    }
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

/// An executor called `holding` that answers for a read-only session as the macOS one
/// does, so what Servo does with that answer can be tested on every system. It runs
/// commands unconfined: what the sandbox refuses is tested where there is one.
struct Holding;

#[async_trait::async_trait]
impl Plugin for Holding {
    fn manifest(&self) -> Manifest {
        Manifest::new("holding", "0.0.0", "an executor for read-only sessions")
    }

    async fn register(&self, registry: &mut Registry, _: &PluginConfig) -> Result<()> {
        registry.executor(Arc::new(Self));
        Ok(())
    }
}

impl ExecutorFactory for Holding {
    fn id(&self) -> &str {
        "holding"
    }

    fn availability(&self) -> Result<()> {
        Ok(())
    }

    fn create(&self, _: &ExecutorContext) -> Result<Arc<dyn Executor>> {
        Ok(Arc::new(LocalExecutor::new()))
    }

    fn enforces_read_only(&self) -> bool {
        true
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
