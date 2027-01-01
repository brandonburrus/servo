//! The test binary: the published CLI with the test-only fixture plugin linked.

use std::path::PathBuf;
use std::sync::Arc;

use servo_agent_core::connection::Server;
use servo_agent_core::{ChatCompletionsFactory, LocalExecutor};
use servo_agent_plugin_sdk::palette::Role;
use servo_agent_plugin_sdk::{
    ContentPart, ContextPolicy, CreateOpts, Executor, ExecutorContext, ExecutorFactory, Frontend,
    FrontendHost, FrontendStart, Manifest, Message, Plugin, PluginConfig, PromptAdornment,
    PromptAdornmentEnv, PromptAdornmentSlot, PromptAdornmentSpan, Registry, Result, ResumeOpts,
    SessionSnapshot, StatusContribution,
};

fn main() -> std::process::ExitCode {
    let backend = std::env::var_os("SERVO_SECRETS_TEST_BACKEND")
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| "secrets-backend.json".into());
    let mut plugins = vec![servo_agent_plugin_secrets::fixture_plugin(backend)];
    // Some flows need the shipped plugins and no other, in a build that needs no copy.
    if std::env::var_os("FIXTURE_PLAIN").is_none_or(|plain| plain.is_empty()) {
        plugins.push(servo_agent_fixture_plugin::fixture_plugin());
    }
    if std::env::var_os("FIXTURE_CUSTOM_CORE").is_some() {
        plugins.push(Arc::new(CustomCore));
    }
    if std::env::var_os("FIXTURE_DRAWS").is_some() {
        plugins.push(Arc::new(Draws));
    }
    if let Some(socket) = std::env::var_os("FIXTURE_CONNECTION") {
        plugins.push(Arc::new(Served(socket.into())));
    }
    if std::env::var_os("FIXTURE_HOLDING").is_some() {
        plugins.push(Arc::new(Holding));
    }
    if let Ok(millis) = std::env::var("FIXTURE_EMPTY_STAYS_MS") {
        let millis = millis.parse().expect("a number of milliseconds");
        servo_agent::end_empty_after(std::time::Duration::from_millis(millis));
    }
    if std::env::var_os("FIXTURE_COPIES").is_none() {
        servo_agent::host_from_itself();
    }
    if let Ok(releases) = std::env::var("FIXTURE_RELEASES") {
        let release = std::env::var_os("FIXTURE_FROM_SOURCE").is_none();
        servo_agent::releases_from(releases, release);
    }
    servo_agent::notify_by_name();
    // The surface over a connection serves its session itself.
    let served = std::env::var_os("FIXTURE_CONNECTION").is_some();
    if served || std::env::var_os("FIXTURE_IN_PROCESS").is_some() {
        return servo_agent::run_in_process("servo-fixture", plugins);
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

/// Says which process it is in, as a status and beside the prompt.
struct Draws;

#[async_trait::async_trait]
impl Plugin for Draws {
    fn manifest(&self) -> Manifest {
        Manifest::new("draws", "0.0.0", "a plugin with something to draw")
    }

    async fn register(&self, registry: &mut Registry, _: &PluginConfig) -> Result<()> {
        registry.status(Arc::new(Self));
        registry.prompt_adornment(Arc::new(Self));
        Ok(())
    }
}

impl StatusContribution for Draws {
    fn id(&self) -> &str {
        "draws"
    }

    fn status(&self) -> Option<String> {
        Some(format!("status of {}", std::process::id()))
    }
}

impl PromptAdornment for Draws {
    fn id(&self) -> &str {
        "draws"
    }

    fn slot(&self) -> PromptAdornmentSlot {
        PromptAdornmentSlot::BelowLeft
    }

    fn render(&self, _: &PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>> {
        let text = format!("drawn by {}", std::process::id());
        Some(vec![PromptAdornmentSpan::new(text, Role::Dim)])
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

    fn availability(&self) -> servo_agent_plugin_sdk::Result<()> {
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
