//! A plugin that exists to be installed by the tests.
//!
//! The reference plugin used to ship as `plugins/hello`, which meant every build
//! carried a plugin no product used. This one is behind the `servo-cli`
//! `fixtures` feature instead: the end-to-end suite installs it so a hosted
//! command can be invoked for real, and no released binary does.
//!
//! It is written the way a third-party plugin would be, against
//! `servo-plugin-api` only, so it exercises the seam an outside plugin uses: a
//! command the model reaches through its shim on `PATH`, and a prompt block that
//! tells the model the command is there.

use std::sync::Arc;

use async_trait::async_trait;
use servo_plugin_api::{
    Command, CommandIo, CommandSpec, Invocation, Manifest, Plugin, PluginConfig,
    PromptContribution, Registry, Result,
};
use servo_protocol::PromptEnv;
use tokio::io::AsyncWriteExt;

/// The index line, which the end-to-end suite looks for in `inspect` output.
pub const HELLO_SUMMARY: &str = "Greet someone; use to verify plugin commands work.";

/// What `--help` prints.
pub const HELLO_HELP: &str = "\
usage: hello <name>

Print `hello, <name>`. Bytes piped to stdin are echoed after the greeting.

The command exists so a build can prove that a plugin command reaches the model \
through its shim and answers with the plugin's own code.";

/// The block this plugin puts in the system prompt.
pub const RULES: &str = "The `hello` command greets someone. It exists to prove plugin commands \
                          work end to end.";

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
        registry.prompt(Arc::new(Rules));
        Ok(())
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

/// Writing to the host's stream is the one failure a command cannot report any
/// other way, so it becomes the harness error rather than a panic.
async fn write(sink: &mut (dyn tokio::io::AsyncWrite + Send + Unpin), bytes: &[u8]) -> Result<()> {
    sink.write_all(bytes)
        .await
        .map_err(|error| servo_plugin_api::Error::Other(format!("write to the host: {error}")))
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

    use servo_plugin_api::{API_VERSION, Contributions};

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
    fn the_fixture_installs_one_command_and_one_block() {
        let contributions = contributions();
        let command = contributions
            .commands()
            .first()
            .expect("the fixture installs a command");
        let spec = command.spec();
        assert_eq!(spec.name, "hello");
        assert_eq!(spec.summary, HELLO_SUMMARY);
        assert!(
            spec.summary_words() <= 60,
            "the summary fits the index rule"
        );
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
