//! A plugin that exists to be installed by the tests.
//!
//! The reference plugin used to ship as `plugins/hello`, which meant every build
//! carried a plugin no product used. This crate is now installed only by the
//! unpublished `servo-agent-e2e` fixture binary, `servo-fixture`: the end-to-end
//! suite installs it so a hosted command can be invoked for real, and no
//! published crate depends on it.
//!
//! It is written the way a third-party plugin would be, against
//! `servo-agent-sdk` only, so it exercises the seam an outside plugin uses: a
//! command the model reaches through its shim on `PATH`, and a prompt block that
//! tells the model the command is there.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::PromptEnv;
use servo_agent_plugin_sdk::{
    ChildSpec, Command, CommandActivity, CommandIo, CommandSpec, ContentPart, ContextPolicy, Error,
    Executor, ExecutorContext, ExecutorFactory, ExecutorInfo, FrontendServices, Invocation,
    Manifest, Message, ModelDelta, ModelRequest, ModelRequestAnswer, ModelRequestHook,
    ModelRequestInput, Picture, Plugin, PluginConfig, PromptBlock, PromptContribution, Provider,
    ProviderEndpoint, ProviderFactory, Registry, Result, SessionCtx, SessionHandle,
    SessionSnapshot, SlashCommand, StopKind, WireRequest,
};
use tokio::io::AsyncWriteExt;

/// The index line, which the end-to-end suite looks for in `inspect` output.
pub const HELLO_SUMMARY: &str = "Greet someone; use to verify plugin commands work.";

/// What `--help` prints.
pub const HELLO_HELP: &str = "\
usage: hello <name>
       hello --picture <file>

Print `hello, <name>`. Bytes piped to stdin are echoed after the greeting. With
--picture, show you <file> instead.

The command exists so a build can prove that a plugin command reaches the model \
through its shim and answers with the plugin's own code.";

/// The `delegate` index line, for the child-session scenario.
pub const DELEGATE_SUMMARY: &str = "Ask a child session a question; use to verify child sessions.";

/// What `delegate --help` prints.
pub const DELEGATE_HELP: &str = "\
usage: delegate <task>

Start a child session, run <task> in it, and print what it answered.

The child is a session of its own: its own log, its own command socket, and a
prompt that lists only the commands it was allowed to see. Use it when the work
belongs to a session whose conversation should not clutter this one.";

/// What the surface shows after `/fixture-thing` runs, which the end-to-end suite
/// looks for to prove a plugin's slash command reached the surface.
pub const SLASH_MARKER: &str = "the fixture slash command ran";

/// What the surface shows when `/fixture-slow` is done, which the end-to-end suite
/// waits for.
pub const SLOW_MARKER: &str = "the slow fixture command finished";

/// The provider api this fixture registers.
pub const PROVIDER_API: &str = "fixture_api";

/// The executor id this fixture registers as a `sandbox.mode`.
pub const EXECUTOR_ID: &str = "fixture_mode";

/// An executor that says it confines commands and does not, so that what depends on a
/// sandbox can be tested on every platform.
pub const CONFINED_EXECUTOR_ID: &str = "fixture_confined";

/// The context policy id this fixture registers.
pub const POLICY_ID: &str = "fixture_policy";

/// The external command this fixture hosts, when an executable exists.
pub const EXTERNAL_NAME: &str = "fixture-ext";

/// The external command's index line.
pub const EXTERNAL_SUMMARY: &str = "Echo arguments through the fixture external command.";

/// The block this plugin puts in the system prompt.
pub const RULES: &str = "The `hello` command greets someone and `delegate` asks a child session \
                          a question. Both exist to prove plugin commands work end to end.";

/// The fixture plugin, for the composition root that installs it.
///
/// A function rather than a public type: the caller only ever needs the handle,
/// and the point of the crate is that the registry treats it like any other.
#[must_use]
pub fn fixture_plugin() -> Arc<dyn Plugin> {
    Arc::new(Fixture)
}

#[derive(Clone, Copy, Debug, Default)]
struct Fixture;

#[async_trait]
impl Plugin for Fixture {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            "hello",
            env!("CARGO_PKG_VERSION"),
            "A test-only plugin that proves the registry seam works",
        )
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        registry.command(Arc::new(Hello));
        registry.command(Arc::new(Delegate));
        registry.slash_command(Arc::new(Thing));
        registry.slash_command(Arc::new(Slow));
        registry.prompt(Arc::new(Rules));
        registry.provider(Arc::new(FixtureProviderFactory));
        registry.executor(Arc::new(FixtureExecutorFactory { confined: false }));
        registry.executor(Arc::new(FixtureExecutorFactory { confined: true }));
        registry.context_policy(Arc::new(FixturePolicy));
        registry.hook_model_request(Arc::new(Gate));
        if let Some(program) = external_program() {
            registry.external_command(
                CommandSpec::new(EXTERNAL_NAME, EXTERNAL_SUMMARY, "usage: fixture-ext <args>")
                    .with_env_allowlist(["FIXTURE_ALLOWED"]),
                program,
            );
        }
        Ok(())
    }
}

