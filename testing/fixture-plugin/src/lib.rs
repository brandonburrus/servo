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
use servo_agent_sdk::PromptEnv;
use servo_agent_sdk::{
    ChildSpec, Command, CommandIo, CommandSpec, ContextPolicy, Error, Executor, ExecutorContext,
    ExecutorFactory, ExecutorInfo, FrontendServices, Invocation, Manifest, ModelDelta,
    ModelRequest, Plugin, PluginConfig, PromptContribution, Provider, ProviderEndpoint,
    ProviderFactory, Registry, Result, SessionHandle, SessionSnapshot, SlashCommand, WireRequest,
};
use tokio::io::AsyncWriteExt;

/// The index line, which the end-to-end suite looks for in `inspect` output.
pub const HELLO_SUMMARY: &str = "Greet someone; use to verify plugin commands work.";

/// What `--help` prints.
pub const HELLO_HELP: &str = "\
usage: hello <name>

Print `hello, <name>`. Bytes piped to stdin are echoed after the greeting.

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

impl Plugin for Fixture {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            "hello",
            env!("CARGO_PKG_VERSION"),
            "A test-only plugin that proves the registry seam works",
        )
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        registry.command(Arc::new(Hello));
        registry.command(Arc::new(Delegate));
        registry.slash_command(Arc::new(Thing));
        registry.slash_command(Arc::new(Slow));
        registry.prompt(Arc::new(Rules));
        registry.provider(Arc::new(FixtureProviderFactory));
        registry.executor(Arc::new(FixtureExecutorFactory));
        registry.context_policy(Arc::new(FixturePolicy));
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
        Ok(WireRequest {
            body: b"{}".to_vec(),
        })
    }

    fn encoder_version(&self) -> u32 {
        1
    }

    async fn send(
        &self,
        _: WireRequest,
        _: servo_agent_sdk::CancellationToken,
    ) -> Result<servo_agent_sdk::BoxStream<'static, Result<ModelDelta>>> {
        Err(Error::Other(
            "the fixture provider only proves registration".to_owned(),
        ))
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct FixtureExecutorFactory;

impl ExecutorFactory for FixtureExecutorFactory {
    fn id(&self) -> &str {
        EXECUTOR_ID
    }

    fn availability(&self) -> std::result::Result<(), String> {
        Ok(())
    }

