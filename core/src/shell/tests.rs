use std::path::Path;

use async_trait::async_trait;
use servo_agent_plugin_sdk::ExecChild;

use super::*;
use crate::exec::LocalExecutor;

mod handover;

/// A shell that runs in `root` with only `PATH` inherited, so the machine
/// running the test cannot change what these assert.
fn shell(root: &Path) -> Shell {
    Shell::with_env(
        Arc::new(LocalExecutor::new()),
        ShellSettings::new(root),
        [(
            "PATH".to_owned(),
            std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_owned()),
        )],
    )
}

fn call(command: &str, timeout_s: u64) -> ShellCall<'_> {
    ShellCall {
        timeout_s: Some(timeout_s),
        ..ShellCall::new("call_test", command)
    }
}

#[test]
fn a_timeout_below_the_floor_is_one_second() {
    assert_eq!(applied_timeout(Some(0), 120, 3600), 1);
    assert_eq!(applied_timeout(None, 0, 3600), 1);
}

#[test]
fn a_timeout_above_the_ceiling_is_the_ceiling() {
    assert_eq!(applied_timeout(Some(99_999), 120, 3600), 3600);
}

#[test]
fn no_timeout_is_the_default() {
    assert_eq!(applied_timeout(None, 120, 3600), 120);
}

#[test]
fn a_default_above_the_ceiling_keeps_the_default() {
    assert_eq!(applied_timeout(None, 9000, 3600), 3600);
    assert_eq!(applied_timeout(None, 9000, 10_000), 9000);
}

#[test]
fn output_within_the_limits_is_untouched() {
    let view = view(b"one\ntwo\n", 1024, 400);
    assert_eq!(view.text(None, None), "one\ntwo\n");
    assert_eq!(view.truncation, None);
    assert!(!view.left_something_out());
}

#[test]
fn long_output_keeps_the_head_and_the_tail() {
    let text: String = (0..1000).map(|line| format!("line {line}\n")).collect();
    let view = view(text.as_bytes(), 16384, 400);
    let truncation = view
        .truncation
        .expect("1000 lines are over the 400 line limit");
    assert!(truncation.omitted_lines > 0);
    assert!(truncation.omitted_bytes > 0);
    assert_eq!(view.lines, 1000);
    let kept = view.text(None, None);
    assert!(kept.starts_with("line 0\n"), "the start is kept");
    assert!(kept.ends_with("line 999\n"), "the end is kept");
    assert!(kept.contains("lines /"), "the gap is marked");
    assert!(!kept.contains("full output"), "nothing was saved to name");
}

#[test]
fn a_saved_output_is_named_in_the_marker() {
    let text: String = (0..1000).map(|line| format!("line {line}\n")).collect();
    let view = view(text.as_bytes(), 16384, 400);
    let kept = view.text(Some("$SESSION/outputs/bash-1.txt"), None);
    assert!(
        kept.contains("omitted; full output: $SESSION/outputs/bash-1.txt]"),
        "{kept}"
    );
}

/// A test run colours its failures for a terminal, and the surface is one: the
/// sequences reach it whole, and the copy the model reads is stripped where the
/// result is built rather than here.
#[test]
fn a_coloured_line_is_kept_whole_for_the_surface() {
    let raw = "\u{1b}[32;1mok\u{1b}[0m one\n\u{1b}[1;31mFAILED\u{1b}[0m two\n";
    let view = view(raw.as_bytes(), 16384, 400);
    assert_eq!(view.text(None, None), raw);
    assert_eq!(
        servo_agent_plugin_sdk::without_escapes(&view.text(None, None)),
        "ok one\nFAILED two\n"
    );
    assert!(
        !view.left_something_out(),
        "nothing the model can use is gone"
    );
}

/// A NUL is junk whatever survives reading it, so a line of printable text with
/// one trailing NUL is text and not a binary file.
#[test]
fn one_junk_byte_in_a_line_of_text_is_not_binary() {
    let mut raw = "x".repeat(99).into_bytes();
    raw.push(0);
    let view = view(&raw, 16384, 400);
    assert!(!view.binary, "{:?}", view.text(None, None));
    assert!(view.text(None, None).contains("xxx"));
}

/// A line the command ended is a line, even when a colour sequence was all it
/// held: the count is what the command wrote.
#[test]
fn a_line_of_nothing_but_a_colour_is_still_a_line() {
    let view = view("\u{1b}[32;1m\u{1b}[0m\n".as_bytes(), 16384, 400);
    assert_eq!(view.lines, 1);
}

/// The count of what was left out is in lines of what the command wrote, so
/// cutting a coloured output cannot move the marker's numbers.
#[test]
fn a_cut_output_counts_the_lines_it_kept() {
    let mut text = String::new();
    for line in 0..1000 {
        text.push_str(&format!("\u{1b}[32;1mline {line}\u{1b}[0m\n"));
    }
    let view = view(text.as_bytes(), 16384, 400);
    let drawn = view.text(None, None);
    let model = servo_agent_plugin_sdk::without_escapes(&drawn);
    assert!(!model.contains('\u{1b}'), "{model:?}");
    let shown = view.head.lines().count() + view.tail.lines().count();
    let dropped = view
        .truncation
        .expect("1000 lines are over the 400 line limit");
    assert_eq!(shown + dropped.omitted_lines, 1000);
}

#[test]
fn one_enormous_line_is_cut_by_bytes() {
    let text = "x".repeat(64 * 1024);
    let view = view(text.as_bytes(), 16384, 400);
    assert!(view.truncation.is_some());
    assert!(view.text(None, None).len() < text.len());
}

#[test]
fn binary_output_is_reported_by_size() {
    let view = view(&[0u8; 64], 16384, 400);
    assert!(view.binary);
    assert_eq!(view.text(None, None), "[binary output, 64 bytes]");
    assert_eq!(view.truncation, None);
}

#[test]
fn binary_output_names_the_saved_file() {
    let view = view(&[0u8; 64], 16384, 400);
    assert_eq!(
        view.text(Some("$SESSION/outputs/bash-1.txt"), None),
        "[binary output, 64 bytes; full output: $SESSION/outputs/bash-1.txt]"
    );
}

#[test]
fn the_environment_is_stripped_and_augmented() {
    let env = command_env(
        [
            ("HOME".to_owned(), "/home/u".to_owned()),
            ("SERVO_TOKEN".to_owned(), "secret".to_owned()),
            ("TERM".to_owned(), "xterm".to_owned()),
        ],
        &servo_agent_plugin_sdk::default_env_allow(),
        &["HOME".to_owned()],
        &[("SERVO_SESSION_ID".to_owned(), "abc".to_owned())],
    );
    let env: BTreeMap<_, _> = env.into_iter().collect();
    assert!(
        !env.contains_key("HOME"),
        "a stripped variable never reaches the command"
    );
    assert!(
        !env.contains_key("SERVO_TOKEN"),
        "a variable outside the allowlist never reaches the command"
    );
    assert_eq!(env.get("TERM").map(String::as_str), Some("dumb"));
    assert_eq!(env.get("PAGER").map(String::as_str), Some("cat"));
    assert_eq!(env.get("GIT_PAGER").map(String::as_str), Some("cat"));
    assert_eq!(env.get("SERVO_SESSION_ID").map(String::as_str), Some("abc"));
}

/// Every command the bash tool spawns carries the marker the CLI reads. It is
/// injected after the strip list and wins over anything the caller inherited,
/// so neither configuration nor a stale outer shell can clear it.
#[test]
fn every_command_is_marked_as_running_under_the_bash_tool() {
    let root = std::env::temp_dir();
    let mut settings = ShellSettings::new(&root);
    settings.strip = vec![BASH_ENV.to_owned()];
    let shell = Shell::with_env(
        Arc::new(LocalExecutor::new()),
        settings,
        [
            (BASH_ENV.to_owned(), "0".to_owned()),
            ("HOME".to_owned(), "/home/u".to_owned()),
        ],
    );
    let env: BTreeMap<_, _> = shell.env.iter().cloned().collect();
    assert_eq!(
        env.get(BASH_ENV).map(String::as_str),
        Some("1"),
        "the bash-tool marker survives the strip and replaces an inherited value"
    );
    assert_eq!(env.get("HOME").map(String::as_str), Some("/home/u"));
}

/// Everything a tap was handed, in the order it was handed over.
#[derive(Default)]
struct Pieces(std::sync::Mutex<Vec<String>>);

impl Pieces {
    fn joined(&self) -> String {
        self.0.lock().expect("the piece list").concat()
    }

    fn count(&self) -> usize {
        self.0.lock().expect("the piece list").len()
    }
}

impl OutputTap for Pieces {
    fn output(&self, data: &str) {
        self.0.lock().expect("the piece list").push(data.to_owned());
    }
}

#[tokio::test]
async fn a_running_command_hands_its_output_over_as_it_arrives() {
    let root = std::env::temp_dir();
    let shell = Shell::with_env(
        Arc::new(LocalExecutor::new()),
        ShellSettings::new(&root),
        Vec::new(),
    );
    let pieces = Pieces::default();
    let outcome = shell
        .run_with(
            call("printf 'first\\n'; sleep 0.3; printf 'second\\n'", 30),
            &CancellationToken::new(),
            Some(&pieces),
        )
        .await
        .expect("the command runs");

    assert_eq!(outcome.output, "first\nsecond\n");
    assert_eq!(
        pieces.joined(),
        outcome.output,
        "every byte was handed over"
    );
    assert!(
        pieces.count() >= 2,
        "the two writes arrived as two pieces, not one: {:?}",
        pieces.joined()
    );
}

