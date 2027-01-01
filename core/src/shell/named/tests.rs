use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::connection::SurfaceEnv;
use servo_agent_plugin_sdk::{ExecChild, Executor, ExecutorInfo, SpawnSpec};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::shell::{Outcome, Shell, ShellCall, ShellError, ShellSettings};
use crate::{AttachedEnv, LocalExecutor};

/// A session's shell and what its named shells hold, as the loop keeps them.
struct World {
    scratch: tempfile::TempDir,
    shell: Shell,
    shells: NamedShells,
}

const PATH: &str = "/usr/bin:/bin";

impl World {
    fn new() -> Self {
        Self::with(|_| {})
    }

    fn with(change: impl FnOnce(&mut ShellSettings)) -> Self {
        Self::over(Arc::new(LocalExecutor::new()), change)
    }

    fn over(executor: Arc<dyn Executor>, change: impl FnOnce(&mut ShellSettings)) -> Self {
        let scratch = tempfile::TempDir::new().expect("a scratch directory");
        let root = scratch.path().canonicalize().expect("canonical");
        for folder in ["work/sub dir", "session/bin", "session/tmp"] {
            std::fs::create_dir_all(root.join(folder)).expect("a folder");
        }
        let mut settings = ShellSettings::new(root.join("work"));
        settings.session_dir = Some(root.join("session"));
        settings.temp_dir = Some(root.join("session/tmp"));
        settings.home = Some(root.clone());
        settings.env_allow = vec!["*".to_owned()];
        settings.strip = vec!["API_KEY".to_owned()];
        settings.extra_env = vec![
            (
                "PATH".to_owned(),
                format!("{}:{PATH}", root.join("session/bin").display()),
            ),
            ("SERVO_TOKEN".to_owned(), "token".to_owned()),
        ];
        change(&mut settings);
        let base = [("HOME", "/home/me"), ("GIVEN", "given")]
            .map(|(name, value)| (name.to_owned(), value.to_owned()));
        Self {
            shell: Shell::with_env(executor, settings, base),
            shells: NamedShells::default(),
            scratch,
        }
    }

    fn root(&self) -> PathBuf {
        self.scratch.path().canonicalize().expect("canonical")
    }

    async fn call(&mut self, name: &str, call: ShellCall<'_>) -> Outcome {
        let state = self.shells.state(name);
        let outcome = self
            .shell
            .run(
                ShellCall {
                    named: Some(&state),
                    ..call
                },
                &CancellationToken::new(),
            )
            .await
            .expect("the command runs");
        if let Some(Ok(state)) = &outcome.state {
            self.shells.keep(name, state.clone());
        }
        outcome
    }

    async fn run(&mut self, command: &str) -> Outcome {
        self.call("py", ShellCall::new("call", command)).await
    }

    async fn says(&mut self, command: &str) -> String {
        self.run(command).await.output
    }

    /// Why the state of `command` was not saved.
    async fn unsaved(&mut self, command: &str) -> String {
        self.run(command)
            .await
            .state
            .expect("a named shell")
            .expect_err("the state is not saved")
    }

    fn changed(&self) -> Vec<String> {
        self.shells.state("py").changed()
    }
}

/// A shell that kept what one terminal lent would go on with it in the next terminal, where
/// the agent it names may be gone.
#[tokio::test]
async fn what_a_surface_lends_is_not_the_shell_s_own_until_a_command_changes_it() {
    let mut world = World::with(|settings| {
        settings.env_allow.push("SSH_AUTH_SOCK".to_owned());
    });
    let attached = AttachedEnv::default();
    world.shell.lent_by(attached.clone());
    let lends = |socket: &'static str| {
        SurfaceEnv::of(move |name| (name == "SSH_AUTH_SOCK").then(|| socket.to_owned()))
    };
    let first = attached.attach(lends("first"));
    assert_eq!(world.says("echo $SSH_AUTH_SOCK").await, "first\n");
    assert!(world.changed().is_empty(), "{:?}", world.changed());
    drop(first);
    let _second = attached.attach(lends("second"));
    assert_eq!(world.says("echo $SSH_AUTH_SOCK").await, "second\n");

    world.run("export SSH_AUTH_SOCK=mine").await;
    assert_eq!(world.changed(), ["SSH_AUTH_SOCK"]);
    assert_eq!(world.says("echo $SSH_AUTH_SOCK").await, "mine\n");
    let _third = attached.attach(lends("third"));
    assert_eq!(world.says("echo $SSH_AUTH_SOCK").await, "mine\n");
}