    fn create(&self, _: &ExecutorContext) -> Result<Arc<dyn Executor>> {
        #[cfg(unix)]
        {
            Ok(Arc::new(servo_agent_sdk::ProcessExecutor::new(
                EXECUTOR_ID,
                ExecutorInfo::new(false, "fixture executor"),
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

    fn view(&self, snapshot: &SessionSnapshot) -> Vec<servo_agent_sdk::Message> {
        snapshot.messages.clone()
    }
}

/// `hello`, as the registry sees it.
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

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let said = match args {
            "" => SLASH_MARKER.to_owned(),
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
        let spec = ChildSpec::new(task).with_commands(servo_agent_sdk::CommandFilter::Only(vec![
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
    sink.write_all(bytes)
        .await
        .map_err(|error| servo_agent_sdk::Error::Other(format!("write to the host: {error}")))
}

/// The prompt block that tells the model the command is there.
#[derive(Clone, Copy, Debug, Default)]
struct Rules;

impl PromptContribution for Rules {
    fn id(&self) -> &'static str {
        "rules"
    }

    /// Between the base prompt and the command index, which is the order the
    /// fixture exists to prove: a plugin block lands where its author asked.
    fn order(&self) -> i32 {
        50
    }

    fn render(&self, _env: &PromptEnv) -> Option<String> {
        Some(RULES.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::path::PathBuf;
    use std::pin::Pin;
    use std::sync::{Arc as Shared, Mutex};
    use std::task::{Context, Poll};

    use servo_agent_sdk::{
        API_VERSION, CommandDoc, Contributions, CreateOpts, EndReason, Error, EventStream,
        ListFilter, ModelInfo, PickItem, ResumeOpts, SessionManager, Spawned, TurnOutcome,
    };

    use super::*;

    /// A sink a test can read back, since [`CommandIo`] takes its writers by value.
    #[derive(Clone, Debug, Default)]
    struct Capture(Shared<Mutex<Vec<u8>>>);

    impl Capture {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    impl tokio::io::AsyncWrite for Capture {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    fn invocation(argv: &[&str], stdin: Option<&[u8]>) -> Invocation {
        let argv = argv.iter().map(|word| (*word).to_owned()).collect();
        let invocation = Invocation::new(argv, PathBuf::from("/tmp"));
        match stdin {
            Some(bytes) => invocation.with_stdin(bytes.to_vec()),
            None => invocation,
        }
    }

    fn contributions() -> Contributions {
        let mut registry = Registry::new("hello");
        fixture_plugin()
            .register(&mut registry, &PluginConfig::default())
            .expect("registering the fixture does not fail");
        registry.into_contributions()
    }

    #[test]
    fn the_fixture_identifies_itself() {
        let manifest = fixture_plugin().manifest();
        assert_eq!(manifest.id, "hello");
        assert_eq!(manifest.api_version, API_VERSION);
    }

    #[test]
    fn the_fixture_installs_two_commands_and_one_block() {
        let contributions = contributions();
        let names: Vec<String> = contributions
            .commands()
            .iter()
            .map(|command| command.spec().name.clone())
            .collect();
        assert_eq!(
            names,
            ["hello", "delegate"],
            "the registry keeps registration order"
        );
        for command in contributions.commands() {
            let spec = command.spec();
            assert!(
                spec.summary_words() <= 60,
                "{} fits the index rule",
                spec.name
            );
        }
        assert_eq!(contributions.prompts().len(), 1);
    }

    #[tokio::test]
    async fn the_command_greets_the_argument_it_was_given() {
        let out = Capture::default();
        let err = Capture::default();
        let io = CommandIo::new(out.clone(), err.clone());
        let code = Hello
            .invoke(invocation(&["world"], None), io)
            .await
            .expect("the sink accepts writes");
        assert_eq!(code, 0);
        assert_eq!(out.text(), "hello, world\n");
        assert_eq!(err.text(), "");
    }

    #[tokio::test]
    async fn the_command_echoes_what_was_piped_to_it() {
        let out = Capture::default();
        let io = CommandIo::new(out.clone(), Capture::default());
        let code = Hello
            .invoke(invocation(&["world"], Some(b"piped\n")), io)
            .await
            .expect("the sink accepts writes");
        assert_eq!(code, 0);
        assert_eq!(out.text(), "hello, world\npiped\n");
    }

    #[tokio::test]
    async fn a_command_with_no_argument_says_how_to_use_it() {
        let err = Capture::default();
        let io = CommandIo::new(Capture::default(), err.clone());
        let code = Hello
            .invoke(invocation(&[], None), io)
            .await
            .expect("the sink accepts writes");
        assert_eq!(code, 2);
        assert_eq!(err.text(), "usage: hello <name>\n");
    }

    /// A handle that records the spec it was given and answers with a fixed reply,
    /// so the command's half of a child session can be tested without one.
    #[derive(Debug)]
    struct Stub(Shared<Mutex<Option<ChildSpec>>>);

    impl Stub {
        /// The stub is only ever asked for children, so the surface half refuses.
        fn not_a_surface(&self) -> Error {
            Error::Invalid("a stub is not a surface".to_owned())
        }
    }

    #[async_trait]
    impl SessionHandle for Stub {
        fn id(&self) -> servo_agent_sdk::SessionId {
            "sess_stub".into()
        }

        fn depth(&self) -> u8 {
            0
        }

        async fn spawn(&self, spec: ChildSpec) -> Result<Spawned> {
            let reply = format!("the child looked at {}", spec.task);
            if let Ok(mut asked) = self.0.lock() {
                *asked = Some(spec);
            }
            Ok(Spawned {
                end: servo_agent_sdk::ReplyEnd::Complete,
                session: Arc::new(Stub(Shared::default())),
                reply,
            })
        }

        async fn ask(&self, _task: &str) -> Result<String> {
            Ok("more".to_owned())
        }

        // This stub is only ever asked for children, so the surface half refuses
        // the way a session no frontend is driving does.
        async fn send(&self, _input: &str) -> Result<servo_agent_sdk::TurnId> {
            Err(self.not_a_surface())
        }

        async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
            Err(self.not_a_surface())
        }

        async fn snapshot(&self) -> Result<servo_agent_sdk::SessionSnapshot> {
            Err(self.not_a_surface())
        }

        async fn interrupt(&self) -> Result<()> {
            Err(self.not_a_surface())
        }

        async fn wait_idle(&self) -> Result<TurnOutcome> {
            Err(self.not_a_surface())
        }

        async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
            Err(self.not_a_surface())
        }
    }

    #[tokio::test]
    async fn delegate_starts_a_child_and_prints_what_it_answered() {
        let asked = Shared::new(Mutex::new(None));
        let invocation =
            invocation(&["read", "the", "tests"], None).with_session(Arc::new(Stub(asked.clone())));
        let out = Capture::default();
        let io = CommandIo::new(out.clone(), Capture::default());
        let code = Delegate
            .invoke(invocation, io)
            .await
            .expect("the child starts");
        assert_eq!(code, 0);
        assert_eq!(out.text(), "the child looked at read the tests\n");
        let spec = asked.lock().unwrap().clone().expect("a child was asked");
        assert_eq!(spec.task, "read the tests");
    }

    #[tokio::test]
    async fn delegate_without_a_session_says_why_it_cannot_run() {
        let err = Capture::default();
        let io = CommandIo::new(Capture::default(), err.clone());
        let code = Delegate
            .invoke(invocation(&["do", "it"], None), io)
            .await
            .expect("the command reports its own failure");
        assert_eq!(code, 1);
        assert_eq!(err.text(), "delegate needs a session to start a child in\n");
    }

    #[tokio::test]
    async fn delegate_with_no_task_says_how_to_use_it() {
        let err = Capture::default();
        let io = CommandIo::new(Capture::default(), err.clone());
        let invocation = invocation(&[], None).with_session(Arc::new(Stub(Shared::default())));
        let code = Delegate
            .invoke(invocation, io)
            .await
            .expect("the command reports its own failure");
        assert_eq!(code, 2);
        assert_eq!(err.text(), "usage: delegate <task>\n");
    }

    /// A manager that opens nothing: a slash command never reaches it.
    #[derive(Debug)]
    struct NoManager;

    #[async_trait]
    impl SessionManager for NoManager {
        async fn create(&self, _opts: CreateOpts) -> Result<servo_agent_sdk::Opened> {
            Err(Error::Other("this manager opens nothing".to_owned()))
        }

        async fn resume(&self, _opts: ResumeOpts) -> Result<servo_agent_sdk::Opened> {
            Err(Error::Other("this manager resumes nothing".to_owned()))
        }

        async fn list(&self, _filter: ListFilter) -> Result<servo_agent_sdk::Listing> {
            Ok(servo_agent_sdk::Listing::default())
        }

        fn models(&self) -> Vec<String> {
            Vec::new()
        }

        async fn close(&self, _session: Arc<dyn SessionHandle>, _reason: EndReason) -> Result<()> {
            Ok(())
        }
    }

    /// A surface that only records what it was told, so the marker a slash
    /// command prints can be read back.
    #[derive(Debug, Default)]
    struct Said(Shared<Mutex<Vec<String>>>);

    impl Said {
        fn said(&self) -> Vec<String> {
            self.0.lock().expect("the record is not poisoned").clone()
        }
    }

    #[async_trait]
    impl FrontendServices for Said {
        fn print(&self, markdown: &str) {
            self.0
                .lock()
                .expect("the record is not poisoned")
                .push(markdown.to_owned());
        }

        async fn ask(&self, _question: &str) -> Result<String> {
            Ok(String::new())
        }

        async fn pick(&self, _title: &str, _items: Vec<PickItem>) -> Result<Option<usize>> {
            Ok(None)
        }

        fn manager(&self) -> Arc<dyn SessionManager> {
            Arc::new(NoManager)
        }

        async fn switch_to(&self, _session: Arc<dyn SessionHandle>) -> Result<()> {
            Ok(())
        }

        fn slash_docs(&self) -> Vec<CommandDoc> {
            Vec::new()
        }

        fn quit(&self) {}
    }

    #[tokio::test]
    async fn the_slash_command_shows_its_marker_in_the_surface() {
        let surface = Said::default();
        Thing
            .run("", &surface, Arc::new(Stub(Shared::default())))
            .await
            .expect("the surface takes the block");
        assert_eq!(surface.said(), [SLASH_MARKER]);
    }

    #[tokio::test]
    async fn the_slash_command_shows_the_argument_it_was_given() {
        let surface = Said::default();
        Thing
            .run("now", &surface, Arc::new(Stub(Shared::default())))
            .await
            .expect("the surface takes the block");
        assert_eq!(surface.said(), [format!("{SLASH_MARKER}: now")]);
    }

    #[test]
    fn the_block_lands_between_the_base_prompt_and_the_index() {
        let contributions = contributions();
        let block = contributions
            .prompts()
            .first()
            .expect("the fixture adds a block");
        assert_eq!(block.plugin(), "hello");
        assert_eq!(block.contribution().id(), "rules");
        assert_eq!(block.contribution().order(), 50);
        let env = PromptEnv::new("macos", "aarch64", "/repo", "2026-12-09");
        assert_eq!(block.contribution().render(&env).as_deref(), Some(RULES));
    }
}
