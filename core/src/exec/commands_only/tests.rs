use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use servo_agent_sdk::{
    CallId, Command, CommandIo, CommandSpec, Invocation, Result, SessionId, SpawnSpec,
};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::dispatch::{CallScope, Dispatcher};
use crate::events::{DiscardEvents, Emitter};
use crate::shell::{Shell, ShellCall, ShellSettings};

/// Says what it was given, and waits when it is told to.
struct Say(Arc<Notify>);

#[async_trait]
impl Command for Say {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("say", "says it", "say")
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let said = format!(
            "{:?} {:?}",
            invocation.argv,
            invocation
                .stdin
                .as_deref()
                .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
        );
        io.stdout().write_all(said.as_bytes()).await.unwrap();
        io.stdout().flush().await.unwrap();
        match invocation.argv.first().map(String::as_str) {
            Some("wait") => {
                invocation.cancel.cancelled().await;
                self.0.notify_one();
                Ok(0)
            }
            Some("break") => Err(Error::Other("it broke".to_owned())),
            Some("long") => {
                io.stdout().write_all(&[b'x'; 300_000]).await.unwrap();
                Ok(3)
            }
            _ => Ok(0),
        }
    }
}

struct World {
    home: tempfile::TempDir,
    _dispatcher: Arc<Dispatcher>,
    scope: CallScope,
    stopped: Arc<Notify>,
    shell: Shell,
}

impl World {
    fn new() -> Self {
        let home = tempfile::tempdir().expect("a folder");
        let stopped = Arc::new(Notify::new());
        let dispatcher = Dispatcher::start(
            Some(SessionId::from("01J0000000000000000000000D")),
            Some(home.path().join("bin")),
            &crate::dispatch::tests::registered(vec![Arc::new(Say(Arc::clone(&stopped)))]),
            Emitter::new(Arc::new(DiscardEvents)),
            None,
        );
        let dispatcher = Arc::new(dispatcher.expect("a dispatcher starts"));
        let scope = CallScope::for_owner(
            &dispatcher,
            &CallId::from("call_1"),
            &CancellationToken::new(),
        );
        let mut settings = ShellSettings::new(home.path());
        settings.extra_env = dispatcher.shell_env();
        let shell = Shell::with_env(Arc::new(CommandsOnly::new()), settings, []);
        Self {
            home,
            _dispatcher: dispatcher,
            scope,
            stopped,
            shell,
        }
    }

    fn call<'a>(&'a self, line: &'a str) -> ShellCall<'a> {
        ShellCall {
            env: self.scope.env(),
            root: Some(self.scope.root()),
            ..ShellCall::new("call_1", line)
        }
    }

    async fn run(&self, line: &str) -> std::result::Result<(Option<i32>, String), String> {
        let ran = self
            .shell
            .run(self.call(line), &CancellationToken::new())
            .await
            .map_err(|error| error.to_string())?;
        Ok((ran.status.code, ran.output))
    }
}

#[tokio::test]
async fn a_line_is_handed_to_the_command_as_it_is_written() {
    let world = World::new();
    let ran = world.run("say 'a $b' --c <<'END'\n$(d)\nEND").await;
    let (code, said) = ran.expect("it ran");
    assert_eq!(code, Some(0));
    assert_eq!(said, r#"["a $b", "--c"] Some("$(d)\n")"#);

    let (code, said) = world.run("say long").await.expect("it ran");
    assert_eq!(code, Some(3));
    assert!(said.contains("300013 bytes"), "{said}");

    let (code, said) = world.run("say break").await.expect("it ran");
    assert_eq!(code, Some(1));
    assert!(said.contains("it broke"), "{said}");

    let (code, _) = world.run("ls").await.expect("the session answers");
    assert_eq!(code, Some(127), "no program of the system is looked for");
}

/// The permissions refuse these before. Should one get here all the same, nothing starts.
#[tokio::test]
async fn nothing_that_needs_a_shell_starts_one() {
    let world = World::new();
    let canary = world.home.path().join("canary");
    let touch = format!("touch {}", canary.display());
    for line in [
        touch.clone(),
        format!("say a; {touch}"),
        format!("say a && {touch}"),
        format!("say a\n{touch}"),
        format!("say $({touch})"),
        format!("say `{touch}`"),
        format!("say \"$({touch})\""),
        format!("say <({touch})"),
        format!("say a | {touch}"),
        format!("say a & {touch}"),
        format!("say <<END\n$({touch})\nEND"),
        format!("say a > {}", canary.display()),
        format!("env {touch}"),
        format!("/usr/bin/{touch}"),
        format!("bash -c '{touch}'"),
        format!("say() {{ {touch}; }}; say"),
    ] {
        let ran = world.run(&line).await;
        assert!(ran.map_or(true, |(code, _)| code != Some(0)), "{line}");
        assert!(!canary.exists(), "{line} started something");
    }
}

#[tokio::test]
async fn a_program_is_not_started_either() {
    let spec = SpawnSpec::new("/bin/sh", Path::new("/")).with_args(vec!["x.sh".to_owned()]);
    let error = CommandsOnly::new().spawn(spec).err().expect("refused");
    assert!(error.to_string().contains("starts no program"), "{error}");
}

#[tokio::test]
async fn an_interrupt_and_the_time_limit_reach_the_command() {
    let world = World::new();
    let cancel = CancellationToken::new();
    let stopping = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel.cancel();
    };
    let (ran, ()) = tokio::join!(world.shell.run(world.call("say wait"), &cancel), stopping);
    let ran = ran.expect("it ran");
    assert!(ran.stopped.is_some(), "{ran:?}");
    assert!(ran.output.contains("wait"), "what it said is kept: {ran:?}");
    tokio::time::timeout(Duration::from_secs(5), world.stopped.notified())
        .await
        .expect("the command heard of it");

    let call = ShellCall {
        timeout_s: Some(1),
        ..world.call("say wait")
    };
    let ran = world.shell.run(call, &CancellationToken::new()).await;
    assert!(ran.expect("it ran").stopped.is_some());
    tokio::time::timeout(Duration::from_secs(5), world.stopped.notified())
        .await
        .expect("the command heard of it");
}