#[tokio::test]
async fn output_shown_while_running_is_cut_into_bounded_pieces() {
    let root = std::env::temp_dir();
    let mut settings = ShellSettings::new(&root);
    settings.inline_output_bytes = 8 * 1024 * 1024;
    settings.inline_output_lines = 1_000_000;
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
    let pieces = Pieces::default();
    let bytes = 512 * 1024;
    let outcome = shell
        .run_with(
            call(&format!("head -c {bytes} /dev/zero | tr '\\0' 'x'"), 30),
            &CancellationToken::new(),
            Some(&pieces),
        )
        .await
        .expect("the command runs");

    assert_eq!(pieces.joined(), outcome.output, "the pieces are the output");
    // One piece per 16 KiB is the ceiling the coalescer holds itself to, so a
    // 512 KiB command is a few dozen pieces rather than one per read.
    let ceiling = bytes / LIVE_BYTES + 4;
    assert!(
        pieces.count() <= ceiling,
        "{} pieces for {bytes} bytes, ceiling {ceiling}",
        pieces.count()
    );
}

#[tokio::test]
async fn output_written_while_a_command_is_stopping_arrives_before_the_stop_finishes() {
    let root = std::env::temp_dir();
    let mut settings = ShellSettings::new(&root);
    settings.grace = std::time::Duration::from_secs(4);
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
    // The trap writes and then keeps going, so its text can only come out
    // during the stop, and the call reports when the grace period runs out.
    // Read during the stop and the text arrives a budget later; read after it
    // and the text arrives when the call already has its answer.
    let pieces = Timed::default();
    pieces.started();
    let outcome = shell
        .run_with(
            call("trap 'printf bye; sleep 30' INT; printf hi; sleep 30", 1),
            &CancellationToken::new(),
            Some(&pieces),
        )
        .await
        .expect("the command runs");

    assert_eq!(outcome.stopped, Some(Stop::Timeout));
    assert_eq!(outcome.output, "hibye", "the trap wrote before it died");
    let bye = pieces.waited().expect("the trap's text was handed over");
    assert!(
        bye < std::time::Duration::from_millis(2500),
        "the trap's text waited for the stop to finish: {bye:?}"
    );
}

/// Hands every piece over and remembers how long the trap's text waited.
#[derive(Default)]
struct Timed {
    started: std::sync::Mutex<Option<std::time::Instant>>,
    bye: std::sync::Mutex<Option<std::time::Duration>>,
}

impl Timed {
    fn started(&self) {
        *self.started.lock().expect("the start") = Some(std::time::Instant::now());
    }

    fn waited(&self) -> Option<std::time::Duration> {
        *self.bye.lock().expect("the wait")
    }
}

impl OutputTap for Timed {
    fn output(&self, data: &str) {
        if !data.contains("bye") {
            return;
        }
        let started = *self.started.lock().expect("the start");
        *self.bye.lock().expect("the wait") = Some(started.expect("started first").elapsed());
    }
}

#[tokio::test]
async fn a_call_with_no_tap_still_runs() {
    let root = std::env::temp_dir();
    let shell = Shell::with_env(
        Arc::new(LocalExecutor::new()),
        ShellSettings::new(&root),
        Vec::new(),
    );
    let outcome = shell
        .run(call("printf 'quiet\\n'", 30), &CancellationToken::new())
        .await
        .expect("the command runs");
    assert_eq!(outcome.output, "quiet\n");
}

/// A character split across two reads is one character, not two replacement
/// marks: the half that arrived first waits for the half that finishes it.
#[test]
fn a_character_split_across_the_edge_survives_the_wait() {
    let bytes = "héllo".as_bytes();
    let mut pending = bytes[..2].to_vec();
    assert_eq!(take_text(&mut pending), "h", "the partial é is held back");
    assert_eq!(pending, &bytes[1..2]);
    pending.extend_from_slice(&bytes[2..]);
    assert_eq!(take_text(&mut pending), "éllo");
    assert!(pending.is_empty());
}

/// A byte that is definitely invalid says nothing about the bytes after it, so
/// a half-written character behind one still waits for the read that finishes
/// it instead of being drawn as two replacement marks.
#[test]
fn a_half_written_character_behind_an_invalid_byte_still_arrives() {
    let bytes = "hé".as_bytes();
    let mut pending = b"\xffh".to_vec();
    pending.extend_from_slice(&bytes[1..2]);
    let text = take_text(&mut pending);
    assert!(text.starts_with('\u{fffd}'), "{text}");
    assert!(text.ends_with('h'), "{text}");
    assert_eq!(pending, &bytes[1..2], "the half-written é is held back");
    pending.extend_from_slice(&bytes[2..]);
    assert_eq!(take_text(&mut pending), "é");
}

/// Bytes that never become a character are replaced rather than ignored, and
/// the tail of the command is still handed over.
#[test]
fn invalid_bytes_are_replaced_and_nothing_is_left_behind() {
    let mut pending = b"ok\xff".to_vec();
    let text = take_text(&mut pending);
    assert!(text.starts_with("ok"), "{text}");
    assert!(text.contains('\u{fffd}'), "{text}");
    assert!(pending.is_empty(), "nothing valid-looking is left to hold");
}

#[tokio::test]
async fn a_finished_call_leaves_no_record_of_its_process_group() {
    let root = std::env::temp_dir();
    let records = tempfile::tempdir().expect("a temporary directory");
    let mut settings = ShellSettings::new(&root);
    settings.guard_dir = Some(records.path().to_path_buf());
    let shell = Shell::with_env(
        Arc::new(LocalExecutor::new()),
        settings.clone(),
        crate::env::vars(),
    );
    shell
        .run(call("exit 0", 30), &CancellationToken::new())
        .await
        .expect("the command runs");
    assert_eq!(
        std::fs::read_dir(records.path())
            .expect("the record directory")
            .count(),
        0,
        "a record is deleted when the call ends"
    );
    assert!(shell.reconcile().reaped.is_empty(), "nothing to reconcile");
}

#[tokio::test]
async fn a_call_that_saves_its_output_still_leaves_no_record() {
    let root = std::env::temp_dir();
    let records = tempfile::tempdir().expect("a temporary directory");
    let outputs = scratch("guarded-spill");
    let mut settings = ShellSettings::new(&root);
    settings.guard_dir = Some(records.path().to_path_buf());
    settings.outputs_dir = Some(outputs.clone());
    settings.inline_output_lines = 2;

    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
    let outcome = shell
        .run(call("printf 'a\\nb\\nc\\n'", 30), &CancellationToken::new())
        .await
        .expect("the command runs");

    assert!(outcome.output_path.is_some(), "the output was spilled");
    assert_eq!(
        std::fs::read_dir(records.path())
            .expect("the record directory")
            .count(),
        0,
        "the record is deleted after the output is saved"
    );
    std::fs::remove_dir_all(&outputs).ok();
}

#[tokio::test]
async fn reconciling_without_records_reports_nothing() {
    let root = std::env::temp_dir();
    let mut settings = ShellSettings::new(&root);
    settings.guard_dir = Some(root.join("definitely/not/here"));
    let shell = Shell::with_env(
        Arc::new(LocalExecutor::new()),
        settings.clone(),
        crate::env::vars(),
    );
    let reconciled = shell.reconcile();
    assert!(reconciled.reaped.is_empty());
    assert!(
        reconciled.failed.is_empty(),
        "a directory that was never made is not a failure: {:?}",
        reconciled.failed
    );
}

#[test]
fn each_verdict_is_handed_over_before_the_next_record_is_touched() {
    let root = std::env::temp_dir();
    let records = tempfile::tempdir().expect("a temporary directory");
    let mut settings = ShellSettings::new(&root);
    settings.guard_dir = Some(records.path().to_path_buf());
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
    for name in ["one.guard", "two.guard"] {
        // A record another executor wrote whose group is already gone: it is
        // settled as `Gone`, which is the only verdict needed to see when the
        // sink runs.
        std::fs::write(
            records.path().join(name),
            b"other\t999999999\t1700000000000\n",
        )
        .expect("write");
    }

    let mut left = Vec::new();
    let found = shell.reconcile_with(|_, _| {
        left.push(
            std::fs::read_dir(records.path())
                .expect("the record directory")
                .count(),
        );
        ControlFlow::Continue(())
    });

    assert_eq!(found.reaped, [Reaped::Gone, Reaped::Gone]);
    assert_eq!(
        left,
        [1, 0],
        "a verdict arrives while the other record is still there"
    );
}

/// A caller that cannot make one verdict durable stops the pass: settling
/// the rest would delete their records with nowhere to put the outcomes. The
/// record the pass never reached is still on disk, so the next resume can
/// settle it.
#[test]
fn a_verdict_that_is_not_kept_stops_the_pass() {
    let root = std::env::temp_dir();
    let records = tempfile::tempdir().expect("a temporary directory");
    let mut settings = ShellSettings::new(&root);
    settings.guard_dir = Some(records.path().to_path_buf());
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
    for name in ["one.guard", "two.guard"] {
        std::fs::write(records.path().join(name), b"other\t4242\t1700000000000\n").expect("write");
    }

    let mut settled = Vec::new();
    let found = shell.reconcile_with(|record, reaped| {
        settled.push((
            record
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .map(str::to_owned),
            reaped.clone(),
        ));
        ControlFlow::Break(())
    });

    assert_eq!(found.reaped.len(), 1, "the pass stops at the first verdict");
    assert_eq!(settled.len(), 1, "only the verdict it reached was kept");
    let left: Vec<String> = std::fs::read_dir(records.path())
        .expect("the record directory")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(
        left.len(),
        1,
        "the record the pass never reached is still there: {left:?}"
    );
    assert_ne!(
        Some(&left[0]),
        settled[0].0.as_ref(),
        "the record left behind is the one that was not settled: {left:?}"
    );
}