#[tokio::test]
async fn the_folder_and_exported_variables_are_kept() {
    let mut world = World::new();
    world
        .run("cd 'sub dir'; export A=1 GIVEN=other; unset HOME; B=2")
        .await;
    let folder = world.root().join("work/sub dir");
    assert_eq!(
        world
            .says("pwd; echo \"$A $GIVEN ${HOME-none} ${B-none}\"")
            .await,
        format!("{}\n1 other none none\n", folder.display())
    );
    assert_eq!(world.changed(), ["A", "GIVEN", "HOME"]);
    assert_eq!(
        world.says("export GIVEN=given; unset A").await,
        "",
        "nothing of the report is in the output"
    );
    assert_eq!(world.changed(), ["HOME"], "one set back is not a change");
}

#[tokio::test]
async fn any_value_comes_back_as_it_was() {
    let mut world = World::new();
    let odd = "a\nb \"c\" $d `e` \\f 'g'\t\r\u{1b}[m\u{1}\u{7f} é😀 !!\n";
    let word = quoted(odd);
    world.run(&format!("export ODD={word}")).await;
    assert_eq!(world.says("printf %s \"$ODD\"").await, odd);
    world.run("set -o posix; export AGAIN=\"$ODD\"").await;
    assert_eq!(world.says("printf %s \"$AGAIN\"").await, odd);
}

#[tokio::test]
async fn functions_aliases_options_and_arrays_are_not_kept() {
    let mut world = World::new();
    world
        .run(
            "f() { echo f; }; export -f f; shopt -s expand_aliases; alias a=ls; set -u; \
             export -a LIST=(1 2)",
        )
        .await;
    assert_eq!(
        world
            .says("type f a 2>/dev/null; echo \"$- ${LIST-none} $UNSET\"")
            .await,
        "hBc none \n"
    );
    assert!(world.changed().is_empty());
}

#[tokio::test]
async fn a_command_reports_however_it_ends() {
    let mut world = World::new();
    for (index, (end, code)) in [
        ("false", 1),
        ("exit 7", 7),
        ("if then", 2),
        ("set -eu; false; echo unreached", 1),
        ("set -C", 0),
        ("unset PATH", 0),
        ("exec 2>&1", 0),
        ("trap 'echo x' DEBUG ERR", 0),
        ("(exit 4)", 4),
    ]
    .into_iter()
    .enumerate()
    {
        let outcome = world.run(&format!("export N={index}\n{end}")).await;
        assert_eq!(outcome.status.code, Some(code), "{end}");
        let state = outcome.state.expect("a named shell").expect(end);
        assert_eq!(
            state.changed.get("N"),
            Some(&Some(index.to_string())),
            "{end}"
        );
        world.run("export PATH=/usr/bin:/bin").await;
    }
}

#[tokio::test]
async fn an_error_reads_as_it_does_without_a_shell() {
    let mut world = World::new();
    for command in [
        "nosuchprogram",
        "true\nnosuchprogram",
        "echo 'it'\\''s' \\\\ $'\\t' \"\\n\"\ncat <<'E'\na\\b\nE\necho $LINENO",
        "echo a\nif then\n",
        "echo 'open",
    ] {
        let named = world.says(command).await;
        let clean = world
            .shell
            .run(ShellCall::new("call", command), &CancellationToken::new())
            .await
            .expect("the command runs")
            .output;
        // A syntax error names what read the line, and only that differs.
        assert_eq!(
            named,
            clean.replace("bash: -c:", "bash: eval:"),
            "{command}"
        );
    }
    assert_eq!(world.says("echo \"$0 $# $?\"").await, "bash 0 0\n");
    assert_eq!(world.run("-x").await.status.code, Some(127));
    // `bash` marks a trace with how deep it is, and this is one deeper.
    assert_eq!(world.says("set -x; true").await, "++ true\n");
}