/// Names another program for the external command, so a test can register one
/// that cannot run.
pub const EXTERNAL_PROGRAM_ENV: &str = "FIXTURE_EXTERNAL_PROGRAM";

/// Names a pipe that the system prompt waits for, so a test can hold a session that opens.
/// Without the file, nothing waits.
pub const PROMPT_WAITS_ENV: &str = "FIXTURE_PROMPT_WAITS_FOR";

/// An absolute environment-printing executable, when this platform has one.
fn external_program() -> Option<std::path::PathBuf> {
    if let Some(program) = std::env::var_os(EXTERNAL_PROGRAM_ENV) {
        return Some(program.into());
    }
    ["/usr/bin/env", "/bin/env"]
        .into_iter()
        .map(std::path::PathBuf::from)
        .find(|path| path.is_file())
}

#[derive(Clone, Copy, Debug, Default)]
struct FixtureProviderFactory;

impl ProviderFactory for FixtureProviderFactory {
    fn api(&self) -> &str {
        PROVIDER_API
    }

    fn create(&self, _: &ProviderEndpoint, _: &str) -> Result<Arc<dyn Provider>> {
        Ok(Arc::new(FixtureProvider))
    }
}

struct FixtureProvider;

#[async_trait]
impl Provider for FixtureProvider {
    fn id(&self) -> &str {
        PROVIDER_API
    }

    fn encode(&self, _: &ModelRequest) -> Result<WireRequest> {
        Ok(WireRequest::new(b"{}".to_vec()))
    }

    fn encoder_version(&self) -> u32 {
        1
    }

    async fn send(
        &self,
        _: WireRequest,
        _: servo_agent_plugin_sdk::CancellationToken,
    ) -> Result<servo_agent_plugin_sdk::BoxStream<'static, Result<ModelDelta>>> {
        Err(Error::Other(
            "the fixture provider only proves registration".to_owned(),
        ))
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct FixtureExecutorFactory {
    confined: bool,
}

impl FixtureExecutorFactory {
    const fn name(self) -> &'static str {
        if self.confined {
            CONFINED_EXECUTOR_ID
        } else {
            EXECUTOR_ID
        }
    }
}

impl ExecutorFactory for FixtureExecutorFactory {
    fn id(&self) -> &str {
        self.name()
    }

    fn availability(&self) -> servo_agent_plugin_sdk::Result<()> {
        Ok(())
    }