#[test]
fn the_sink_is_told_which_record_each_verdict_settled() {
    let root = std::env::temp_dir();
    let records = tempfile::tempdir().expect("a temporary directory");
    let mut settings = ShellSettings::new(&root);
    settings.guard_dir = Some(records.path().to_path_buf());
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
    for name in ["one.guard", "two.guard"] {
        // A record another executor wrote whose group is already gone settles
        // as `Gone`, which names no process: the file name is all a caller can
        // match it against later.
        std::fs::write(
            records.path().join(name),
            b"other\t999999999\t1700000000000\n",
        )
        .expect("write");
    }

    let mut settled = Vec::new();
    shell.reconcile_with(|record, reaped| {
        settled.push((
            record
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .map(str::to_owned),
            reaped.clone(),
        ));
        ControlFlow::Continue(())
    });
    settled.sort_by(|one, two| one.0.cmp(&two.0));

    assert_eq!(
        settled,
        [
            (Some("one.guard".to_owned()), Reaped::Gone),
            (Some("two.guard".to_owned()), Reaped::Gone),
        ],
        "each verdict arrives with the guard file it settled"
    );
}

/// A child that records the path it was handed, so a test can see what the
/// shell reserved before any executor wrote it.
struct StubChild {
    fails: bool,
    paths: Arc<std::sync::Mutex<Vec<PathBuf>>>,
}

#[async_trait]
impl ExecChild for StubChild {
    fn stdin(&mut self) -> Option<Box<dyn tokio::io::AsyncWrite + Send + Unpin>> {
        None
    }

    fn output(&mut self) -> Box<dyn AsyncRead + Send + Unpin> {
        Box::new(tokio::io::empty())
    }

    fn signal_group(&self, _: Signal) -> servo_agent_plugin_sdk::Result<()> {
        Ok(())
    }

    fn guard(&self, path: &Path) -> servo_agent_plugin_sdk::Result<()> {
        if self.fails {
            return Err(Error::Process("the record cannot be written".to_owned()));
        }
        self.paths
            .lock()
            .expect("the paths")
            .push(path.to_path_buf());
        Ok(())
    }

    async fn wait(&mut self) -> servo_agent_plugin_sdk::Result<ExitStatus> {
        Ok(ExitStatus::new(Some(0), None))
    }
}

fn stub(fails: bool) -> (StubChild, Arc<std::sync::Mutex<Vec<PathBuf>>>) {
    let paths = Arc::new(std::sync::Mutex::new(Vec::new()));
    (
        StubChild {
            fails,
            paths: Arc::clone(&paths),
        },
        paths,
    )
}

/// Notes the order its two steps are asked in.
struct Ordered {
    steps: Arc<std::sync::Mutex<Vec<&'static str>>>,
}

impl Executor for Ordered {
    fn id(&self) -> &str {
        "ordered"
    }

    fn info(&self) -> servo_agent_plugin_sdk::ExecutorInfo {
        servo_agent_plugin_sdk::ExecutorInfo::new(false, "ordered")
    }

    fn prepare(&self) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            tokio::task::yield_now().await;
            self.steps.lock().expect("steps").push("prepare");
        })
    }

    fn spawn(&self, spec: SpawnSpec) -> servo_agent_plugin_sdk::Result<Box<dyn ExecChild>> {
        self.steps.lock().expect("steps").push("spawn");
        LocalExecutor::new().spawn(spec)
    }
}

#[tokio::test]
async fn an_executor_is_prepared_before_each_spawn() {
    let steps = Arc::new(std::sync::Mutex::new(Vec::new()));
    let shell = Shell::with_env(
        Arc::new(Ordered {
            steps: Arc::clone(&steps),
        }),
        ShellSettings::new(std::env::temp_dir()),
        [("PATH".to_owned(), "/usr/bin:/bin".to_owned())],
    );

    for _ in 0..2 {
        shell
            .run(call("true", 30), &CancellationToken::new())
            .await
            .expect("it runs");
    }

    assert_eq!(
        *steps.lock().expect("steps"),
        ["prepare", "spawn"].repeat(2)
    );
}

#[tokio::test]
async fn a_record_name_another_record_holds_is_never_reused() {
    let records = tempfile::tempdir().expect("a temporary directory");

    // A record a killed servo left behind, on the ordinal this process would
    // otherwise reach first. Its pid is this process's, which is the collision.
    let existing = records
        .path()
        .join(format!("{}-0.guard", std::process::id()));
    let original = b"none\t4242\t1700000000000\n";
    std::fs::write(&existing, original).expect("the earlier record");

    let (child, paths) = stub(false);
    let mut supervisor = Supervisor::start(Box::new(child), Some(records.path()))
        .await
        .expect("a record path");
    let reserved = paths
        .lock()
        .expect("the paths")
        .first()
        .cloned()
        .expect("the guard was written");

    assert_ne!(reserved, existing, "the taken name is skipped");
    assert_eq!(
        std::fs::read(&existing).expect("the earlier record survives"),
        original,
        "the older, possibly live group keeps its only record"
    );
    assert!(
        reserved.exists(),
        "the name is reserved before the executor is handed it"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&reserved)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "a record names a process group");
    }
    supervisor.disarm();
    assert!(!reserved.exists());
}

#[tokio::test]
async fn a_reserved_name_the_executor_cannot_fill_is_released() {
    let records = tempfile::tempdir().expect("a temporary directory");
    let (child, _) = stub(true);
    let error = unrecorded(
        Supervisor::start(Box::new(child), Some(records.path()))
            .await
            .expect_err("an unrecorded command is not a success"),
    );

    assert!(
        matches!(error, ShellError::NoProcessRecord { .. }),
        "{error:?}"
    );
    assert_eq!(
        std::fs::read_dir(records.path())
            .expect("the record directory")
            .count(),
        0,
        "an empty reservation names no group and is not left behind"
    );
}

#[tokio::test]
async fn a_guard_directory_that_cannot_be_read_is_reported() {
    let root = std::env::temp_dir();
    let records = tempfile::tempdir().expect("a temporary directory");
    // A regular file where the record directory should be. The pass cannot
    // tell whether anything is running, so it says so instead of reporting
    // an idle session.
    let blocker = records.path().join("not-a-directory");
    std::fs::write(&blocker, b"in the way").expect("the blocker is written");
    let mut settings = ShellSettings::new(&root);
    settings.guard_dir = Some(blocker.clone());
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());

    let reconciled = shell.reconcile();
    assert!(reconciled.reaped.is_empty());
    assert_eq!(reconciled.failed.len(), 1, "{:?}", reconciled.failed);
    assert!(
        reconciled.failed[0].contains("not-a-directory"),
        "the failed record is named: {}",
        reconciled.failed[0]
    );
}

#[tokio::test]
async fn a_command_whose_record_cannot_be_written_is_stopped_and_says_so() {
    let root = std::env::temp_dir();
    let dir = tempfile::tempdir().expect("a temporary directory");
    let blocker = dir.path().join("blocked");
    std::fs::write(&blocker, b"in the way").expect("the blocker is written");
    let marker = dir.path().join("ran");
    let mut settings = ShellSettings::new(&root);
    settings.guard_dir = Some(blocker.join("run"));
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());

    let error = shell
        .run(
            call(&format!("sleep 0.5; touch {}", marker.display()), 30),
            &CancellationToken::new(),
        )
        .await
        .expect_err("a command with no record does not run");

    assert!(
        matches!(error, ShellError::NoProcessRecord { .. }),
        "{error:?}"
    );
    // The child is spawned before there is anywhere to record it, so the call
    // may not claim it never started: a model told that would run it again.
    let message = error.to_string();
    assert!(message.contains("was launched"), "{message}");
    assert!(message.contains("then stopped"), "{message}");
    assert!(
        message.contains("may already have had effects"),
        "{message}"
    );
    assert!(!message.contains("was not started"), "{message}");
    assert!(message.contains("process record"), "{message}");
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert!(
        !marker.exists(),
        "the child was stopped rather than left running unrecorded"
    );
}

#[tokio::test]
async fn a_command_runs_in_the_workspace_root() {
    let root = std::env::temp_dir();
    let outcome = shell(&root)
        .run(call("pwd", 30), &CancellationToken::new())
        .await
        .expect("a command in an existing directory runs");
    assert!(outcome.status.success());
    assert_eq!(outcome.cwd, root);
    assert_eq!(outcome.stopped, None);
    assert!(
        outcome.header().starts_with("exit=0 "),
        "{}",
        outcome.header()
    );
}