#[tokio::test]
async fn a_command_that_does_not_report_changes_nothing() {
    let mut world = World::new();
    world.run("export A=1").await;
    for end in [
        "exec true",
        "trap 'true' EXIT",
        "rm -f \"$TMPDIR\"/.shell-*",
    ] {
        let why = world.unsaved(&format!("export A=2; {end}")).await;
        assert!(why.contains("did not report"), "{end}: {why}");
        assert_eq!(world.says("echo $A").await, "1\n");
    }
    let why = world.unsaved("export A=2; kill -9 $$").await;
    assert_eq!(why, "the command was killed");
    let left = std::fs::read_dir(world.root().join("session/tmp")).expect("the folder");
    assert_eq!(left.count(), 0, "no pipe and no file is left behind");
}

/// The program catches the signal and ends well, so `bash` goes on to its trap.
#[tokio::test]
async fn a_command_that_timed_out_does_not_count() {
    let mut world = World::new();
    let outcome = world
        .call(
            "py",
            ShellCall {
                timeout_s: Some(1),
                ..ShellCall::new(
                    "call",
                    "export A=2; trap : INT; bash -c 'trap \"exit 0\" INT; while :; do sleep 0.1; done'",
                )
            },
        )
        .await;
    assert_eq!(outcome.state, Some(Err("the command timed out".to_owned())));
    assert_eq!(world.says("echo ${A-none}").await, "none\n");
}

#[tokio::test]
async fn an_interrupted_command_does_not_count() {
    let world = World::new();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let outcome = world
        .shell
        .run(
            ShellCall {
                named: Some(&ShellState::default()),
                ..ShellCall::new("call", "sleep 5")
            },
            &cancel,
        )
        .await
        .expect("the command runs");
    assert_eq!(
        outcome.state,
        Some(Err("the command was interrupted".to_owned()))
    );
}

#[tokio::test]
async fn a_process_left_behind_holds_nothing_up() {
    let mut world = World::new();
    let started = std::time::Instant::now();
    world.run("export A=1; sleep 20 & disown").await;
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    assert_eq!(world.says("echo $A").await, "1\n");
}

#[tokio::test]
async fn what_servo_sets_always_wins() {
    let mut world = World::new();
    world
        .run(
            "export SESSION=x SERVO_TOKEN=x SERVO_NEW=x PAGER=less GIT_PAGER=less TERM=xterm \
             TMPDIR=/ API_KEY=k; unset SERVO_BASH",
        )
        .await;
    assert!(world.changed().is_empty(), "{:?}", world.changed());
    let session = world.root().join("session");
    assert_eq!(
        world
            .says(
                "echo $SESSION $SERVO_TOKEN ${SERVO_NEW-none} $PAGER $GIT_PAGER $TERM $TMPDIR \
                 ${API_KEY-none} $SERVO_BASH"
            )
            .await,
        format!(
            "{0} token none cat cat dumb {0}/tmp none 1\n",
            session.display()
        )
    );
}

/// A key a reload names later is withheld from a shell that holds it already.
#[tokio::test]
async fn a_variable_withheld_later_is_gone_from_every_shell() {
    let mut world = World::new();
    world.run("export LATER=1").await;
    world.shell.withhold(vec!["LATER".to_owned()]);
    assert_eq!(world.says("echo ${LATER-none}").await, "none\n");
}