    fn create(&self, _: &ExecutorContext) -> Result<Arc<dyn Executor>> {
        #[cfg(unix)]
        {
            Ok(Arc::new(servo_agent_plugin_sdk::ProcessExecutor::new(
                self.name(),
                ExecutorInfo::new(self.confined, "fixture executor"),
            )))
        }
        #[cfg(not(unix))]
        {
            Err(Error::Invalid(
                "the fixture executor is unavailable on this platform".to_owned(),
            ))
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct FixturePolicy;

impl ContextPolicy for FixturePolicy {
    fn id(&self) -> &str {
        POLICY_ID
    }

    fn wraps(&self) -> Option<&str> {
        Some("compaction")
    }

    fn view(&self, snapshot: &SessionSnapshot) -> Vec<servo_agent_plugin_sdk::Message> {
        servo_agent_plugin_sdk::EditContextPolicy.view(snapshot)
    }
}

/// `hello`, as the registry sees it.
/// A task holding this makes the fixture stop the turn for a limit of its own.
const LIMIT_TASK: &str = "fixture-limit";

/// A task holding this makes the fixture's hook fault.
const FAULT_TASK: &str = "fixture-fault";

/// A task holding this makes the fixture stop the turn with a reason and advice that
/// quote the endpoint's key, as a plugin that shows what it looked at could.
const QUOTE_TASK: &str = "fixture-quote";

/// A gate that stops or faults only when a task asks it to, which is how a test
/// sees what a plugin that is not `budgeting` gets from a host.
#[derive(Clone, Copy, Debug, Default)]
struct Gate;

#[async_trait]
impl ModelRequestHook for Gate {
    async fn call(&self, input: ModelRequestInput, _: &SessionCtx) -> Result<ModelRequestAnswer> {
        let asked = |marker: &str| {
            input.request.messages.iter().any(|message| {
                matches!(message, Message::User { content, .. } if content.iter().any(
                    |part| matches!(part, ContentPart::Text { text } if text.contains(marker)),
                ))
            })
        };
        if asked(FAULT_TASK) {
            return Err(Error::Other("the fixture was asked to fault".to_owned()));
        }
        if asked(QUOTE_TASK) {
            let key = std::env::var("MOCK_API_KEY").unwrap_or_default();
            return Ok(ModelRequestAnswer::stop_for(
                StopKind::new(StopKind::LIMIT),
                format!("the request holds {key}"),
                format!("take {key} out"),
            ));
        }
        if asked(LIMIT_TASK) {
            return Ok(ModelRequestAnswer::stop_for(
                StopKind::new(StopKind::LIMIT),
                "the fixture limit was reached",
                "ask for less",
            ));
        }
        Ok(ModelRequestAnswer::unchanged())
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Hello;

#[async_trait]
impl Command for Hello {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("hello", HELLO_SUMMARY, HELLO_HELP)
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let Some(name) = invocation.argv.first() else {
            write(io.stderr(), b"usage: hello <name>\n").await?;
            return Ok(2);
        };
        if let ("--picture", Some(file)) = (name.as_str(), invocation.argv.get(1)) {
            let bytes = tokio::fs::read(invocation.cwd.join(file))
                .await
                .map_err(|error| Error::Other(error.to_string()))?;
            return match io.pictures(vec![Picture::new(file, bytes)]).await.remove(0) {
                Ok(_) => write(io.stdout(), b"here it is\n").await.map(|()| 0),
                Err(error) => {
                    let said = format!("{error}\n");
                    write(io.stderr(), said.as_bytes()).await.map(|()| 1)
                }
            };
        }
        let greeting = format!("hello, {name}\n");
        write(io.stdout(), greeting.as_bytes()).await?;
        if let Some(stdin) = invocation.stdin.as_deref() {
            write(io.stdout(), stdin).await?;
        }
        Ok(0)
    }
}

/// `fixture-thing`, as the registry sees it: a slash command, which the surface
/// runs itself and never sends to the model.
#[derive(Clone, Copy, Debug, Default)]
struct Thing;

#[async_trait]
impl SlashCommand for Thing {
    fn name(&self) -> &str {
        "fixture-thing"
    }

    fn summary(&self) -> &str {
        "Prove a plugin's slash command runs in the surface"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let said = match args {
            "" => SLASH_MARKER.to_owned(),
            "panic" => panic!("{SLASH_MARKER}"),
            args => format!("{SLASH_MARKER}: {args}"),
        };
        services.print(&said);
        Ok(())
    }
}

/// `fixture-slow`: a slash command that takes a while and does not say it can be
/// cancelled, so the surface must run it to the end whatever is typed meanwhile.
#[derive(Clone, Copy, Debug, Default)]
struct Slow;

#[async_trait]
impl SlashCommand for Slow {
    fn name(&self) -> &str {
        "fixture-slow"
    }

    fn summary(&self) -> &str {
        "Prove a slash command that cannot be cancelled runs to the end"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Running the slow fixture")
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        services.print(SLOW_MARKER);
        Ok(())
    }
}

/// `delegate`, as the registry sees it: a command that starts a session.
#[derive(Clone, Copy, Debug, Default)]
struct Delegate;

#[async_trait]
impl Command for Delegate {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("delegate", DELEGATE_SUMMARY, DELEGATE_HELP)
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let Some(session) = &invocation.session else {
            write(
                io.stderr(),
                b"delegate needs a session to start a child in\n",
            )
            .await?;
            return Ok(1);
        };
        if invocation.argv.is_empty() {
            write(io.stderr(), b"usage: delegate <task>\n").await?;
            return Ok(2);
        }
        let task = invocation.argv.join(" ");
        // Narrowed on purpose: the child keeps `delegate` and the external
        // command and nothing else, so the resume scenario has a filter to come
        // back to and a command it must not have afterwards.
        let spec =
            ChildSpec::new(task).with_commands(servo_agent_plugin_sdk::CommandFilter::Only(vec![
                "delegate".to_owned(),
                EXTERNAL_NAME.to_owned(),
            ]));
        let spawned = session.spawn(spec).await?;
        write(io.stdout(), format!("{}\n", spawned.reply).as_bytes()).await?;
        Ok(0)
    }
}

/// Writing to the host's stream is the one failure a command cannot report any
/// other way, so it becomes the harness error rather than a panic.
async fn write(sink: &mut (dyn tokio::io::AsyncWrite + Send + Unpin), bytes: &[u8]) -> Result<()> {
    sink.write_all(bytes).await.map_err(|error| {
        servo_agent_plugin_sdk::Error::Other(format!("write to the host: {error}"))
    })
}

/// The prompt block that tells the model the command is there.
#[derive(Clone, Copy, Debug, Default)]
struct Rules;

#[async_trait]
impl PromptContribution for Rules {
    fn id(&self) -> &'static str {
        "rules"
    }

    /// Between the base prompt and the command index, which is the order the
    /// fixture exists to prove: a plugin block lands where its author asked.
    fn order(&self) -> i32 {
        50
    }

    async fn render(&self, _env: &PromptEnv) -> Option<PromptBlock> {
        if let Some(pipe) = std::env::var_os(PROMPT_WAITS_ENV) {
            // Opening a pipe waits for its other end.
            let _ = tokio::task::spawn_blocking(move || std::fs::read(pipe)).await;
        }
        Some(PromptBlock::new(RULES))
    }
}

#[cfg(test)]
mod tests;