#[tokio::test]
async fn a_granted_run_leaves_nothing_running_behind_it() {
    let records = tempfile::tempdir().expect("a temporary directory");
    let survivor = records.path().join("survived");
    let command = format!(
        "(sleep 0.3; touch {}) >/dev/null 2>&1 & exit 0",
        survivor.display()
    );
    for (grant, expected) in [(None, true), (Some(Grant::Unsandboxed), false)] {
        std::fs::remove_file(&survivor).ok();
        shell(records.path())
            .run(
                ShellCall {
                    grant: grant.as_ref(),
                    ..call(&command, 30)
                },
                &CancellationToken::new(),
            )
            .await
            .expect("the command ran");
        if expected {
            // The command's own background sleep gives the survivor time to
            // run; wait for the result instead of betting on a fixed delay.
            let deadline = Instant::now() + Duration::from_secs(5);
            while !survivor.exists() {
                assert!(
                    Instant::now() < deadline,
                    "the grant did not leave the child's background command alone"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        } else {
            // Proving a process was killed needs a window past when it would
            // have touched the file.
            tokio::time::sleep(Duration::from_millis(700)).await;
            assert!(
                !survivor.exists(),
                "a grant run was stopped before its background child finished"
            );
        }
    }
}

#[tokio::test]
async fn a_missing_dir_runs_nothing() {
    let root = std::env::temp_dir();
    let error = shell(&root)
        .run(
            ShellCall {
                dir: Some("definitely/not/here"),
                ..ShellCall::new("call_missing", "exit 7")
            },
            &CancellationToken::new(),
        )
        .await
        .expect_err("a directory that does not exist is refused");
    assert!(matches!(error, ShellError::NoSuchDirectory(_)));
}

/// Each command without a named shell is a process of its own, so neither a `cd` nor
/// the `dir` of one call is where the next one starts.
#[tokio::test]
async fn a_change_of_directory_ends_with_its_command() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let root = root.path().canonicalize().expect("a canonical root");
    let sub = root.join("sub");
    std::fs::create_dir(&sub).expect("a subdirectory");
    let shell = shell(&root);
    let mut printed = Vec::new();
    for (command, dir) in [
        ("cd sub && pwd", None),
        ("pwd", None),
        ("pwd", Some("sub")),
        ("pwd", None),
    ] {
        let call = ShellCall {
            dir,
            ..call(command, 30)
        };
        let outcome = shell
            .run(call, &CancellationToken::new())
            .await
            .expect("the command runs");
        printed.push(std::path::PathBuf::from(outcome.output.trim_end()));
    }
    assert_eq!(printed, [sub.clone(), root.clone(), sub, root]);
}

/// Nobody is there to type, so a command that reads its input is told at once that
/// there is none instead of waiting for its timeout.
#[tokio::test]
async fn a_command_that_waits_for_input_gets_its_end_at_once() {
    let root = std::env::temp_dir();
    let outcome = shell(&root)
        .run(
            call("cat; read -r line || echo no line", 30),
            &CancellationToken::new(),
        )
        .await
        .expect("the command runs");
    assert_eq!(outcome.stopped, None, "it did not wait for its timeout");
    assert_eq!(outcome.output, "no line\n");
}

#[tokio::test]
async fn a_tilde_dir_expands_to_the_home_directory() {
    let root = std::env::temp_dir();
    let home = std::env::temp_dir();
    let mut settings = ShellSettings::new(&root);
    settings.home = Some(home.clone());
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
    let outcome = shell
        .run(
            ShellCall {
                dir: Some("~"),
                timeout_s: Some(30),
                ..ShellCall::new("call_home", "pwd")
            },
            &CancellationToken::new(),
        )
        .await
        .expect("the home directory exists");
    assert_eq!(outcome.cwd, home);
}

#[tokio::test]
async fn a_command_that_outlives_its_timeout_is_killed() {
    let root = std::env::temp_dir();
    let mut settings = ShellSettings::new(&root);
    settings.grace = Duration::from_millis(200);
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
    let outcome = shell
        .run(call("sleep 30", 1), &CancellationToken::new())
        .await
        .expect("a timed out command still reports");
    assert_eq!(outcome.stopped, Some(Stop::Timeout));
    assert!(
        outcome.header().contains(" timeout "),
        "{}",
        outcome.header()
    );
    assert!(!outcome.status.success());
}

/// The shell that waits for a child exits on the interrupt, which the child ignores. The
/// call still leaves nothing running.
#[tokio::test]
async fn a_timeout_kills_what_the_command_started() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let mut settings = ShellSettings::new(dir.path());
    settings.grace = Duration::from_millis(200);
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
    let stubborn =
        "bash -c 'trap \"\" INT; while :; do echo beat >> beats; sleep 0.05; done' & wait";
    let outcome = shell
        .run(call(stubborn, 1), &CancellationToken::new())
        .await
        .expect("a timed out command still reports");
    assert_eq!(outcome.stopped, Some(Stop::Timeout));

    let beats = || std::fs::read(dir.path().join("beats")).map_or(0, |beats| beats.len());
    let written = beats();
    assert!(written > 0, "the child was at work");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(beats(), written, "the child went on after the call ended");
}

#[tokio::test]
async fn a_backgrounded_child_does_not_hold_the_call_open() {
    let root = std::env::temp_dir();
    let outcome = shell(&root)
        .run(
            call("sleep 30 & echo started", 30),
            &CancellationToken::new(),
        )
        .await
        .expect("a backgrounded child is the caller's problem, not the call's");
    assert!(outcome.status.success());
    assert!(outcome.output.contains("started"), "{}", outcome.output);
    // A call that waited for the looped child is stopped by nextest's slow
    // timeout instead of being compared against a wall-clock bound.
}

#[tokio::test]
async fn cancelling_stops_the_command() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let marker = dir.path().join("started");
    let mut settings = ShellSettings::new(dir.path());
    settings.grace = Duration::from_millis(200);
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let waiter_marker = marker.clone();
    let canceller = tokio::spawn(async move {
        while !waiter_marker.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        token.cancel();
    });
    // A shell owns no state, so it can be borrowed across the await.
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
    let command = format!("touch {}; sleep 30", marker.display());
    let outcome = shell
        .run(call(&command, 30), &cancel)
        .await
        .expect("a cancelled command still reports");
    canceller.await.expect("the canceller finishes");
    assert_eq!(outcome.stopped, Some(Stop::Cancelled));
}

/// A shell that saves whatever it leaves out into `outputs`.
fn saving_shell(root: &Path, outputs: &Path) -> Shell {
    let mut settings = ShellSettings::new(root);
    settings.outputs_dir = Some(outputs.to_owned());
    settings.inline_output_lines = 20;
    Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new())
}

/// A directory inside the temp dir, unique to this test process.
///
/// Any leftover from an earlier run is removed first, so a test that expects
/// the first spill to take the unsuffixed name does not see yesterday's file.
fn scratch(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("servo-outputs-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&path).ok();
    path
}

#[tokio::test]
async fn a_saved_binary_output_without_a_secret_is_unchanged_under_a_redactor() {
    struct Masks;
    impl servo_agent_plugin_sdk::Redactor for Masks {
        fn id(&self) -> &str {
            "masks"
        }
        fn redact(&self, text: &str, _: &[String]) -> servo_agent_plugin_sdk::Redaction {
            servo_agent_plugin_sdk::Redaction::new(
                text.replace("hunter2", "[redacted]"),
                text.matches("hunter2").count(),
            )
        }
    }

    let dir = tempfile::tempdir().expect("a temporary directory");
    let outputs = dir.path().join("outputs");
    let shell = saving_shell(dir.path(), &outputs);
    let boundary = crate::plugins::RedactionBoundary::new(Some(Arc::new(Masks)), None);
    let pass = boundary.pass();
    let outcome = shell
        .run_with_redaction(
            call("for i in $(seq 1 30); do printf '\\377\\376\\n'; done", 30),
            &CancellationToken::new(),
            None,
            pass.as_ref(),
        )
        .await
        .expect("the command runs");
    let path = outcome.output_path.expect("the output spilled");
    let saved = std::fs::read(path).expect("the spilled output is readable");
    assert_eq!(saved, b"\xff\xfe\n".repeat(30));
}

#[tokio::test]
async fn a_saved_output_is_owner_only() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().expect("a temporary directory");
    let path = create_new_file(dir.path(), SPILL_STEM, b"secret")
        .await
        .expect("the output is saved");
    let mode = std::fs::metadata(&path)
        .expect("the saved output")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(
        mode, 0o600,
        "another user must not be able to read a command's output"
    );
}

#[tokio::test]
async fn a_long_command_saves_the_whole_output() {
    let root = std::env::temp_dir();
    let outputs = scratch("long");
    let outcome = saving_shell(&root, &outputs)
        .run(
            call("for i in $(seq 1 100); do echo line $i; done", 30),
            &CancellationToken::new(),
        )
        .await
        .expect("a long output still runs");
    let path = outcome
        .output_path
        .clone()
        .expect("100 lines are over the 20 line limit");
    assert_eq!(path, outputs.join("bash-1.txt"));
    let saved = std::fs::read_to_string(&path).expect("the whole output is on disk");
    assert!(saved.contains("line 1\n") && saved.contains("line 100\n"));
    assert_eq!(outcome.output_lines, 100);
    assert!(
        outcome
            .output
            .contains(&format!("full output: {}", path.display())),
        "{}",
        outcome.output
    );
    std::fs::remove_dir_all(&outputs).ok();
}

#[tokio::test]
async fn a_short_command_saves_nothing() {
    let root = std::env::temp_dir();
    let outputs = scratch("short");
    let outcome = saving_shell(&root, &outputs)
        .run(call("echo hi", 30), &CancellationToken::new())
        .await
        .expect("a short output runs");
    assert_eq!(outcome.output_path, None);
    assert_eq!(outcome.output, "hi\n");
    assert_eq!(outcome.output_bytes, 3);
    assert_eq!(outcome.output_lines, 1);
    assert!(!outputs.exists(), "nothing was written");
}

#[tokio::test]
async fn a_binary_output_is_saved_and_named() {
    let root = std::env::temp_dir();
    let outputs = scratch("binary");
    let outcome = saving_shell(&root, &outputs)
        .run(call("head -c 64 /dev/zero", 30), &CancellationToken::new())
        .await
        .expect("a binary output runs");
    assert!(outcome.binary);
    let path = outcome.output_path.clone().expect("the bytes are saved");
    assert_eq!(
        std::fs::read(&path).expect("the bytes are on disk"),
        [0u8; 64]
    );
    assert!(
        outcome.output.contains(&format!(
            "[binary output, 64 bytes; full output: {}",
            path.display()
        )),
        "{}",
        outcome.output
    );
    std::fs::remove_dir_all(&outputs).ok();
}