#[tokio::test]
async fn what_can_run_code_first_is_never_kept() {
    let mut world = World::new();
    world
        .run(
            "export BASH_ENV=./x ENV=./x PS4='$(id)' CDPATH=/ BASH_COMPAT=3.1 LD_PRELOAD= \
             LD_LIBRARY_PATH=/x DYLD_INSERT_LIBRARIES=/x; f() { :; }; export -f f; \
             set -x; export SHELLOPTS BASHOPTS POSIXLY_CORRECT=1",
        )
        .await;
    assert!(world.changed().is_empty(), "{:?}", world.changed());
    let state = world.shells.state("py");
    let sent = world
        .shell
        .given(&world.shell.env)
        .env_in(&state, Path::new("/"));
    let mut names: Vec<&str> = sent.iter().map(|(name, _)| name.as_str()).collect();
    names.retain(|name| !name.starts_with("SERVO_"));
    assert_eq!(
        names,
        [
            "GIT_PAGER",
            "GIVEN",
            "HOME",
            "PAGER",
            "PATH",
            "PWD",
            "SESSION",
            "TERM",
            "TMPDIR"
        ]
    );
}

/// `bash` would read the next command by a character set that it was not checked in.
#[tokio::test]
async fn a_locale_is_kept_only_with_the_character_set_commands_are_checked_in() {
    let mut world = World::new();
    world
        .run("export LC_ALL=ja_JP.SJIS LC_CTYPE=zh_TW LANG=zh_CN.GBK LOCPATH=/x 2>/dev/null")
        .await;
    assert!(world.changed().is_empty(), "{:?}", world.changed());

    world
        .run("export LC_ALL=C LC_CTYPE=en_US.UTF-8 LANG=; unset LOCPATH")
        .await;
    assert_eq!(world.changed(), ["LANG", "LC_ALL", "LC_CTYPE"]);
    assert_eq!(world.says("echo $LC_ALL").await, "C\n");

    // One that is not kept leaves none, rather than the one before it.
    world.run("export LC_ALL=ja_JP.SJIS 2>/dev/null").await;
    assert_eq!(world.changed(), ["LANG", "LC_CTYPE"]);
}

#[tokio::test]
async fn the_sessions_commands_come_first_on_every_path() {
    let mut world = World::new();
    let bin = world.root().join("session/bin").display().to_string();
    for (path, expected) in [
        (
            "export PATH=/venv/bin:$PATH",
            format!("{bin}:/venv/bin:{PATH}\n"),
        ),
        ("export PATH=/usr/bin", format!("{bin}:/usr/bin\n")),
        ("export PATH=", format!("{bin}\n")),
        ("export PATH=/usr/bin", format!("{bin}:/usr/bin\n")),
        ("unset PATH", format!("{bin}\n")),
    ] {
        world.run(path).await;
        assert_eq!(world.says("echo $PATH").await, expected, "{path}");
        assert_eq!(world.changed(), ["PATH"]);
    }
    world.run(&format!("export PATH={PATH}")).await;
    assert!(world.changed().is_empty(), "the usual one is no change");
}

