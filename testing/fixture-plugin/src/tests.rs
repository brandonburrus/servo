use async_trait::async_trait;
use servo_agent_plugin_sdk::{SessionDriver, SessionOps, SessionRef};
use servo_agent_plugin_sdk::{SwitchTo, Switched};
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc as Shared, Mutex};
use std::task::{Context, Poll};

use servo_agent_plugin_sdk::{
    API_VERSION, CommandDoc, Contributions, CreateOpts, EndReason, Error, EventStream, ListFilter,
    ModelInfo, PickItem, ResumeOpts, Sessions, Spawned, TurnOutcome,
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
    futures::FutureExt::now_or_never(
        fixture_plugin().register(&mut registry, &PluginConfig::default()),
    )
    .expect("registration waits on nothing")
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
impl SessionRef for Stub {
    fn id(&self) -> servo_agent_plugin_sdk::SessionId {
        "sess_stub".into()
    }

    fn depth(&self) -> u8 {
        0
    }
}

#[async_trait]
impl SessionOps for Stub {
    async fn spawn(&self, spec: ChildSpec) -> Result<Spawned> {
        let reply = format!("the child looked at {}", spec.task);
        if let Ok(mut asked) = self.0.lock() {
            *asked = Some(spec);
        }
        Ok(Spawned::new(
            Arc::new(Stub(Shared::default())),
            reply,
            servo_agent_plugin_sdk::ReplyEnd::Complete,
        ))
    }
}

#[async_trait]
impl SessionDriver for Stub {
    async fn ask(&self, _task: &str) -> Result<String> {
        Ok("more".to_owned())
    }

    // This stub is only ever asked for children, so the surface half refuses
    // the way a session no frontend is driving does.
    async fn send(
        &self,
        _input: servo_agent_plugin_sdk::Input,
    ) -> Result<servo_agent_plugin_sdk::TurnId> {
        Err(self.not_a_surface())
    }

    async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
        Err(self.not_a_surface())
    }

    async fn snapshot(&self) -> Result<servo_agent_plugin_sdk::SessionSnapshot> {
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
impl Sessions for NoManager {
    async fn create(&self, _opts: CreateOpts) -> Result<servo_agent_plugin_sdk::Opened> {
        Err(Error::Other("this manager opens nothing".to_owned()))
    }

    async fn resume(&self, _opts: ResumeOpts) -> Result<servo_agent_plugin_sdk::Opened> {
        Err(Error::Other("this manager resumes nothing".to_owned()))
    }

    async fn list(&self, _filter: ListFilter) -> Result<servo_agent_plugin_sdk::Listing> {
        Ok(servo_agent_plugin_sdk::Listing::default())
    }

    async fn close(&self, _session: Arc<dyn SessionHandle>, _reason: EndReason) -> Result<()> {
        Ok(())
    }
    async fn fork(
        &self,
        _opts: servo_agent_plugin_sdk::ForkOpts,
    ) -> Result<servo_agent_plugin_sdk::Forked> {
        Err(Error::Invalid("this manager cannot fork".to_owned()))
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

    fn sessions(&self) -> Arc<dyn Sessions> {
        Arc::new(NoManager)
    }

    async fn switch_to(&self, _: SwitchTo) -> Result<Switched> {
        Err(Error::Invalid("this surface opens no session".to_owned()))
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

#[tokio::test]
async fn the_block_lands_between_the_base_prompt_and_the_index() {
    let contributions = contributions();
    let block = contributions
        .prompts()
        .first()
        .expect("the fixture adds a block");
    assert_eq!(block.plugin(), "hello");
    assert_eq!(block.item().id(), "rules");
    assert_eq!(block.item().order(), 50);
    let env = PromptEnv::new("macos", "aarch64", "/repo");
    assert_eq!(
        block.item().render(&env).await,
        Some(servo_agent_plugin_sdk::PromptBlock::new(RULES))
    );
}