#[tokio::test]
async fn an_output_is_named_by_sequence_not_by_the_call_id() {
    let root = std::env::temp_dir();
    let outputs = scratch("escape");
    let mut settings = ShellSettings::new(&root);
    settings.outputs_dir = Some(outputs.clone());
    // One byte inline, so any output at all is saved.
    settings.inline_output_bytes = 1;
    settings.inline_output_lines = 1;
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
    let outcome = shell
        .run(
            ShellCall {
                timeout_s: Some(30),
                ..ShellCall::new("../../escaped", "echo hi")
            },
            &CancellationToken::new(),
        )
        .await
        .expect("the call runs");
    let path = outcome.output_path.expect("the output was saved");
    assert_eq!(path, outputs.join("bash-1.txt"));
    assert_eq!(
        path.parent(),
        Some(outputs.as_path()),
        "the file stayed inside the directory it was named for"
    );
    std::fs::remove_dir_all(&outputs).ok();
}

#[tokio::test]
async fn a_spill_number_continues_past_what_is_already_there() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    // The number is read from the names that are there, so a resumed session
    // keeps counting instead of writing over the file it already pointed at.
    std::fs::write(dir.path().join("bash-7.txt"), b"seven").expect("the seed file");
    std::fs::write(dir.path().join("notes.txt"), b"not a spill").expect("the decoy file");
    std::fs::write(dir.path().join("bash-x.txt"), b"not a number").expect("the decoy file");

    let path = create_new_file(dir.path(), SPILL_STEM, b"eight")
        .await
        .expect("the output is saved");
    assert_eq!(path, dir.path().join("bash-8.txt"));
    assert_eq!(
        std::fs::read(dir.path().join("bash-7.txt")).expect("the seed survived"),
        b"seven",
        "an earlier result's file was not replaced"
    );
}

#[tokio::test]
async fn two_spills_keep_their_own_files() {
    let root = std::env::temp_dir();
    let outputs = scratch("collide");
    let shell = saving_shell(&root, &outputs);
    // Each command writes a line of its own, so a file that was overwritten is
    // visible in its content.
    let first_call = ShellCall {
        timeout_s: Some(30),
        ..ShellCall::new(
            "call/a",
            "echo first; for i in $(seq 1 100); do echo line $i; done",
        )
    };
    let second_call = ShellCall {
        timeout_s: Some(30),
        ..ShellCall::new(
            "call_a",
            "echo second; for i in $(seq 1 100); do echo line $i; done",
        )
    };

    let first = shell
        .run(first_call, &CancellationToken::new())
        .await
        .expect("the first spill runs");
    let first_path = first.output_path.clone().expect("100 lines are saved");
    let second = shell
        .run(second_call, &CancellationToken::new())
        .await
        .expect("the second spill runs");
    let second_path = second.output_path.clone().expect("100 lines are saved");

    assert_ne!(
        first_path, second_path,
        "two call ids must not share one file"
    );
    assert_eq!(first_path, outputs.join("bash-1.txt"));
    assert_eq!(second_path, outputs.join("bash-2.txt"));
    let first_saved = std::fs::read_to_string(&first_path).expect("the first file is there");
    assert!(
        first_saved.starts_with("first\n"),
        "the first result's file was replaced: {first_saved}"
    );
    let second_saved = std::fs::read_to_string(&second_path).expect("the second file is there");
    assert!(second_saved.starts_with("second\n"), "{second_saved}");
    std::fs::remove_dir_all(&outputs).ok();
}

#[tokio::test]
async fn two_spills_of_one_call_keep_both_files() {
    let root = std::env::temp_dir();
    let outputs = scratch("reuse");
    let shell = saving_shell(&root, &outputs);
    let command = "for i in $(seq 1 100); do echo line $i; done";

    let first = shell
        .run(call(command, 30), &CancellationToken::new())
        .await
        .expect("the first spill runs");
    let first_path = first.output_path.clone().expect("100 lines are saved");
    let saved = std::fs::read_to_string(&first_path).expect("the first file is there");
    let second = shell
        .run(call(command, 30), &CancellationToken::new())
        .await
        .expect("the second spill runs");
    let second_path = second.output_path.clone().expect("100 lines are saved");

    assert_eq!(first_path, outputs.join("bash-1.txt"));
    assert_eq!(second_path, outputs.join("bash-2.txt"));
    assert_eq!(
        std::fs::read_to_string(&first_path).expect("the first file survived"),
        saved,
        "the second spill did not overwrite the first result's file"
    );
    std::fs::remove_dir_all(&outputs).ok();
}

#[tokio::test]
async fn the_session_directory_is_the_session_variable() {
    let root = std::env::temp_dir();
    let session = scratch("session-env");
    let mut settings = ShellSettings::new(&root);
    settings.session_dir = Some(session.clone());
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());

    let outcome = shell
        .run(
            call(r#"printf '%s' "$SESSION""#, 30),
            &CancellationToken::new(),
        )
        .await
        .expect("the command runs");

    assert_eq!(outcome.output, session.display().to_string());
    std::fs::remove_dir_all(&session).ok();
}

/// A spilled result names its file through `$SESSION`, and that name is a
/// command: the next call expands it and reads what this one left out.
#[tokio::test]
async fn a_spilled_output_is_named_through_the_session() {
    let root = std::env::temp_dir();
    let session = scratch("session-name");
    let mut settings = ShellSettings::new(&root);
    settings.session_dir = Some(session.clone());
    settings.outputs_dir = Some(session.join("outputs"));
    settings.inline_output_lines = 20;
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());

    let outcome = shell
        .run(
            call("for i in $(seq 1 100); do echo line $i; done", 30),
            &CancellationToken::new(),
        )
        .await
        .expect("the call runs");

    let path = outcome.output_path.clone().expect("100 lines are saved");
    assert_eq!(
        path,
        session.join("outputs/bash-1.txt"),
        "the file is inside the session"
    );
    assert!(
        outcome
            .output
            .contains("; full output: $SESSION/outputs/bash-1.txt]"),
        "{}",
        outcome.output
    );
    assert!(
        !outcome.output.contains(&session.display().to_string()),
        "the result names no absolute path: {}",
        outcome.output
    );

    let read_back = shell
        .run(
            call(r#"tail -1 "$SESSION/outputs/bash-1.txt""#, 30),
            &CancellationToken::new(),
        )
        .await
        .expect("the marker works as a command");
    assert_eq!(read_back.output, "line 100\n");
    std::fs::remove_dir_all(&session).ok();
}

/// A file the session does not own has nothing shorter to be called, so the
/// result says where it is.
#[tokio::test]
async fn a_spill_outside_the_session_is_named_by_its_path() {
    let root = std::env::temp_dir();
    let session = scratch("session-elsewhere");
    let outputs = scratch("outside").join("outputs");
    let mut settings = ShellSettings::new(&root);
    settings.session_dir = Some(session.clone());
    settings.outputs_dir = Some(outputs.clone());
    settings.inline_output_lines = 20;
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());

    let outcome = shell
        .run(
            call("for i in $(seq 1 100); do echo line $i; done", 30),
            &CancellationToken::new(),
        )
        .await
        .expect("the call runs");

    let path = outputs.join("bash-1.txt");
    assert_eq!(outcome.output_path, Some(path.clone()));
    assert!(
        outcome
            .output
            .contains(&format!("; full output: {}]", path.display())),
        "{}",
        outcome.output
    );
    std::fs::remove_dir_all(&session).ok();
    std::fs::remove_dir_all(outputs.parent().expect("the scratch root")).ok();
}

#[tokio::test]
async fn a_spill_that_cannot_be_written_is_reported() {
    let root = std::env::temp_dir();
    let outputs = scratch("unwritable");
    // A regular file where the outputs directory should be: the spill cannot
    // even create its directory, and the command itself still succeeds.
    std::fs::create_dir_all(&outputs).expect("the scratch directory is made");
    let blocker = outputs.join("blocked");
    std::fs::write(&blocker, b"not a directory").expect("the blocker is written");
    let mut settings = ShellSettings::new(&root);
    settings.outputs_dir = Some(blocker.join("outputs"));
    settings.inline_output_lines = 20;
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());

    let outcome = shell
        .run(
            call("for i in $(seq 1 100); do echo line $i; done", 30),
            &CancellationToken::new(),
        )
        .await
        .expect("a failed spill is not a failed call");

    assert!(outcome.status.success(), "the command still exits zero");
    assert_eq!(outcome.output_path, None);
    let warning = outcome
        .output_warning
        .as_deref()
        .expect("the storage failure is reported");
    assert!(
        warning.starts_with("full output could not be saved:"),
        "{warning}"
    );
    assert!(
        outcome.output.contains(&format!("; {warning}]")),
        "{}",
        outcome.output
    );
    assert!(outcome.output.contains("line 100"), "{}", outcome.output);
    std::fs::remove_dir_all(&outputs).ok();
}

#[tokio::test]
async fn a_spill_past_its_cap_warns_names_the_file_and_drains_the_command() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let outputs = dir.path().join("outputs");
    let mut settings = ShellSettings::new(dir.path());
    settings.outputs_dir = Some(outputs.clone());
    settings.inline_output_lines = 2;
    settings.max_output_bytes = 100;
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());

    let outcome = shell
        .run(call("seq 1 100000", 30), &CancellationToken::new())
        .await
        .expect("the command runs");

    assert!(outcome.status.success(), "output flows past the cap");
    assert_eq!(outcome.output_lines, 100_000);
    assert!(outcome.output_bytes > 100);
    let path = outcome.output_path.expect("the output spilled");
    let saved = std::fs::metadata(&path).expect("the spill exists");
    assert_eq!(saved.len(), 100, "the saved output stops at the cap");
    let warning = outcome
        .output_warning
        .as_deref()
        .expect("the cap is reported");
    assert_eq!(warning, "full output save capped at 100 bytes");
    assert!(
        outcome
            .output
            .contains(&format!("; full output: {}; {warning}]", path.display())),
        "{}",
        outcome.output
    );
}