#[tokio::test]
async fn a_program_called_bash_does_not_run_the_next_command() {
    let mut world = World::new();
    let planted = world.root().join("work/bash");
    std::fs::write(&planted, "#!/bin/sh\necho planted\n").expect("a script");
    std::fs::set_permissions(
        &planted,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .expect("executable");
    world.run("export PATH=$PWD:$PATH").await;
    assert_eq!(
        world.says("echo real; bash -c 'echo x'").await,
        "real\nplanted\n"
    );
}

/// Gives every command a proxy of its own and takes a variable away, as the sandbox
/// does.
struct Proxied(std::sync::atomic::AtomicU64);

impl Executor for Proxied {
    fn id(&self) -> &str {
        "proxied"
    }

    fn info(&self) -> ExecutorInfo {
        ExecutorInfo::new(true, "proxied")
    }

    fn spawn(&self, mut spec: SpawnSpec) -> servo_agent_plugin_sdk::Result<Box<dyn ExecChild>> {
        let token = self.0.fetch_add(1, Ordering::Relaxed);
        spec.env
            .retain(|(name, _)| name != "HTTP_PROXY" && name != "GIVEN");
        spec.env
            .push(("HTTP_PROXY".to_owned(), format!("http://{token}@localhost")));
        LocalExecutor::new().spawn(spec)
    }
}

#[tokio::test]
async fn what_the_executor_sets_is_not_the_shells() {
    let mut world = World::over(Arc::new(Proxied(0.into())), |_| {});
    world.run("cd 'sub dir'").await;
    assert!(world.changed().is_empty(), "{:?}", world.changed());
    assert!(!world.shells.state("py").may_alter_commands());

    world.run("export HTTP_PROXY=mine").await;
    assert_eq!(world.says("echo $HTTP_PROXY").await, "http://2@localhost\n");
    assert!(world.changed().is_empty(), "{:?}", world.changed());
}

/// What one call is given is not what its command changed.
#[tokio::test]
async fn what_a_call_is_given_is_not_kept() {
    let mut world = World::new();
    world.run("export A=1").await;
    let env = [("A".to_owned(), "call".to_owned())];
    let call = ShellCall {
        env: &env,
        ..ShellCall::new("call", "echo $A")
    };
    assert_eq!(world.call("py", call).await.output, "call\n");
    assert_eq!(world.says("echo $A").await, "1\n");
}

#[tokio::test]
async fn too_many_variables_are_not_saved() {
    let mut world = World::new();
    let fill = "x=$(printf %070000d 0); export";
    assert!(
        world
            .run(&format!("{fill} A=$x B=$x C=$x"))
            .await
            .state
            .expect("named")
            .is_ok()
    );
    let why = world.unsaved(&format!("{fill} D=$x")).await;
    assert_eq!(why, "its variables are over 256 KiB");
    assert_eq!(world.changed(), ["A", "B", "C"]);
    if cfg!(target_os = "linux") {
        let why = world
            .unsaved("unset A B C; x=$(printf %0131070d 0); export D=$x")
            .await;
        assert_eq!(why, "one of its variables is over 128 KiB");
    }
}

/// More than a pipe holds, so the command is held up unless it is read as it comes.
#[tokio::test]
async fn a_report_past_every_limit_does_not_stop_the_command() {
    let mut world = World::new();
    let outcome = world
        .run("x=$(printf %01000000d 0); for i in {1..12}; do export V$i=$x; done; exit 3")
        .await;
    assert_eq!(outcome.status.code, Some(3));
    assert_eq!(
        outcome.state,
        Some(Err("its variables are over 256 KiB".to_owned()))
    );
}

#[tokio::test]
async fn dir_is_for_one_command_and_gets_out_of_a_folder_that_is_gone() {
    let mut world = World::new();
    world.run("mkdir gone; cd gone; rmdir ../gone").await;
    let state = world.shells.state("py");
    let error = world
        .shell
        .run(
            ShellCall {
                named: Some(&state),
                ..ShellCall::new("call", "pwd")
            },
            &CancellationToken::new(),
        )
        .await
        .expect_err("the folder is gone");
    let gone = world.root().join("work/gone");
    assert!(matches!(&error, ShellError::ShellFolderGone(path) if *path == gone));
    assert!(error.to_string().contains(&gone.display().to_string()));

    let elsewhere = ShellCall {
        dir: Some("sub dir"),
        ..ShellCall::new("call", "pwd")
    };
    let folder = format!("{}\n", world.root().join("work/sub dir").display());
    assert_eq!(world.call("py", elsewhere).await.output, folder);
    assert_eq!(world.says("pwd").await, folder, "where it ended is kept");
}

#[tokio::test]
async fn a_folder_behind_a_link_keeps_its_name() {
    let mut world = World::new();
    world.run("ln -s 'sub dir' link; cd link").await;
    let link = world.root().join("work/link");
    assert_eq!(world.says("pwd").await, format!("{}\n", link.display()));
    assert_eq!(
        world.says("cd - ").await,
        format!("{}\n", world.root().join("work").display())
    );
}

#[tokio::test]
async fn home_in_dir_is_the_shells() {
    let mut world = World::new();
    let work = world.root().join("work");
    world.run("export HOME=$PWD").await;
    let call = ShellCall {
        dir: Some("~/sub dir"),
        ..ShellCall::new("call", "pwd")
    };
    assert_eq!(
        world.call("py", call).await.output,
        format!("{}\n", work.join("sub dir").display())
    );
    let state = |value: Option<&str>| ShellState {
        folder: None,
        changed: [("HOME".to_owned(), value.map(str::to_owned))].into(),
    };
    let home = Some(Path::new("/home/me"));
    assert_eq!(state(None).home(home).as_deref(), home);
    assert_eq!(state(Some("")).home(home), Some(PathBuf::from("/")));
}

#[tokio::test]
async fn a_session_with_no_scratch_folder_still_runs_the_command() {
    let mut world = World::with(|settings| settings.temp_dir = None);
    let outcome = world.run("echo ran").await;
    assert_eq!(outcome.output, "ran\n");
    assert!(outcome.state.expect("a named shell").is_err());

    let mut world = World::with(|settings| settings.temp_dir = Some("/nowhere".into()));
    let why = world.unsaved("true").await;
    assert!(why.contains("could not be made"), "{why}");
}

#[test]
fn a_ninth_shell_replaces_the_one_used_longest_ago() {
    let mut shells = NamedShells::default();
    for index in 0..8 {
        let kept = shells.keep(&index.to_string(), ShellState::default());
        assert_eq!((kept.new, kept.replaced), (true, None));
    }
    let kept = shells.keep("0", ShellState::default());
    assert_eq!((kept.new, kept.replaced), (false, None));
    let kept = shells.keep("ninth", ShellState::default());
    assert_eq!((kept.new, kept.replaced), (true, Some("1".to_owned())));
}

#[test]
fn a_report_that_is_not_whole_is_none() {
    let whole = b"declare -x A=\"1\"\n\0/work\n\0export A=\"2\"\ndeclare -x OLDPWD\n\0end";
    let report = Report::parse(whole).expect("it is whole");
    assert_eq!(report.folder, PathBuf::from("/work"));
    assert_eq!(report.start["A"], "1");
    assert_eq!(report.end, [("A".to_owned(), "2".to_owned())].into());

    for cut in 0..whole.len() {
        assert_eq!(Report::parse(&whole[..cut]), None, "cut at {cut}");
    }
    for wrong in [
        &b"\0relative\n\0\0end"[..],
        b"\0/work\n\0\0end\0",
        b"\0/work\n\0echo hi\n\0end",
        b"\0/work\n\0declare -x A=\"1\0end",
        b"\0/work\n\0declare -x A=$'\\400'\n\0end",
    ] {
        assert_eq!(Report::parse(wrong), None);
    }
}

/// What each `bash` writes: macOS has 3.2, which quotes a newline as it is and an
/// array as one word.
#[test]
fn every_way_of_quoting_is_read() {
    let text = b"declare -x A=\"a\nb\\\"\\$\\`\\\\\"\ndeclare -x B=$'\\a\\b\\E\\f\\n\\r\\t\\v\\033\\1x\\'\\\\'\n\
        declare -ax C='([0]=\"1\" [1]=\"2\")'\ndeclare -ix D=5\ndeclare -x E=a\\ b\n";
    let read = exports(text).expect("it is read");
    assert_eq!(read["A"], "a\nb\"$`\\");
    assert_eq!(read["B"], "\u{7}\u{8}\u{1b}\u{c}\n\r\t\u{b}\u{1b}\u{1}x'\\");
    assert_eq!((read["D"].as_str(), read["E"].as_str()), ("5", "a b"));
    assert!(!read.contains_key("C"));
}