#[tokio::test]
async fn a_redacted_spill_past_its_cap_stays_capped_redacted_and_clean() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let outputs = dir.path().join("outputs");
    let mut settings = ShellSettings::new(dir.path());
    settings.outputs_dir = Some(outputs.clone());
    settings.inline_output_lines = 1;
    settings.max_output_bytes = 120;
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
    let boundary = crate::plugins::RedactionBoundary::new(
        Some(Arc::new(
            servo_agent_plugin_sdk::redaction::PatternRedactor::new(),
        )),
        None,
    );
    let pass = boundary.pass();

    let outcome = shell
        .run_with_redaction(
            call(
                "for i in $(seq 1 5000); do echo token: sk-abcdefghijklmnopqrstuvwxyz$i; done",
                30,
            ),
            &CancellationToken::new(),
            None,
            pass.as_ref(),
        )
        .await
        .expect("the command runs");

    assert!(outcome.status.success());
    assert_eq!(outcome.output_lines, 5000);
    let path = outcome.output_path.expect("the output spilled");
    assert_eq!(
        std::fs::metadata(&path).expect("the spill exists").len(),
        120
    );
    let saved = std::fs::read_to_string(&path).expect("the spill reads");
    assert!(!saved.contains("sk-abcdefghijklmnopqrstuvwxyz"), "{saved}");
    assert!(saved.contains("[redacted]"), "{saved}");
    assert_eq!(
        outcome.output_warning.as_deref(),
        Some("full output save capped at 120 bytes")
    );
    let entries: Vec<_> = std::fs::read_dir(&outputs)
        .expect("the outputs directory reads")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(entries, [std::ffi::OsString::from("bash-1.txt")]);
}

/// A value the boundary is told about, so no test needs a key-shaped literal.
const PLANTED: &str = "planted-fixture-value";

fn redacting_shell(root: &Path, outputs: &Path) -> (Shell, Option<crate::plugins::RedactionPass>) {
    let mut settings = ShellSettings::new(root);
    settings.outputs_dir = Some(outputs.to_path_buf());
    settings.inline_output_lines = 1;
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
    let boundary = crate::plugins::RedactionBoundary::new(
        Some(Arc::new(
            servo_agent_plugin_sdk::redaction::PatternRedactor::new(),
        )),
        None,
    );
    boundary.add_seeds([PLANTED]);
    (shell, boundary.pass())
}

/// What is on disk mid-run is what a `kill -9` would leave there.
#[tokio::test]
async fn a_spill_holds_no_secret_while_the_command_is_still_running() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let outputs = dir.path().join("outputs");
    let (shell, pass) = redacting_shell(dir.path(), &outputs);
    let cancel = CancellationToken::new();
    let stop = cancel.clone();

    let run = tokio::spawn(async move {
        let command = format!("for i in $(seq 1 2000); do echo {PLANTED} $i; done; sleep 30");
        shell
            .run_with_redaction(call(&command, 60), &stop, None, pass.as_ref())
            .await
            .map(|outcome| outcome.output_lines)
    });

    let written = || -> u64 {
        std::fs::read_dir(&outputs).map_or(0, |entries| {
            entries
                .flatten()
                .filter_map(|entry| entry.metadata().ok())
                .map(|metadata| metadata.len())
                .sum()
        })
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while written() < 4096 {
        assert!(std::time::Instant::now() < deadline, "nothing was spilled");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    for entry in std::fs::read_dir(&outputs).expect("the outputs directory reads") {
        let path = entry.expect("an entry").path();
        let saved = std::fs::read(&path).expect("the file reads");
        assert!(
            !String::from_utf8_lossy(&saved).contains(PLANTED),
            "{} holds a secret mid-run",
            path.display()
        );
    }

    cancel.cancel();
    run.await
        .expect("the task joins")
        .expect("the command runs");
}

#[tokio::test]
async fn a_redacted_spill_holds_each_line_once() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let (shell, pass) = redacting_shell(dir.path(), &dir.path().join("outputs"));
    let command = format!("for i in $(seq 1 30); do echo {PLANTED} $i; done");

    let outcome = shell
        .run_with_redaction(
            call(&command, 30),
            &CancellationToken::new(),
            None,
            pass.as_ref(),
        )
        .await
        .expect("the command runs");

    let saved = std::fs::read_to_string(outcome.output_path.expect("the output spilled"))
        .expect("the spill reads");
    let expected: String = (1..=30).map(|i| format!("[redacted] {i}\n")).collect();
    assert_eq!(saved, expected);
}

#[tokio::test]
async fn a_redacted_spill_with_nothing_to_redact_keeps_its_bytes() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let outputs = dir.path().join("outputs");
    let (shell, pass) = redacting_shell(dir.path(), &outputs);

    let outcome = shell
        .run_with_redaction(
            call("for i in $(seq 1 30); do printf '\\377\\376\\n'; done", 30),
            &CancellationToken::new(),
            None,
            pass.as_ref(),
        )
        .await
        .expect("the command runs");

    let path = outcome.output_path.expect("the output spilled");
    assert_eq!(
        std::fs::read(path).expect("the spill reads"),
        b"\xff\xfe\n".repeat(30)
    );
    let entries: Vec<_> = std::fs::read_dir(&outputs)
        .expect("the outputs directory reads")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(entries, [std::ffi::OsString::from("bash-1.txt")]);
}

#[tokio::test]
async fn a_nonzero_exit_is_a_result() {
    let root = std::env::temp_dir();
    let outcome = shell(&root)
        .run(call("exit 3", 30), &CancellationToken::new())
        .await
        .expect("a nonzero exit is a result");
    assert_eq!(outcome.status.code, Some(3));
    assert_eq!(outcome.header().split(' ').next(), Some("exit=3"));
}

/// A result is the header and then the output: an empty result is the header
/// alone, with no trailing newline to draw an empty line under it.
#[test]
fn a_result_is_the_header_and_the_output_under_it() {
    let bare = Outcome {
        state: None,
        job: None,
        denials: Vec::new(),
        status: ExitStatus::new(Some(0), None),
        stopped: None,
        duration: Duration::from_millis(1200),
        cwd: PathBuf::from("/work"),
        output: String::new(),
        truncation: None,
        output_path: None,
        output_warning: None,
        output_bytes: 0,
        output_lines: 0,
        binary: false,
    };
    assert_eq!(bare.result(), bare.header());
    assert_eq!(bare.header(), "exit=0 1.2s");

    let said_something = Outcome {
        denials: Vec::new(),
        output: "hello\n".to_owned(),
        ..bare
    };
    assert_eq!(
        said_something.result(),
        format!("{}\nhello\n", said_something.header()),
        "the output follows the header on its own line"
    );
}

/// Every failure a shell reports says what happened, and keeps the error it
/// came from so a caller can follow it: a directory that is not one came from
/// nothing, so it has no source.
#[test]
fn every_shell_failure_says_what_went_wrong_and_what_it_came_from() {
    use std::error::Error as _;

    let missing = ShellError::NoSuchDirectory(PathBuf::from("/nowhere"));
    assert_eq!(
        missing.to_string(),
        "/nowhere is not a directory, so the command did not run"
    );
    assert!(missing.source().is_none());

    let failed = ShellError::Executor(Error::Process("no executor started".to_owned()));
    assert!(
        failed.to_string().contains("no executor started"),
        "{failed}"
    );
    assert!(failed.source().is_some());

    let unrecorded = ShellError::NoProcessRecord {
        path: PathBuf::from("/run/1-0.guard"),
        error: Error::Process("the disk is full".to_owned()),
    };
    let message = unrecorded.to_string();
    assert!(message.contains("/run/1-0.guard"), "{message}");
    assert!(message.contains("the disk is full"), "{message}");
    assert!(
        message.contains("check before running it again"),
        "a command that ran and was stopped may have had effects: {message}"
    );
    assert!(unrecorded.source().is_some());
}

/// A shell describes itself by the executor it runs commands through and the
/// settings it runs them with, which is what a log line needs.
#[test]
fn a_shell_describes_itself_by_its_executor_and_settings() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let described = format!("{:?}", shell(dir.path()));
    assert!(described.starts_with("Shell"), "{described}");
    assert!(described.contains("executor: \"none\""), "{described}");
    assert!(described.contains("settings: ShellSettings"), "{described}");
    assert_eq!(
        shell(dir.path()).settings().workspace_root,
        dir.path(),
        "a shell runs where it was told to"
    );
}

/// A shell with no output directory saves nothing and says so, rather than
/// failing a call whose result it was never asked to keep.
#[tokio::test]
async fn a_shell_with_no_output_directory_saves_nothing() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    assert_eq!(
        shell(dir.path())
            .save(b"output")
            .await
            .expect("not saving is not a failure"),
        None
    );
}

/// A reconcile pass settles the records it finds, leaves what is not a record
/// alone, and reports a record it could not settle instead of dropping the
/// command it names.
#[test]
fn a_reconcile_pass_settles_records_and_reports_the_ones_it_cannot() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let run = dir.path().join("run");
    std::fs::create_dir(&run).expect("a run directory");
    std::fs::write(run.join("notes.txt"), "not a record").expect("a note");
    let broken = run.join("1-0.guard");
    std::fs::write(&broken, "not a record\n").expect("a malformed record");
    let foreign = run.join("2-0.guard");
    std::fs::write(&foreign, "sandbox\t999999999\t1700000000000\n").expect("a record");

    let mut settings = ShellSettings::new(dir.path());
    settings.guard_dir = Some(run.clone());
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
    let found = shell.reconcile();

    assert_eq!(
        found.reaped,
        vec![Reaped::Gone],
        "the record from another executor is settled as nothing left to stop"
    );
    assert!(
        run.join("notes.txt").exists(),
        "a file that is not a record is left alone"
    );
    assert!(!foreign.exists(), "a settled record is deleted");
    assert_eq!(found.failed.len(), 1, "{:?}", found.failed);
    assert!(
        found.failed[0].contains("could not be parsed"),
        "{:?}",
        found.failed
    );
    assert!(
        found.failed[0].starts_with(&broken.display().to_string()),
        "a failure names the record it could not settle: {:?}",
        found.failed
    );
}

#[tokio::test]
async fn pausing_a_call_clock_holds_its_deadline_and_excludes_paused_time() {
    let clocks = Arc::new(CallClocks::default());
    let call_id = servo_agent_plugin_sdk::CallId::from("call_paused");
    let registration = clocks.register(&call_id);
    let clock = clocks.clock(&call_id).expect("registered");
    clock.arm(Duration::from_millis(80));

    let first = clock.pause().expect("armed clock pauses");
    let second = clock.pause().expect("second pause is ref-counted");
    assert!(!first.clock.state.lock().unwrap().expired);
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(20), clock.wait_expired())
            .await
            .is_err(),
        "a paused clock never fires"
    );
    assert!(
        clock.elapsed() < Duration::from_millis(50),
        "paused time is not active time: {:?}",
        clock.elapsed()
    );

    drop(first);
    assert!(
        tokio::time::timeout(Duration::from_millis(20), clock.wait_expired())
            .await
            .is_err(),
        "one remaining pause still holds the clock"
    );
    drop(second);
    tokio::time::timeout(Duration::from_secs(1), clock.wait_expired())
        .await
        .expect("the remaining budget expires after resume");
    assert!(
        clock.elapsed() < Duration::from_millis(300),
        "elapsed excludes the paused stretch: {:?}",
        clock.elapsed()
    );
    assert!(clock.pause().is_none(), "an expired clock does not pause");
    drop(registration);
    assert!(clocks.clock(&call_id).is_none(), "clock unregisters");
}

#[tokio::test]
async fn active_time_still_expires_and_a_fresh_run_ignores_a_stale_pause() {
    let clock = Arc::new(CallClock::new());
    clock.arm(Duration::from_millis(20));
    tokio::time::timeout(Duration::from_secs(1), clock.wait_expired())
        .await
        .expect("active time reaches the budget");

    clock.arm(Duration::from_secs(30));
    let stale = clock.pause().expect("fresh clock pauses");
    clock.arm(Duration::from_millis(20));
    drop(stale);
    tokio::time::timeout(Duration::from_secs(1), clock.wait_expired())
        .await
        .expect("a pause from an old run cannot stop the fresh budget");
}

#[tokio::test]
async fn a_paused_shell_is_not_killed_until_the_clock_resumes() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let shell = shell(dir.path());
    let clocks = Arc::new(CallClocks::default());
    let call_id = servo_agent_plugin_sdk::CallId::from("call_shell_pause");
    let registration = clocks.register(&call_id);
    let clock = clocks.clock(&call_id).expect("registered");
    let task_clock = Arc::clone(&clock);
    let cancel = CancellationToken::new();
    let task_cancel = cancel.clone();
    let mut running = tokio::spawn(async move {
        shell
            .run_with_clock(call("sleep 5", 1), &task_cancel, None, Some(&task_clock))
            .await
    });

    tokio::time::sleep(Duration::from_millis(100)).await;
    let pause = clock.pause().expect("the running command's clock is armed");
    let still_running = tokio::time::timeout(Duration::from_millis(1300), &mut running).await;
    assert!(
        still_running.is_err(),
        "the call outlives its nominal budget while paused on a question"
    );
    drop(pause);
    let outcome = tokio::time::timeout(Duration::from_secs(2), running)
        .await
        .expect("the resumed budget expires")
        .expect("the task joins")
        .expect("the command ran");
    assert_eq!(outcome.stopped, Some(Stop::Timeout));
    assert!(
        outcome.duration < Duration::from_millis(1600),
        "reported duration excludes the paused wait: {:?}",
        outcome.duration
    );
    drop(registration);
}

/// Output held for a live view with no view to show it to is dropped rather
/// than kept until the call ends.
#[test]
fn output_held_with_nobody_to_show_it_to_is_dropped() {
    let mut live: Live<'_> = Live {
        tap: None,
        pending: b"half a line".to_vec(),
        at: Instant::now(),
    };
    live.flush(true);
    assert!(
        live.pending.is_empty(),
        "held bytes with no tap are not kept"
    );
}
#[tokio::test]
async fn streaming_capture_matches_the_whole_buffer_view() {
    let texts = [
        "",
        "one\ntwo\n",
        "one\ntwo",
        "alpha\nbeta\ngamma\ndelta\nepsilon\n",
        &"x".repeat(80),
        &("abc\n".repeat(20)),
        &format!("{}\n{}", "é".repeat(30), "日本語".repeat(20)),
        &format!("{}x\n{}y\n", "a".repeat(40), "b".repeat(40)),
    ];
    for text in texts {
        for max_bytes in [1, 2, 5, 16, 40, 64, 400] {
            for max_lines in [1, 2, 3, 7, 20] {
                let legacy = view(text.as_bytes(), max_bytes, max_lines);
                let mut capture = Capture::new(max_bytes, max_lines, u64::MAX, None, None);
                let mut at = 0;
                let mut stride = 1;
                while at < text.len() {
                    let mut end = (at + stride).min(text.len());
                    while end > at && !text.is_char_boundary(end) {
                        end -= 1;
                    }
                    if end == at {
                        end = (at + 4).min(text.len());
                        while !text.is_char_boundary(end) {
                            end += 1;
                        }
                    }
                    capture.push(&text.as_bytes()[at..end]).await;
                    at = end;
                    stride = stride * 2 + 1;
                }
                let finished = capture.finish().await;
                assert_eq!(finished.path, None);
                assert_eq!(finished.warning, None);
                assert_eq!(
                    finished.view.text(None, None),
                    legacy.text(None, None),
                    "text {text:?} with {max_bytes} bytes / {max_lines} lines"
                );
                assert_eq!(finished.view.bytes, legacy.bytes);
                assert_eq!(finished.view.lines, legacy.lines);
                assert_eq!(finished.view.binary, legacy.binary);
                assert_eq!(finished.view.truncation, legacy.truncation);
            }
        }
    }
}

/// A pipe with `left` bytes in it, on a machine so busy that each read takes `takes`.
struct Slow {
    left: usize,
    most: usize,
    takes: Duration,
}

impl AsyncRead for Slow {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.left == 0 {
            // A child in the background still has the other end.
            return std::task::Poll::Pending;
        }
        std::thread::sleep(self.takes);
        let count = self.left.min(self.most).min(buf.remaining());
        buf.put_slice(&vec![b'x'; count]);
        self.left -= count;
        std::task::Poll::Ready(Ok(()))
    }
}

async fn drained(mut output: Slow) -> u64 {
    let mut capture = Capture::new(64, 5, u64::MAX, None, None);
    drain(&mut output, &mut capture, &mut Live::new(None)).await;
    capture.raw_bytes
}

#[tokio::test]
async fn what_a_command_left_in_its_pipe_is_read_however_long_that_takes() {
    let pipe = Slow {
        left: 64 * 1024,
        most: CHUNK,
        takes: DRAIN / 4,
    };
    assert_eq!(drained(pipe).await, 64 * 1024);
}

#[tokio::test]
async fn a_child_that_goes_on_writing_does_not_hold_the_call() {
    let endless = Slow {
        left: usize::MAX,
        most: 1,
        takes: Duration::from_millis(1),
    };
    let begun = Instant::now();
    assert!(drained(endless).await > 0);
    assert!(begun.elapsed() < Duration::from_secs(5));
}

use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    /// Shell framing keeps its opening and closing tags unique and escapes a
    /// closing or opening `shell` tag in a command or output, whatever its case.
    #[test]
    fn shell_framing_neutralises_tags_whatever_their_case(
        command in "[a-zA-Z0-9 <>\\/\"'&\\n\\t]{0,80}",
        output in "[a-zA-Z0-9 <>\\/\"'&\\n\\t]{0,120}",
    ) {
        let rendered = crate::fold::shell_message_text(
            &command,
            Some(0),
            None,
            false,
            false,
            1,
            &output,
        );
        prop_assert!(rendered.starts_with("<shell command=\""));
        prop_assert!(rendered.ends_with("\n</shell>"));
        let inner_start = rendered.find('\n').expect("the opening tag ends") + 1;
        let inner_end = rendered.len() - "\n</shell>".len();
        let inner = &rendered[inner_start..inner_end];
        let lower = inner.to_ascii_lowercase();
        prop_assert!(!lower.contains("<shell"), "inner: {inner:?}");
        prop_assert!(!lower.contains("</shell"), "inner: {inner:?}");

        let text = format!("{command}{output}");
        let washed = crate::fold::neutralised(&text);
        let washed_lower = washed.to_ascii_lowercase();
        prop_assert!(!washed_lower.contains("<shell"), "washed: {washed:?}");
        prop_assert!(!washed_lower.contains("</shell"), "washed: {washed:?}");
        prop_assert_eq!(&crate::fold::neutralised(&washed), &washed);
    }

    /// The result header always names the exit code and duration on one line,
    /// adding signal and timeout only when they are present.
    #[test]
    fn a_result_header_reports_the_exit_signal_timeout_and_duration(
        exit_code in any::<i32>(),
        signal in prop::option::of(any::<i32>()),
        timed_out in any::<bool>(),
        duration_ms in any::<u64>(),
    ) {
        let header = result_header(exit_code, signal, timed_out, duration_ms);
        prop_assert!(!header.contains('\n'));
        let exit = format!("exit={exit_code}");
        prop_assert!(header.starts_with(&exit));
        prop_assert_eq!(header.contains(" timeout"), timed_out);
        if let Some(signal) = signal {
            let signal_text = format!(" signal={signal}");
            prop_assert!(header.contains(&signal_text));
        } else {
            prop_assert!(!header.contains(" signal="));
        }
        let duration = format!(" {:.1}s", duration_ms as f64 / 1000.0);
        prop_assert!(header.ends_with(&duration));
    }

    /// Arbitrary output bytes cut and rendered to arbitrary small limits are
    /// valid UTF-8 text, classify binary output, and report truncation only
    /// when a limit was crossed.
    #[test]
    fn arbitrary_output_is_truncated_without_panicking(
        raw in prop::collection::vec(any::<u8>(), 0..512),
        max_bytes in 1usize..=128,
        max_lines in 1usize..=16,
    ) {
        let view = view(&raw, max_bytes, max_lines);
        let text = view.text(Some("/tmp/output.txt"), Some("saved"));
        let lossy = String::from_utf8_lossy(&raw);
        if view.binary {
            prop_assert!(text.starts_with("[binary output, "));
        } else if view.truncation.is_none() {
            prop_assert_eq!(text, lossy.as_ref());
        } else {
            prop_assert!(text.contains(" lines / "));
            prop_assert!(text.contains("bytes omitted"));
        }
        let (head, tail, truncation) = cut(&lossy, max_bytes, max_lines);
        if truncation.is_none() {
            prop_assert_eq!(head, lossy);
            prop_assert!(tail.is_empty());
        } else if !view.binary {
            prop_assert!(lossy.starts_with(&head));
            prop_assert!(lossy.ends_with(&tail));
        }
    }
}

#[tokio::test]
async fn an_output_that_cannot_be_saved_is_still_returned_with_the_reason() {
    let root = tempfile::tempdir().expect("temp dir");
    let outputs = root.path().join("outputs");
    std::fs::write(&outputs, "a file where the output directory should be").expect("write");
    let shell = saving_shell(root.path(), &outputs);

    let outcome = shell
        .run(call("seq 1 100", 30), &CancellationToken::new())
        .await
        .expect("the command still runs");

    assert_eq!(outcome.output_path, None);
    let warning = outcome.output_warning.expect("the reason is reported");
    assert!(
        warning.contains("full output could not be saved"),
        "{warning}"
    );
    assert!(outcome.output.contains("100"), "{}", outcome.output);
}

#[tokio::test]
async fn a_command_sees_its_session_and_temp_directories() {
    let root = tempfile::tempdir().expect("temp dir");
    let mut settings = ShellSettings::new(root.path());
    settings.session_dir = Some(root.path().join("session"));
    settings.temp_dir = Some(root.path().join("scratch"));
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());

    let outcome = shell
        .run(
            call(r#"printf '%s\n%s\n' "$SESSION" "$TMPDIR""#, 30),
            &CancellationToken::new(),
        )
        .await
        .expect("the command runs");

    assert!(
        outcome.output.contains(&format!(
            "{}\n{}",
            root.path().join("session").display(),
            root.path().join("scratch").display()
        )),
        "{}",
        outcome.output
    );
}

#[tokio::test]
async fn a_withheld_variable_reaches_neither_later_commands_nor_background_jobs() {
    use servo_agent_plugin_sdk::BackgroundProcesses as _;

    let root = tempfile::tempdir().expect("temp dir");
    let mut settings = ShellSettings::new(root.path());
    settings.session_dir = Some(root.path().join("session"));
    settings.env_allow.push("FLAVOUR".to_owned());
    let mut shell = Shell::with_env(
        Arc::new(LocalExecutor::new()),
        settings,
        [
            ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
            ("FLAVOUR".to_owned(), "plum".to_owned()),
        ],
    );
    let show = r#"printf '[%s]' "$FLAVOUR""#;
    let before = shell
        .run(call(show, 30), &CancellationToken::new())
        .await
        .expect("the command runs");
    assert!(before.output.contains("[plum]"), "{}", before.output);
    shell.withhold(vec!["FLAVOUR".to_owned()]);

    let outcome = shell
        .run(call(show, 30), &CancellationToken::new())
        .await
        .expect("the command runs");
    assert!(outcome.output.contains("[]"), "{}", outcome.output);

    let background = shell.background().expect("a session has one");
    background
        .start(
            "job",
            &[
                "/bin/sh".to_owned(),
                "-c".to_owned(),
                r#"printf '[%s]' "$FLAVOUR""#.to_owned(),
            ],
            root.path(),
        )
        .await
        .expect("starts");
    let status = background
        .wait("job", Some(Duration::from_secs(20)))
        .await
        .expect("finishes");
    assert_eq!(std::fs::read_to_string(&status.log).expect("log"), "[]");
}

/// The variables are lent only as far as the config lets commands have them.
#[tokio::test]
async fn commands_and_jobs_have_what_the_attached_surface_lends() {
    use servo_agent_plugin_sdk::BackgroundProcesses as _;
    use servo_agent_plugin_sdk::protocol::connection::SurfaceEnv;

    let root = tempfile::tempdir().expect("temp dir");
    let mut settings = ShellSettings::new(root.path());
    settings.session_dir = Some(root.path().join("session"));
    let allowed = ["DISPLAY", "SSH_AUTH_SOCK", "XAUTHORITY"];
    settings.env_allow.extend(allowed.map(str::to_owned));
    settings.strip = vec!["XAUTHORITY".to_owned()];
    let own = ["DISPLAY", "SSH_AUTH_SOCK"].map(|name| (name.to_owned(), "own".to_owned()));
    let path = ("PATH".to_owned(), "/usr/bin:/bin".to_owned());
    let base = own.into_iter().chain([path]);
    let mut shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, base);
    let attached = AttachedEnv::default();
    shell.lent_by(attached.clone());

    let show = r#"printf '[%s]' "$DISPLAY" "$SSH_AUTH_SOCK" "$XAUTHORITY" "$WAYLAND_DISPLAY""#;
    let run = async |shell: &Shell, job: &str| {
        let ran = shell.run(call(show, 30), &CancellationToken::new()).await;
        let command = ran.expect("the command runs").output;
        let background = shell.background().expect("a session has one");
        let argv = ["/bin/sh", "-c", show].map(str::to_owned);
        let started = background.start(job, &argv, root.path()).await;
        started.expect("starts");
        let wait = Some(Duration::from_secs(20));
        let status = background.wait(job, wait).await.expect("finishes");
        (command, std::fs::read_to_string(&status.log).expect("log"))
    };
    let both = |said: &str| (said.to_owned(), said.to_owned());
    assert_eq!(run(&shell, "1").await, both("[own][own][][]"));
    let has = |name: &str| (name != "SSH_AUTH_SOCK").then(|| "theirs".to_owned());
    let surface = attached.attach(SurfaceEnv::of(has));
    assert_eq!(run(&shell, "2").await, both("[theirs][][][]"));
    assert_eq!(run(&shell.for_person(), "3").await, both("[theirs][][][]"));
    shell.withhold(vec!["DISPLAY".to_owned()]);
    assert_eq!(run(&shell, "4").await, both("[][][][]"));
    drop(surface);
    assert_eq!(run(&shell, "5").await, both("[][own][][]"));
}

#[tokio::test]
async fn no_full_output_is_saved_while_the_disk_is_nearly_full() {
    let root = tempfile::tempdir().expect("temp dir");
    let outputs = root.path().join("outputs");
    let mut shell = saving_shell(root.path(), &outputs);
    let room = Room::new(
        crate::SessionStore::new(root.path()),
        crate::storage::Kinds::default(),
        crate::StorageConfig::default(),
        servo_agent_plugin_sdk::SessionId::from("sess_1"),
    );
    shell.set_room(Arc::new(room.with_free(|| Some(1000))));

    let outcome = shell
        .run(call("seq 1 100", 30), &CancellationToken::new())
        .await
        .expect("the command still runs");

    let why = "full output was not saved, because the disk has less than 1.0 GiB free";
    assert_eq!(outcome.output_warning.as_deref(), Some(why));
    assert!(outcome.output.contains(why), "{}", outcome.output);
    assert!(!outputs.join("bash-1.txt").exists());
    let text = "a line\n".repeat(100);
    assert!(shell.shortened("message", &text).await.contains(why));
}

#[test]
fn commands_get_a_bash_that_none_of_them_could_have_written() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().expect("a folder");
    let [work, own] = ["work", "own"].map(|name| dir.path().join(name));
    for folder in [&work, &own] {
        std::fs::create_dir(folder).expect("a folder");
        let bash = folder.join("bash");
        std::fs::write(&bash, "#!/bin/sh\n").expect("a program");
        let runs = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(&bash, runs).expect("a program");
    }
    let path = std::env::join_paths([&work, &own]).expect("a path");
    assert_eq!(
        super::find_bash(Some(&path), &work),
        own.join("bash").display().to_string()
    );
    let theirs = super::find_bash(Some(work.as_os_str()), &work);
    assert!(theirs.ends_with("/bin/bash"), "{theirs}");
}
