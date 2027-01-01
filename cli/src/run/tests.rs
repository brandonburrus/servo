use std::fs;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use servo_agent_core::{BLOBS_DIR, LastReply, NewSession, SessionStore, SinkError, TuiConfig};
use servo_agent_plugin_sdk::{
    AgentWorkspace, CommandLevel, Error, Presentation, Reaped, StopKind, StoppedBy,
};

use crate::args::{Access, Fail, Task};
use crate::assemble::store_prompt;

use servo_agent_plugin_sdk::palette::Theme;
use servo_agent_plugin_sdk::{
    BackgroundWakeEvent, ChildSpec, EndReason, Input, OpenOptions, SessionHandle, WorktreeChoice,
};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_util::sync::CancellationToken;

use crate::manager::Manager;
use crate::manager::tests::fresh;
use crate::relay::RelaySink;
use crate::sink::{Mode, StreamSink};

use super::{
    AnswerError, AnswerResult, AnswerSchema, Conversation, CtrlC, Finished, Heard, LARGEST_INPUT,
    Pending, STILL_READING, StoreError, caller_permissions, check_declared_parts, checked,
    command_level, defined_worktree, delivered, encode_pending, end_reason, exit_code,
    failure_lines, merge_verdict, misfit_lines, on_ctrl_c, pending_outcomes, read_attachment,
    read_attachments, read_piped, read_text, reconcile, refused_lines, report_teardown_failure,
    same_pid, split_pending, stop_lines, torn_log_warning, unless_cancelled, with_piped,
    worktree_choice, write_answer,
};
use servo_agent_plugin_sdk::{PermissionMode, TurnReason};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
const PDF: &[u8] = b"%PDF-1.7\n%%EOF\n";
const WAV: &[u8] = b"RIFF\x04\0\0\0WAVEfmt ";

/// A file in a directory of its own, named as a person would name it.
fn file_in(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, bytes).expect("the file is written");
    path
}

#[test]
fn a_file_is_read_whole_and_named_by_its_file_name() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = file_in(&dir, "shot.png", PNG);

    let attachment = read_attachment(&path).expect("an image is taken");

    assert_eq!(attachment.name(), "shot.png");
    assert_eq!(attachment.bytes(), PNG);
}

#[test]
fn files_are_taken_in_the_order_given_and_a_repeat_is_not_dropped() {
    let dir = tempfile::tempdir().expect("temp dir");
    let image = file_in(&dir, "shot.png", PNG);
    let pdf = file_in(&dir, "spec.pdf", PDF);

    let attachments = read_attachments(&[pdf.clone(), image.clone(), pdf]).expect("all are taken");

    let names: Vec<&str> = attachments.iter().map(|a| a.name()).collect();
    assert_eq!(names, ["spec.pdf", "shot.png", "spec.pdf"]);
    assert!(read_attachments(&[]).expect("none is fine").is_empty());
}

#[test]
fn a_path_that_cannot_be_sent_is_refused_naming_it_and_what_to_do() {
    let dir = tempfile::tempdir().expect("temp dir");
    let missing = dir.path().join("nope.png");
    let empty = file_in(&dir, "blank.png", b"");
    let words = file_in(&dir, "notes.txt", b"just words");

    for (path, said) in [
        (missing.clone(), "could not be read"),
        (dir.path().to_path_buf(), "is not a file"),
        (empty, "is empty"),
        (
            words,
            "is not a PNG, JPEG, GIF, WebP, PDF, WAV, or MP3 file",
        ),
    ] {
        let fail = read_attachment(&path).expect_err("refused");
        assert!(fail.to_string().contains(said), "{path:?}: {fail}");
    }
    // The first bad file ends the run, so the ones after it are not read.
    let fail = read_attachments(&[missing, file_in(&dir, "shot.png", PNG)])
        .expect_err("the first is missing");
    assert!(fail.to_string().contains("nope.png"), "{fail}");
}

/// A path naming a huge file is refused from its size alone, so this sparse
/// file costs nothing to make and nothing to turn away.
#[test]
fn a_file_over_the_limit_is_refused_before_it_is_read() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("huge.png");
    let file = fs::File::create(&path).expect("the file is made");
    file.set_len(servo_agent_core::MAX_ATTACHMENT_BYTES as u64 + 1)
        .expect("the file is extended");

    let fail = read_attachment(&path).expect_err("one byte over");

    assert!(fail.to_string().contains("32 MiB limit"), "{fail}");
}

#[test]
fn audio_the_catalog_rules_out_is_refused_naming_the_catalog_and_the_override() {
    let dir = tempfile::tempdir().expect("temp dir");
    let wav = read_attachment(&file_in(&dir, "memo.wav", WAV)).expect("taken");
    let image = read_attachment(&file_in(&dir, "shot.png", PNG)).expect("taken");
    let narrowed = servo_agent_core::ReasoningProfile {
        parts: Some(
            [
                servo_agent_core::Part::Text,
                servo_agent_core::Part::Image,
                servo_agent_core::Part::Pdf,
            ]
            .into_iter()
            .collect(),
        ),
        refused_parts: [(
            servo_agent_core::Part::Audio,
            servo_agent_core::FactSource::Catalog,
        )]
        .into(),
        ..Default::default()
    };

    check_declared_parts(&narrowed, "openai", "gpt-5", &[image]).expect("an image is kept");
    let fail = check_declared_parts(&narrowed, "openai", "gpt-5", &[wav])
        .expect_err("the catalog lists no audio");

    let said = fail.message();
    assert!(said.contains("provider openai model gpt-5"), "{said}");
    assert!(said.contains("without audio input"), "{said}");
    assert!(said.contains("models.dev catalog"), "{said}");
    assert!(said.contains("capabilities.parts"), "{said}");
    assert!(said.contains("overrides the models.dev catalog"), "{said}");
}

#[test]
fn a_kind_the_model_is_declared_not_to_take_is_refused_naming_the_model_and_the_key() {
    let dir = tempfile::tempdir().expect("temp dir");
    let image = read_attachment(&file_in(&dir, "shot.png", PNG)).expect("taken");
    let pdf = read_attachment(&file_in(&dir, "spec.pdf", PDF)).expect("taken");
    let text_and_images = servo_agent_core::ReasoningProfile {
        parts: Some(
            [servo_agent_core::Part::Text, servo_agent_core::Part::Image]
                .into_iter()
                .collect(),
        ),
        ..Default::default()
    };

    check_declared_parts(
        &text_and_images,
        "openai",
        "gpt-5",
        std::slice::from_ref(&image),
    )
    .expect("an image is declared");
    let fail = check_declared_parts(&text_and_images, "openai", "gpt-5", &[image, pdf.clone()])
        .expect_err("a pdf is not");
    let said = fail.message();
    assert!(said.contains("provider openai model gpt-5"), "{said}");
    assert!(said.contains("not to accept pdf input"), "{said}");
    assert!(said.contains("capabilities.parts"), "{said}");

    // Nothing declared takes everything, and nothing attached asks nothing.
    check_declared_parts(
        &servo_agent_core::ReasoningProfile::default(),
        "p",
        "m",
        &[pdf],
    )
    .expect("undeclared takes every kind");
    check_declared_parts(&text_and_images, "p", "m", &[]).expect("no file, no question");
}

/// A run with no `--bash-verbosity` shows what `tui.bash_verbosity` asked for, and a run
/// that was given the flag shows that instead. The flag's default is not an
/// answer of its own, so it cannot stand in for a setting nobody overrode.
#[test]
fn the_command_level_is_the_flag_or_the_setting_and_never_the_flag_default() {
    let configured = TuiConfig {
        shown: Presentation::default().with_commands(CommandLevel::Output),
        ..TuiConfig::default()
    };
    assert_eq!(
        command_level(None, &configured),
        CommandLevel::Output,
        "the setting was read and then thrown away"
    );
    assert_eq!(
        command_level(Some(CommandLevel::Description), &configured),
        CommandLevel::Description
    );
}

/// The sink already showed the model error; the storage failure still has to
/// be named, because it is the one that changes what the log holds.
#[test]
fn a_latched_log_failure_is_reported_distinctly_from_a_model_error() {
    let failure = SinkError::new(io::ErrorKind::StorageFull, "no space left on device");
    let error = Error::Other("the model failed".to_owned());

    let lines = failure_lines(true, Some(&failure), &error);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[0].contains("the session log could not be written"),
        "{lines:?}"
    );
    assert!(lines[0].contains("no space left on device"), "{lines:?}");
    assert!(!lines[0].contains("the model failed"), "{lines:?}");

    // Without a log failure, a model error the sink already rendered is not
    // repeated, and one it did not render still is.
    assert!(failure_lines(true, None, &error).is_empty());
    let lines = failure_lines(false, None, &error);
    assert!(lines[0].contains("the model failed"), "{lines:?}");
}

#[test]
fn a_whole_log_says_nothing() {
    assert_eq!(torn_log_warning(0), None);
}

/// `session.end` can be the first write the sink refuses, which makes the exit
/// code the only place the run can still report it.
#[test]
fn a_log_failure_only_teardown_hit_still_fails_the_run() {
    let failure = SinkError::new(io::ErrorKind::StorageFull, "no space left on device");
    assert_eq!(report_teardown_failure(Some(&failure), None, false, 0), 1);
    // A run that was interrupted for another reason keeps its own code: the
    // record being short does not turn a signal into an error.
    assert_eq!(report_teardown_failure(Some(&failure), None, false, 3), 3);
}

/// A command still running when the session ends is the log missing a
/// `command.finished`, which is a short record whichever way the run ended.
#[test]
fn a_command_that_would_not_stop_fails_the_run() {
    let stopping = Error::Other("2 commands would not stop".to_owned());
    assert_eq!(report_teardown_failure(None, Some(&stopping), false, 0), 1);
    assert_eq!(
        report_teardown_failure(None, Some(&stopping), false, 3),
        3,
        "an interrupted run keeps its own code"
    );
    // Named either way: the write and the command are separate costs.
    let failure = SinkError::new(io::ErrorKind::StorageFull, "no space left on device");
    assert_eq!(
        report_teardown_failure(Some(&failure), Some(&stopping), true, 0),
        1
    );
}

#[test]
fn a_log_failure_the_run_already_named_is_not_reported_twice() {
    let failure = SinkError::new(io::ErrorKind::StorageFull, "no space left on device");
    assert_eq!(report_teardown_failure(Some(&failure), None, true, 1), 1);
    assert_eq!(report_teardown_failure(None, None, false, 0), 0);
}

#[test]
fn a_torn_tail_is_reported_with_what_it_cost() {
    let warning = torn_log_warning(17).expect("a warning");
    assert!(warning.message.starts_with("17 bytes"), "{warning:?}");
    assert!(warning.message.contains("dropped"), "{warning:?}");
}

/// A session whose blob directory a regular file occupies, so no prompt can
/// be stored in it.
fn open_with_a_blocked_blob_dir() -> (tempfile::TempDir, servo_agent_core::OpenSession) {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path());
    let open = store
        .create(NewSession {
            cwd: dir.path().to_string_lossy().into_owned(),
            model: "gpt-5".to_owned(),
            provider: "openai".to_owned(),
            api: "chat_completions".to_owned(),
            servo_version: "0.1.0".to_owned(),
        })
        .expect("a session");
    let blobs = open.dir().join(BLOBS_DIR);
    if blobs.is_dir() {
        fs::remove_dir_all(&blobs).expect("remove the blob directory");
    }
    fs::write(&blobs, b"not a directory").expect("block the blob path");
    (dir, open)
}

#[test]
fn a_prompt_that_cannot_be_stored_fails_the_run() {
    let (_dir, open) = open_with_a_blocked_blob_dir();
    let error = store_prompt(&open, "the system prompt").expect_err("the blob cannot be written");
    assert!(
        error
            .to_string()
            .contains("system prompt could not be stored"),
        "{error}"
    );
}

#[test]
fn a_stored_prompt_reads_back() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path());
    let open = store
        .create(NewSession {
            cwd: dir.path().to_string_lossy().into_owned(),
            model: "gpt-5".to_owned(),
            provider: "openai".to_owned(),
            api: "chat_completions".to_owned(),
            servo_version: "0.1.0".to_owned(),
        })
        .expect("a session");
    store_prompt(&open, "the system prompt").expect("stored");
    let stored = fs::read_dir(open.dir().join(BLOBS_DIR))
        .expect("the blob directory")
        .next()
        .expect("one blob")
        .expect("a blob entry");
    assert_eq!(
        fs::read(stored.path()).expect("the blob"),
        b"the system prompt"
    );
}

fn new_session(cwd: &str) -> NewSession {
    NewSession {
        cwd: cwd.to_owned(),
        model: "gpt-5".to_owned(),
        provider: "openai".to_owned(),
        api: "chat_completions".to_owned(),
        servo_version: "0.1.0".to_owned(),
    }
}

/// A created session that has logged one event, which is also what writes the
/// index a resume reads before its log.
fn indexed_session(
    store: &SessionStore,
) -> (servo_agent_plugin_sdk::SessionId, std::path::PathBuf) {
    let open = std::sync::Arc::new(store.create(new_session("/work")).expect("a session"));
    let id = open.meta().id.clone();
    let session_dir = open.dir().to_path_buf();
    let events = open.sink(std::sync::Arc::new(servo_agent_core::DiscardEvents));
    events
        .write(servo_agent_plugin_sdk::Event::committed(
            1,
            "2026-12-09T10:00:00.000Z",
            servo_agent_plugin_sdk::CommittedPayload::UserMessage {
                keyed: Vec::new(),
                typed: None,
                drafted: false,
                msg_id: servo_agent_plugin_sdk::MsgId::from("msg_1"),
                content: vec![servo_agent_plugin_sdk::ContentPart::Text {
                    text: "hello".to_owned(),
                }],
                steered: false,
                queue_id: None,
            },
        ))
        .expect("publish the index");
    drop(events);
    drop(open);
    (id, session_dir)
}

/// The record the executor settled is gone from `run/`, so the file is the
/// only account of it until `Session::resume` commits the outcome. A resume
/// that never got that far leaves the next one to apply it.
#[test]
fn an_outcome_this_process_could_not_commit_comes_back_to_the_next_resume() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path());
    let (id, _session_dir) = indexed_session(&store);
    let reaped = vec![
        (
            Reaped::Stopped { pid: 4242 },
            Some("5000-0.guard".to_owned()),
        ),
        (Reaped::Gone, None),
    ];
    store
        .lock_only(&id)
        .expect("the lock")
        .remember_reaped(&reaped)
        .expect("remember");

    // The next resume takes the lock the way `sessions::resume` does, finds
    // nothing of its own to reap, and still has the lost outcome to apply.
    let next = store.lock_only(&id).expect("the lock");
    assert_eq!(
        next.pending_reaped().expect("the outcomes"),
        reaped,
        "a `Gone` verdict carries no event, so losing it would cost the note"
    );
}

/// An outcome file a crash tore can hold the only account of a group that is
/// still running. It is reported and left where it is, rather than read as
/// nothing and then replaced with what this resume happened to find, so the
/// outcomes it might hold are not lost to a second crash either.
#[test]
fn an_outcome_file_that_cannot_be_read_is_kept_rather_than_replaced() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path());
    let (id, _session_dir) = indexed_session(&store);
    let open = store.lock_only(&id).expect("the lock");

    let reaped = vec![(
        Reaped::Stopped { pid: 4242 },
        Some("5000-0.guard".to_owned()),
    )];
    open.remember_reaped(&reaped).expect("remember");
    let mut recovery = Vec::new();
    assert_eq!(
        pending_outcomes(open.pending_reaped(), &mut recovery),
        (reaped, true)
    );
    assert!(
        recovery.is_empty(),
        "a file that was read has nothing to report"
    );

    let corrupt = StoreError::Corrupt {
        path: open.dir().join("reaped"),
        reason: "a torn array".to_owned(),
    };
    // The message is the frontend's to print, not this pass's: a resume that
    // found a group it cannot read has to be able to say so on the screen it
    // owns, and a line already on stderr is one it cannot place.
    let unreadable = corrupt.to_string();
    let mut recovery = Vec::new();
    assert_eq!(
        pending_outcomes(Err(corrupt), &mut recovery),
        (Vec::new(), false)
    );
    assert_eq!(
        recovery
            .iter()
            .map(|line| line.message.as_str())
            .collect::<Vec<_>>(),
        [format!(
            "what an earlier resume found running could not be read: {unreadable}"
        )]
    );
}

/// An `Unverified` record is kept by the executor and reported again on every
/// resume, so one record is one outcome and this resume's reason is the one
/// that counts.
#[test]
fn a_verdict_that_is_both_pending_and_fresh_is_counted_once() {
    let mut merged: Vec<Pending> = vec![
        (
            Reaped::Unverified {
                pid: 7,
                reason: "still running".to_owned(),
            },
            None,
        ),
        (Reaped::Gone, None),
    ];
    merge_verdict(
        &mut merged,
        None,
        &Reaped::Unverified {
            pid: 7,
            reason: "ps could not be read".to_owned(),
        },
    );
    merge_verdict(&mut merged, None, &Reaped::Stopped { pid: 8 });
    assert_eq!(
        merged,
        [
            (Reaped::Gone, None),
            (
                Reaped::Unverified {
                    pid: 7,
                    reason: "ps could not be read".to_owned(),
                },
                None,
            ),
            (Reaped::Stopped { pid: 8 }, None),
        ]
    );
}

/// Two records are two outcomes: only the same number is the same record,
/// whatever the verdicts on it are.
#[test]
fn a_different_record_is_kept_apart() {
    let mut merged: Vec<Pending> = vec![(
        Reaped::Unverified {
            pid: 7,
            reason: "still running".to_owned(),
        },
        None,
    )];
    merge_verdict(
        &mut merged,
        None,
        &Reaped::Unverified {
            pid: 9,
            reason: "still running".to_owned(),
        },
    );
    merge_verdict(&mut merged, None, &Reaped::Stopped { pid: 8 });
    assert_eq!(merged.len(), 3, "{merged:?}");
}

/// A resume can save `Unverified` for a group and die before committing it,
/// and a later resume can stop that same group. Both name one record, so the
/// fresh verdict replaces the pending one: recovery reads one outcome, and it
/// is the one this resume actually reached.
#[test]
fn a_settled_verdict_replaces_a_pending_one_for_the_same_group() {
    let mut merged: Vec<Pending> = vec![(
        Reaped::Unverified {
            pid: 42,
            reason: "the group started 3600s away from the record".to_owned(),
        },
        None,
    )];
    merge_verdict(&mut merged, None, &Reaped::Stopped { pid: 42 });
    assert_eq!(merged, [(Reaped::Stopped { pid: 42 }, None)]);
}

/// The reviewer's case: a pending `Unverified` names a process, and the fresh
/// verdict that settles its record is `Gone`, which names none. Comparing pids
/// alone kept the stale "may still be running" and discarded the fact that
/// settled it; the record's name is what makes the two one record.
#[test]
fn a_fresh_verdict_replaces_a_pending_one_for_the_record_it_settled() {
    let mut merged: Vec<Pending> = vec![(
        Reaped::Unverified {
            pid: 7,
            reason: "still running".to_owned(),
        },
        Some("4242-0.guard".to_owned()),
    )];

    // A verdict on another record is another fact, even though it is also
    // `Gone` and this run has already settled its one record.
    merge_verdict(&mut merged, Some("4242-1.guard"), &Reaped::Gone);
    assert_eq!(merged.len(), 2, "{merged:?}");

    merge_verdict(&mut merged, Some("4242-0.guard"), &Reaped::Gone);
    assert_eq!(
        merged,
        [
            (Reaped::Gone, Some("4242-1.guard".to_owned())),
            (Reaped::Gone, Some("4242-0.guard".to_owned())),
        ],
        "the pending uncertainty is gone, not kept beside the verdict that settled it"
    );
}

/// A session whose log cannot be read still hands back the directory a
/// resume reconciles before it reports the corruption.
#[test]
fn a_log_that_cannot_be_read_is_reported_after_reconciliation() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path());
    let (id, session_dir) = indexed_session(&store);
    fs::write(
        session_dir.join(servo_agent_core::EVENTS_FILE),
        b"{\"seq\":2,\"type\":\"user.message\"}\n",
    )
    .expect("corrupt the log");

    let locked = store.lock_only(&id).expect("the lock");
    assert_eq!(locked.dir(), session_dir.as_path());
    // `run/` is reachable, which is all reconciliation needs.
    assert!(locked.run_dir().starts_with(&session_dir));
    assert!(
        locked.into_session().is_err(),
        "the log is still unreadable"
    );
}

/// An index that is missing as well as a corrupt log is the case the lock
/// alone exists for: reading either would fail the resume before `run/` was
/// settled, and the group a killed servo left running would go on writing to
/// the workspace the resume is about to use.
#[test]
fn a_session_whose_index_and_log_are_both_unreadable_is_still_locked() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path());
    let (id, session_dir) = indexed_session(&store);
    fs::write(
        session_dir.join(servo_agent_core::EVENTS_FILE),
        b"{\"seq\":2,\"type\":\"user.message\"}\n",
    )
    .expect("corrupt the log");
    fs::remove_file(session_dir.join(servo_agent_core::META_FILE)).expect("drop the index");

    let locked = store.lock_only(&id).expect("the lock alone");
    assert_eq!(locked.dir(), session_dir.as_path());
    assert_eq!(
        locked.run_dir(),
        session_dir.join(servo_agent_core::RUN_DIR)
    );
    // The reconciliation pass runs here, and only then does the read it
    // could not have done first report what is wrong.
    assert!(
        locked.into_session().is_err(),
        "the log is still unreadable, and the resume still says so"
    );
}

/// A plugin's stop as it reads on a turn that no one tagged.
fn stopped_by(plugin: &str, reason: &str) -> StoppedBy {
    StoppedBy::new(plugin.to_owned(), reason.to_owned())
}

/// A stop tagged with `kind`, with the advice its maker gave.
fn tagged(plugin: &str, kind: &str, reason: &str, hint: Option<&str>) -> StoppedBy {
    let mut stop = stopped_by(plugin, reason);
    stop.kind = Some(StopKind::new(kind));
    stop.hint = hint.map(str::to_owned);
    stop
}

/// A limit is reserved exit 4 whoever set it, so a script can tell "raise the
/// limit and resume" from a failure and from a clean finish.
#[test]
fn any_plugins_limit_stop_exits_four() {
    for plugin in ["budgeting", "curfew"] {
        let reached = tagged(plugin, StopKind::LIMIT, "reached", None);
        assert_eq!(
            exit_code(TurnReason::Stopped, Some(&reached)),
            4,
            "{plugin}"
        );
    }
}

/// A turn cut short because a fail-closed hook faulted did not do what was asked,
/// and a script must not read it as success, or as a limit to raise.
#[test]
fn a_hook_fault_exits_one_whichever_plugin_faulted() {
    for plugin in ["budgeting", "curfew"] {
        let faulted = tagged(plugin, StopKind::HOOK_FAULT, "the hook faulted: boom", None);
        assert_eq!(
            exit_code(TurnReason::Stopped, Some(&faulted)),
            1,
            "{plugin}"
        );
    }
}

/// A plugin that stopped a turn on purpose without saying why in a kind this host
/// knows ended it cleanly, whatever its name.
#[test]
fn an_untagged_or_unknown_stop_exits_clean() {
    assert_eq!(exit_code(TurnReason::Completed, None), 0);
    assert_eq!(exit_code(TurnReason::Stopped, None), 0);
    for stop in [
        stopped_by("budgeting", "budget reached: 2 of 2 requests"),
        tagged(
            "curfew",
            "quiet_hours",
            "quiet hours",
            Some("come back later"),
        ),
    ] {
        assert_eq!(exit_code(TurnReason::Stopped, Some(&stop)), 0, "{stop:?}");
        assert!(stop_lines(TurnReason::Stopped, Some(&stop), true).is_empty());
    }
}

/// A signal and a model error are different outcomes, and a script wrapping
/// `servo run` tells them apart by the code rather than by its stderr.
#[test]
fn an_interrupted_turn_exits_three_and_a_failed_one_exits_one() {
    assert_eq!(exit_code(TurnReason::Interrupted, None), 3);
    assert_eq!(exit_code(TurnReason::Error, None), 1);
}

/// A kind left on a turn that ended another way is no stop: only a turn that ended
/// `Stopped` is the plugin's doing.
#[test]
fn a_stop_kind_only_means_something_on_a_stopped_turn() {
    let limit = tagged("budgeting", StopKind::LIMIT, "reached", Some("raise it"));
    assert_eq!(exit_code(TurnReason::Error, Some(&limit)), 1);
    assert_eq!(exit_code(TurnReason::Interrupted, Some(&limit)), 3);
    assert_eq!(exit_code(TurnReason::Completed, Some(&limit)), 0);
    assert!(stop_lines(TurnReason::Error, Some(&limit), true).is_empty());
}

/// A limit stop says what was reached, which is already worded as the plugin's
/// own, and how to go on in the plugin's own words.
#[test]
fn a_limit_stop_says_its_reason_and_the_hint_it_came_with() {
    let reached = tagged(
        "curfew",
        StopKind::LIMIT,
        "curfew reached: 22:00",
        Some("try again after `06:00`"),
    );
    assert_eq!(
        stop_lines(TurnReason::Stopped, Some(&reached), true),
        [
            "Error: curfew reached: 22:00",
            "Hint: try again after 06:00"
        ]
    );
    let unadvised = tagged("curfew", StopKind::LIMIT, "curfew reached: 22:00", None);
    assert_eq!(
        stop_lines(TurnReason::Stopped, Some(&unadvised), true),
        ["Error: curfew reached: 22:00"]
    );
}

/// The host made this stop, so the host says which plugin it was for and how to
/// go on: the fault's own words name neither.
#[test]
fn a_hook_fault_says_which_plugin_faulted_and_how_to_go_on() {
    let faulted = tagged(
        "guard",
        StopKind::HOOK_FAULT,
        "the hook faulted: the hook panicked: boom",
        None,
    );
    assert_eq!(
        stop_lines(TurnReason::Stopped, Some(&faulted), true),
        [
            "Error: the hook faulted: the hook panicked: boom",
            "Hint: check what the guard plugin reported, then resume the session with servo run -r",
        ]
    );
}

/// A session that is deleted when the run ends cannot be resumed.
#[test]
fn a_run_that_is_not_saved_is_not_told_to_resume() {
    let budget = "raise or remove the limit under budgeting.limits in your config, then \
                  resume the session with servo run -r";
    for (kind, hint, said) in [
        (
            StopKind::HOOK_FAULT,
            None,
            "Hint: check what the guard plugin reported, then run it again",
        ),
        (
            StopKind::LIMIT,
            Some(budget),
            "Hint: raise or remove the limit under budgeting.limits in your config, then run \
             it again",
        ),
        (
            StopKind::LIMIT,
            Some("try again after six"),
            "Hint: try again after six",
        ),
    ] {
        let stop = tagged("guard", kind, "stopped", hint);
        let lines = stop_lines(TurnReason::Stopped, Some(&stop), false);
        assert_eq!(lines, ["Error: stopped", said]);
    }
}

/// No stop, or a turn that ended another way, adds nothing here: each has its own
/// account of itself.
#[test]
fn a_turn_with_no_stop_adds_no_lines() {
    assert!(stop_lines(TurnReason::Stopped, None, true).is_empty());
    assert!(stop_lines(TurnReason::Completed, None, true).is_empty());
}

/// A log that could not be closed over a budget stop is still a budget stop:
/// the failure only outranks a run that would have exited 0.
#[test]
fn a_failure_on_top_of_a_budget_stop_keeps_the_four() {
    let failure = SinkError::new(io::ErrorKind::StorageFull, "no space left on device");
    assert_eq!(report_teardown_failure(Some(&failure), None, false, 4), 4);
    let stopping = Error::Other("2 commands would not stop".to_owned());
    assert_eq!(report_teardown_failure(None, Some(&stopping), false, 4), 4);
}

/// `run` with nothing to do names both ways to give it a task, rather than
/// sending the model an empty prompt and failing somewhere less clear.
#[test]
fn a_task_that_was_not_given_is_refused_with_both_ways_to_give_one() {
    let failure = read_text(Task::Missing, "task", false).expect_err("nothing to run");
    assert!(failure.message().contains("run needs a task"), "{failure}");
    assert!(
        failure.message().contains("-"),
        "the stdin form is the one a script needs: {failure}"
    );
}

/// Whitespace is not a task: the turn it would start is one the model has
/// nothing to do with.
#[test]
fn a_task_that_is_only_space_is_refused() {
    let failure = read_text(Task::Text("  \n\t".to_owned()), "task", false).expect_err("no task");
    assert!(failure.message().contains("the task is empty"), "{failure}");
}

/// The task reaches the model as it was written, leading space included: the
/// text is the person's, and trimming it would be an edit they did not ask for.
#[test]
fn a_task_that_was_given_is_passed_through_untouched() {
    assert_eq!(
        read_text(Task::Text("  say hello".to_owned()), "task", false).expect("a task"),
        "  say hello"
    );
}

/// Only `Gone` names no process, so two of those are one fact; a number on one
/// side and none on the other is never a match.
#[test]
fn two_verdicts_that_name_no_process_are_one_fact() {
    assert!(same_pid(&Reaped::Gone, &Reaped::Gone));
    assert!(!same_pid(&Reaped::Gone, &Reaped::Stopped { pid: 1 }));
    assert!(!same_pid(&Reaped::Stopped { pid: 1 }, &Reaped::Gone));
}

/// A record another executor wrote shares the process executor's format, so
/// it is reaped here too; this group is already gone, so it settles as `Gone`.
/// The verdict is stored before the session is read, because the file it came
/// from is gone by now.
#[test]
fn a_record_from_another_executor_is_settled_and_remembered() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path());
    let (id, session_dir) = indexed_session(&store);
    let locked = store.lock_only(&id).expect("the lock");
    let run = locked.run_dir();
    fs::create_dir_all(&run).expect("the run directory");
    fs::write(
        run.join("5000-0.guard"),
        b"another-executor\t999999999\t1000\n",
    )
    .expect("a record");

    let (left, recovery) = reconcile(&locked);
    let (left_behind, rewrite, unsettled) = (left.left_behind, left.rewrite, left.unsettled);
    assert_eq!(
        left_behind,
        vec![Reaped::Gone],
        "a group another executor recorded and that is already gone settles as Gone"
    );
    assert!(
        rewrite,
        "the outcome file could be read, so it can be written"
    );
    assert!(recovery.is_empty(), "{recovery:?}");
    assert!(!unsettled, "{recovery:?}");
    assert!(
        !run.join("5000-0.guard").exists(),
        "a record the executor settled is deleted"
    );
    assert_eq!(
        locked.pending_reaped().expect("the outcomes"),
        vec![(Reaped::Gone, Some("5000-0.guard".to_owned()))],
        "a process dying before the commit still leaves the verdict for the next resume"
    );
    assert_eq!(locked.dir(), session_dir.as_path());
}

/// A background job's guard is settled by the same resume, including for a
/// descendant session, so a job a killed servo started does not outlive it.
#[test]
fn a_background_guard_is_settled_and_remembered() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path());
    let (id, session_dir) = indexed_session(&store);
    let locked = store.lock_only(&id).expect("the lock");
    let guards = session_dir.join("jobs").join("run");
    fs::create_dir_all(&guards).expect("the jobs directory");
    for name in ["1.guard", "2.guard"] {
        fs::write(guards.join(name), b"another-executor\t999999999\t1000\n").expect("a record");
    }

    let (left, recovery) = reconcile(&locked);
    let (left_behind, rewrite, unsettled) = (left.left_behind, left.rewrite, left.unsettled);
    assert!(
        left_behind.is_empty(),
        "a background verdict is not the foreground command's: {left_behind:?}"
    );
    assert!(rewrite);
    assert!(!unsettled, "{recovery:?}");
    assert!(recovery.is_empty(), "{recovery:?}");
    assert!(!guards.join("1.guard").exists());
    assert!(!guards.join("2.guard").exists());
    assert_eq!(
        locked.pending_reaped().expect("the outcomes"),
        vec![
            (Reaped::Gone, Some("background/job:0".to_owned())),
            (Reaped::Gone, Some("background/job:1".to_owned())),
        ],
        "two gone background guards remain two outcomes in the sidecar"
    );
    let handed = left
        .background
        .expect("the live session takes the reconciled service and report");
    assert_eq!(
        handed.reconciliation().reaped,
        vec![Reaped::Gone, Reaped::Gone]
    );
}

/// A record that does not parse names no group that can be signalled or shown
/// to be gone, so it is dropped — and the resume says so instead of leaving a
/// command that may still be running unmentioned.
#[test]
fn a_record_that_does_not_parse_is_dropped_and_named() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path());
    let (id, _session_dir) = indexed_session(&store);
    let locked = store.lock_only(&id).expect("the lock");
    let run = locked.run_dir();
    fs::create_dir_all(&run).expect("the run directory");
    fs::write(run.join("5000-0.guard"), b"not a record\n").expect("a record");

    let (left, recovery) = reconcile(&locked);
    let (left_behind, unsettled) = (left.left_behind, left.unsettled);
    assert!(left_behind.is_empty(), "{left_behind:?}");
    assert!(
        unsettled,
        "a record that could not be settled leaves a command possibly running"
    );
    assert_eq!(recovery.len(), 1, "{recovery:?}");
    assert!(
        recovery[0].message.contains("could not be parsed"),
        "{recovery:?}"
    );
    assert!(!run.join("5000-0.guard").exists(), "the record is dropped");
}

/// A store that cannot take one verdict cannot take the rest either, so the
/// pass stops where it is: the records it never reached stay on disk for the
/// next resume instead of being settled into nothing, and the person is told a
/// command may still be running.
#[test]
fn a_verdict_that_cannot_be_stored_stops_the_pass_and_says_so() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path());
    let (id, session_dir) = indexed_session(&store);
    let locked = store.lock_only(&id).expect("the lock");
    let run = locked.run_dir();
    fs::create_dir_all(&run).expect("the run directory");
    for ordinal in 0..2 {
        fs::write(
            run.join(format!("5000-{ordinal}.guard")),
            b"another-executor\t4242\t1000\n",
        )
        .expect("a record");
    }
    fs::set_permissions(
        &session_dir,
        std::os::unix::fs::PermissionsExt::from_mode(0o500),
    )
    .expect("a session directory that takes no new file");

    let (left, recovery) = reconcile(&locked);
    let (left_behind, unsettled) = (left.left_behind, left.unsettled);
    fs::set_permissions(
        &session_dir,
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .expect("restore the directory");

    assert_eq!(
        left_behind.len(),
        1,
        "the pass stops after the verdict it could not store"
    );
    assert!(unsettled, "{recovery:?}");
    assert_eq!(recovery.len(), 1, "{recovery:?}");
    assert!(
        recovery[0].message.contains("could not be stored"),
        "{recovery:?}"
    );
    assert_eq!(
        fs::read_dir(&run).expect("the run directory").count(),
        1,
        "the record the pass never reached is left for the next resume"
    );
}

#[test]
fn a_stopped_or_failed_turn_does_not_keep_waiting_for_wakes() {
    assert_eq!(
        end_reason(TurnReason::Completed),
        servo_agent_plugin_sdk::EndReason::Completed
    );
    assert_eq!(
        end_reason(TurnReason::Stopped),
        servo_agent_plugin_sdk::EndReason::Completed
    );
    assert_eq!(
        end_reason(TurnReason::Interrupted),
        servo_agent_plugin_sdk::EndReason::Interrupted
    );
    assert_eq!(
        end_reason(TurnReason::Error),
        servo_agent_plugin_sdk::EndReason::Error
    );
}

#[test]
fn background_sidecar_verdicts_round_trip_as_background() {
    let foreground = vec![(Reaped::Stopped { pid: 1 }, Some("5000-0.guard".to_owned()))];
    let background = vec![(
        Reaped::Unverified {
            pid: 2,
            reason: "unreadable".to_owned(),
        },
        None,
    )];
    let encoded = encode_pending(&foreground, &background);
    assert_eq!(
        encoded[1].1.as_deref(),
        Some("background/job:0"),
        "background entries carry a private marker"
    );
    assert_eq!(split_pending(encoded), (foreground, background));
}

#[test]
fn a_background_failure_does_not_mark_the_foreground_unsettled() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path());
    let (_id, session_dir) = indexed_session(&store);
    let locked = store.lock_only(&_id).expect("the lock");
    let guards = session_dir.join("jobs").join("run");
    fs::create_dir_all(&guards).expect("the jobs directory");
    fs::write(guards.join("1.guard"), b"not a record\n").expect("a record");

    let (left, recovery) = reconcile(&locked);
    let (left_behind, unsettled) = (left.left_behind, left.unsettled);
    assert!(left_behind.is_empty(), "{left_behind:?}");
    assert!(
        !unsettled,
        "a background failure cannot claim the foreground command is unknown: {recovery:?}"
    );
    assert!(
        recovery
            .iter()
            .any(|line| line.message.contains("background")),
        "{recovery:?}"
    );
}

/// A chat-completions endpoint that answers each request with the next of
/// `replies`, hanging up after it, and counts what it was asked. A reply of
/// `None` is never answered.
pub(crate) fn model(replies: Vec<Option<(u16, String)>>) -> (String, Arc<Mutex<Vec<String>>>) {
    use std::io::{BufRead as _, Read as _, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let url = format!("http://{}/v1", listener.local_addr().expect("an address"));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let record = asked.clone();
    std::thread::spawn(move || {
        let mut unanswered = Vec::new();
        for reply in replies {
            let (stream, _) = listener.accept().expect("a request");
            let mut reader = std::io::BufReader::new(stream);
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).expect("a header");
                if line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().expect("a length");
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).expect("the body");
            record
                .lock()
                .expect("the requests")
                .push(String::from_utf8(body).expect("JSON"));
            let Some((status, body)) = reply else {
                unanswered.push(reader);
                continue;
            };
            write!(
                reader.get_mut(),
                "HTTP/1.1 {status} X\r\ncontent-type: text/event-stream\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
            .expect("a reply");
        }
        // Kept open for as long as the test runs.
        std::thread::sleep(std::time::Duration::from_secs(30));
    });
    (url, asked)
}

/// A whole streamed reply saying `text`.
pub(crate) fn says(text: &str) -> Option<(u16, String)> {
    let delta = serde_json::json!({"choices": [{"index": 0, "delta": {"content": text}}]});
    let finish =
        serde_json::json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]});
    Some((
        200,
        format!("data: {delta}\n\ndata: {finish}\n\ndata: [DONE]\n\n"),
    ))
}

/// A reply the client does not retry.
fn refuses() -> Option<(u16, String)> {
    Some((400, String::new()))
}

/// A run's session on the model at `url`, opened the way `run` opens one.
struct Held {
    manager: Manager,
    session: Arc<dyn SessionHandle>,
    sink: StreamSink,
    cancel: CancellationToken,
    _dir: tempfile::TempDir,
}

impl Held {
    async fn on(url: &str) -> Self {
        let dir = tempfile::tempdir().expect("temp");
        let base = fs::canonicalize(dir.path()).expect("canonical");
        let config = serde_json::json!({
            // A title is a request of its own, which the endpoint is not told of.
            "session": {"auto_title": false},
            "model": {"default": "local/test"},
            "providers": {
                "local": {"base_url": url, "api_key_env": "PATH", "api": "chat_completions"}
            }
        })
        .to_string();
        let manager = Manager::with_policy(servo_agent_core::ProjectConfigPolicy::RequireTrust);
        let relay = Arc::new(RelaySink::default());
        let opening = crate::assemble::Opening {
            store: SessionStore::new(base.join("store")),
            cwd: base.to_string_lossy().into_owned(),
            locked: None,
            left: crate::run::LeftRunning::nothing(),
            recovery: Vec::new(),
            skipped: Vec::new(),
            descendants: Vec::new(),
        };
        let session = manager
            .create_prepared(
                opening,
                crate::assemble::tests::prepared_with(&base, &config),
                fresh(WorktreeChoice::Off),
                OpenOptions::headless().with_forward(relay),
                |_| panic!("nothing is prepared again"),
            )
            .await
            .expect("a session")
            .session;
        Self {
            manager,
            session,
            sink: StreamSink::new(
                Mode::Jsonl,
                true,
                crate::hint::Context {
                    provider: "local".to_owned(),
                    api: "chat_completions".to_owned(),
                    base_url: url.to_owned(),
                    key: crate::hint::KeyHint::Env("PATH".to_owned()),
                },
                &Theme::default(),
            ),
            cancel: CancellationToken::new(),
            _dir: dir,
        }
    }

    fn conversation(&self) -> Conversation<'_> {
        Conversation {
            manager: &self.manager,
            session: &self.session,
            sink: &self.sink,
            cancel: &self.cancel,
            draws: false,
            saved: true,
        }
    }

    /// Hold the task's turn and then one for each of `wakes`.
    async fn hold(&self, wakes: usize, waiting: bool) -> Finished {
        let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
        for _ in 0..wakes {
            send.send(wake()).expect("open");
        }
        self.hold_with(&mut receive, || waiting).await
    }

    async fn hold_with(
        &self,
        hears: &mut UnboundedReceiver<Heard>,
        waiting: impl Fn() -> bool,
    ) -> Finished {
        tokio::time::timeout(
            std::time::Duration::from_secs(20),
            self.conversation()
                .hold(Some(Input::new("do it")), hears, waiting),
        )
        .await
        .expect("the conversation ends")
    }
}

fn wake() -> Heard {
    Heard::Wake(BackgroundWakeEvent::new(Vec::new()))
}

fn finished(code: u8, reason: EndReason) -> Finished {
    Finished {
        code,
        reason,
        named: false,
    }
}

#[tokio::test]
async fn a_task_that_is_answered_ends_the_run_clean() {
    let (url, asked) = model(vec![says("done")]);
    let held = Held::on(&url).await;

    assert_eq!(held.hold(0, false).await, finished(0, EndReason::Completed));
    assert_eq!(asked.lock().expect("the requests").len(), 1);
}

#[tokio::test]
async fn a_settled_job_is_heard_in_a_developer_turn_of_its_own() {
    let (url, asked) = model(vec![says("armed"), says("seen")]);
    let held = Held::on(&url).await;

    assert_eq!(held.hold(1, false).await, finished(0, EndReason::Completed));

    let asked = asked.lock().expect("the requests");
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(asked[1].contains("developer"), "{}", asked[1]);
}

/// A wake stops being waited for by being heard, so one can be on its way to the run
/// at the very moment nothing is waited for any more.
#[tokio::test]
async fn a_job_that_settles_as_the_run_looks_is_still_heard() {
    let (url, asked) = model(vec![says("armed"), says("seen")]);
    let held = Held::on(&url).await;
    let (send, mut hears) = tokio::sync::mpsc::unbounded_channel();
    let send = std::cell::Cell::new(Some(send));

    let ended = held
        .hold_with(&mut hears, || {
            if let Some(send) = send.take() {
                send.send(wake()).expect("open");
            }
            false
        })
        .await;
    assert_eq!(ended, finished(0, EndReason::Completed));
    assert_eq!(asked.lock().expect("the requests").len(), 2);
}

#[tokio::test]
async fn an_answer_a_turn_has_read_already_starts_no_other() {
    let (url, asked) = model(vec![says("done"), says("never")]);
    let held = Held::on(&url).await;
    let (send, mut hears) = tokio::sync::mpsc::unbounded_channel();
    send.send(Heard::Answer).expect("open");

    assert_eq!(
        held.hold_with(&mut hears, || false).await,
        finished(0, EndReason::Completed)
    );
    assert_eq!(asked.lock().expect("the requests").len(), 1);
}

#[tokio::test]
async fn a_failed_turn_exits_one_and_hears_no_wake() {
    let (url, asked) = model(vec![refuses(), says("never")]);
    let held = Held::on(&url).await;

    assert_eq!(held.hold(1, true).await, finished(1, EndReason::Error));
    assert_eq!(asked.lock().expect("the requests").len(), 1);
}

#[tokio::test]
async fn a_run_interrupted_before_its_turn_is_answered_exits_three() {
    let (url, _) = model(vec![None]);
    let held = Held::on(&url).await;
    held.cancel.cancel();

    assert_eq!(
        held.hold(0, false).await,
        finished(3, EndReason::Interrupted)
    );
}

#[tokio::test]
async fn an_interrupt_while_waiting_for_a_job_exits_three() {
    let (url, _) = model(vec![says("armed")]);
    let held = Held::on(&url).await;
    let cancel = held.cancel.clone();
    let session = held.session.clone();
    tokio::spawn(async move {
        session.wait_idle().await.ok();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        cancel.cancel();
    });

    assert_eq!(
        held.hold(0, true).await,
        finished(3, EndReason::Interrupted)
    );
}

#[test]
fn the_first_ctrl_c_interrupts_and_the_second_leaves() {
    let mut seen = false;
    assert_eq!(on_ctrl_c(&mut seen), CtrlC::Interrupt);
    assert_eq!(on_ctrl_c(&mut seen), CtrlC::Exit);
}

#[test]
fn a_run_a_bash_tool_started_does_not_follow_the_worktree_setting() {
    use crate::args::Access;
    assert_eq!(
        worktree_choice(WorktreeChoice::Auto, Access::AgentBash),
        WorktreeChoice::Off
    );
    assert_eq!(
        worktree_choice(WorktreeChoice::Auto, Access::Human),
        WorktreeChoice::Auto
    );
    let named = WorktreeChoice::New(Some("fix".to_owned()));
    assert_eq!(worktree_choice(named.clone(), Access::Human), named);
    assert_eq!(
        worktree_choice(WorktreeChoice::Off, Access::Human),
        WorktreeChoice::Off
    );
}

/// A run's new session in `dir`, with `worktree.auto` on and `worktree` as the
/// rest of that block.
async fn auto_placed(
    dir: &std::path::Path,
    store: SessionStore,
    mut worktree: serde_json::Value,
) -> Result<crate::manager::Assembled, crate::manager::Unopened> {
    worktree["auto"] = serde_json::Value::Bool(true);
    let config = serde_json::json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {"base_url": "https://api.example.test/v1", "api_key_env": "PATH"}
        },
        "worktree": worktree
    })
    .to_string();
    let opening = crate::assemble::Opening {
        store,
        cwd: dir.to_string_lossy().into_owned(),
        locked: None,
        left: crate::run::LeftRunning::nothing(),
        recovery: Vec::new(),
        skipped: Vec::new(),
        descendants: Vec::new(),
    };
    Manager::with_policy(servo_agent_core::ProjectConfigPolicy::RequireTrust)
        .placing_at_once()
        .create_prepared(
            opening,
            crate::assemble::tests::prepared_with(dir, &config),
            fresh(WorktreeChoice::Auto),
            OpenOptions::headless(),
            |_| panic!("nothing is prepared again"),
        )
        .await
}

#[tokio::test]
async fn a_run_with_nowhere_to_move_stays_and_says_why() {
    let dir = tempfile::tempdir().expect("temp");
    let base = fs::canonicalize(dir.path()).expect("canonical");

    let opened = auto_placed(
        &base,
        SessionStore::new(base.join("store")),
        serde_json::json!({}),
    )
    .await
    .expect("kept");

    assert!(
        opened.notes.join(" ").contains("is not in a git checkout"),
        "{:?}",
        opened.notes
    );
}

#[tokio::test]
async fn a_run_whose_worktree_cannot_be_made_stores_no_session() {
    let dir = tempfile::tempdir().expect("temp");
    let base = fs::canonicalize(dir.path()).expect("canonical");
    let repo = base.join("proj");
    crate::worktree::testing::repository(&repo, false);
    let blocked = base.join("trees");
    fs::write(&blocked, "a file where the root should be").expect("block the root");
    let store = SessionStore::new(base.join("store"));

    let Err(unopened) =
        auto_placed(&repo, store.clone(), serde_json::json!({"root": blocked})).await
    else {
        panic!("refused");
    };
    let fail = unopened.into_fail();

    assert!(fail.to_string().contains("could not create"), "{fail}");
    assert!(store.list(None).expect("a listing").entries.is_empty());
}

/// A send the session refuses, or a wait it cannot answer, is the run's failure
/// and not a failure to start one.
#[tokio::test]
async fn a_turn_the_session_would_not_take_fails_the_run() {
    let (url, _) = model(Vec::new());
    let held = Held::on(&url).await;
    let refused = Error::Invalid("this session takes no files".to_owned());

    assert_eq!(
        held.conversation().failed(Some(refused)),
        finished(1, EndReason::Error)
    );
}

/// A throwaway home whose user config asks the model at `url`.
fn home_asking(url: &str) -> crate::tests::ThrowawayHome {
    let home = crate::tests::ThrowawayHome::new();
    point_at(&home, url);
    home
}

fn point_at(home: &crate::tests::ThrowawayHome, url: &str) {
    home.write(
        "home/.servo/config.json",
        &serde_json::json!({
            "model": {"default": "local/m"},
            "providers": {"local": {
                "base_url": url,
                "api": "chat_completions",
                "api_key_env": "RUN_TEST_KEY"
            }}
        })
        .to_string(),
    );
}

const KEY: [(&str, &str); 1] = [("RUN_TEST_KEY", "k")];

/// More replies than any of these runs has turns: a new session also asks for a
/// title, at a moment of its own choosing, and every request has to be answered.
const TO_SPARE: usize = 8;

#[test]
fn a_run_prints_the_models_answer_and_exits_zero() {
    let (url, asked) = model(vec![says("the answer is forty-two"); TO_SPARE]);
    let home = home_asking(&url);

    let ran = home
        .servo_with(&["run", "what is the answer"], &KEY, "")
        .exits(0);

    assert!(
        ran.stdout.contains("the answer is forty-two"),
        "{}\n{}",
        ran.stdout,
        ran.stderr
    );
    let asked = asked.lock().expect("requests");
    assert!(asked.iter().any(|body| body.contains("what is the answer")));
}

#[test]
fn a_task_of_a_dash_is_read_from_stdin() {
    let (url, asked) = model(vec![says("ok"); TO_SPARE]);
    let home = home_asking(&url);

    home.servo_with(&["run", "-"], &KEY, "piped-in task text\n")
        .exits(0);

    let asked = asked.lock().expect("requests");
    assert!(asked.iter().any(|body| body.contains("piped-in task text")));
}

#[test]
fn a_json_run_streams_one_event_per_line_up_to_the_finished_turn() {
    let (url, _) = model(vec![says("done"); TO_SPARE]);
    let home = home_asking(&url);

    let ran = home.servo_with(&["run", "--json", "go"], &KEY, "").exits(0);

    let events: Vec<serde_json::Value> = ran
        .stdout
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).unwrap_or_else(|_| panic!("not JSON: {line}")))
        .collect();
    let finished = events
        .iter()
        .find(|event| event["type"] == "turn.finished")
        .unwrap_or_else(|| panic!("no finished turn in {}", ran.stdout));
    assert_eq!(finished["reason"], "completed");
}

/// Nobody sits at a run, so whoever reads its events gets no word of what a person would
/// be told, however the run ends.
#[test]
fn a_json_run_never_asks_for_its_owners_attention() {
    for (reply, code) in [(says("done"), 0), (refuses(), 1)] {
        let (url, _) = model(vec![reply; TO_SPARE]);
        let home = home_asking(&url);
        let ran = home
            .servo_with(&["run", "--json", "go"], &KEY, "")
            .exits(code);
        assert!(ran.stdout.contains("\"turn.finished\""), "{}", ran.stdout);
        assert!(!ran.stdout.contains("session.attention"), "{}", ran.stdout);
    }
}

#[test]
fn a_resumed_run_continues_the_conversation_it_left() {
    // A server each: a run can exit with its title request half sent, and one
    // server would still be reading that when the next run's turn arrives.
    let (first_url, _) = model(vec![says("noted"); TO_SPARE]);
    let (second_url, asked) = model(vec![says("noted"); TO_SPARE]);
    let home = home_asking(&first_url);

    home.servo_with(&["run", "remember the word pelican"], &KEY, "")
        .exits(0);
    point_at(&home, &second_url);
    home.servo_with(&["run", "--resume", "which word"], &KEY, "")
        .exits(0);

    let asked = asked.lock().expect("requests");
    let resumed = asked
        .iter()
        .find(|body| body.contains("which word"))
        .expect("the resumed turn asked the model");
    assert!(resumed.contains("pelican"), "{resumed}");
    assert!(resumed.contains("noted"), "{resumed}");
}

#[test]
fn a_run_without_streaming_asks_for_and_prints_one_whole_reply() {
    let whole = serde_json::json!({"choices": [{"index": 0, "finish_reason": "stop",
        "message": {"role": "assistant", "content": "all at once"}}]});
    let (url, asked) = model(vec![Some((200, whole.to_string())); TO_SPARE]);
    let home = home_asking(&url);

    let ran = home
        .servo_with(&["run", "--no-stream", "go"], &KEY, "")
        .exits(0);

    assert_eq!(
        ran.stdout.matches("all at once").count(),
        1,
        "{}",
        ran.stdout
    );
    let asked = asked.lock().expect("requests");
    assert!(
        asked.iter().any(|body| body.contains("\"stream\":false")),
        "{asked:?}"
    );
}

#[test]
fn a_request_the_model_refuses_fails_the_run() {
    let (url, _) = model(vec![refuses(); TO_SPARE]);
    let home = home_asking(&url);

    let ran = home.servo_with(&["run", "go"], &KEY, "").exits(1);

    assert!(ran.stderr.contains("400"), "{}", ran.stderr);
}

#[test]
fn a_run_with_nothing_to_do_asks_the_model_nothing() {
    let (url, asked) = model(vec![says("unused")]);
    let home = home_asking(&url);

    let empty = home.servo_with(&["run", "-"], &KEY, "  \n").exits(2);
    assert!(
        empty.stderr.contains("the task is empty"),
        "{}",
        empty.stderr
    );
    let missing = home
        .servo_with(&["run", "--attach", "gone.png", "look"], &KEY, "")
        .exits(2);
    assert!(missing.stderr.contains("gone.png"), "{}", missing.stderr);
    let directory = home
        .servo_with(&["run", "--attach", ".", "look"], &KEY, "")
        .exits(2);
    assert!(
        directory.stderr.contains("is not a file"),
        "{}",
        directory.stderr
    );

    assert!(asked.lock().expect("requests").is_empty());
}

#[test]
fn a_run_ended_for_want_of_permission_has_a_code_and_a_way_on() {
    let mut stop = StoppedBy::new(
        "permissions".to_owned(),
        "`git push` needs the user's permission".to_owned(),
    );
    stop.kind = Some(StopKind::new(StopKind::PERMISSION));
    stop.hint = Some("change the entry or mode that asked for it".to_owned());

    assert_eq!(exit_code(TurnReason::Stopped, Some(&stop)), 5);
    let lines = stop_lines(TurnReason::Stopped, Some(&stop), true).join("\n");
    assert!(lines.contains("needs the user's permission"), "{lines}");
    assert!(lines.contains("change the entry or mode"), "{lines}");
}

#[test]
fn what_a_run_went_without_is_listed_under_one_warning() {
    assert!(refused_lines(&[]).is_empty());

    let one = refused_lines(&["npm install (permission mode manual)".to_owned()]).join("\n");
    assert!(one.contains("1 command needed permission"), "{one}");
    assert!(
        one.contains("  npm install (permission mode manual)"),
        "{one}"
    );

    let two = refused_lines(&["a".to_owned(), "b".to_owned()]).join("\n");
    assert!(two.contains("2 commands needed permission"), "{two}");
    assert!(two.contains("change the entry or mode"), "{two}");
}

#[test]
fn only_a_run_a_session_with_permissions_started_asks_it_for_them() {
    let env = |vars: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| std::ffi::OsString::from(value))
        }
    };
    let marked = env(&[("SERVO_PERMISSIONS", "1")]);
    assert!(
        caller_permissions(Access::Human, None, marked)
            .expect("a person's run")
            .is_none()
    );
    assert!(
        caller_permissions(Access::AgentBash, None, env(&[]))
            .expect("a session that sets none")
            .is_none()
    );

    // A caller with permissions that cannot be asked is not a caller with none.
    assert!(caller_permissions(Access::AgentBash, None, marked).is_err());
    let gone = env(&[
        ("SERVO_PERMISSIONS", "1"),
        ("SERVO_SOCKET", "/nowhere/servo.sock"),
        ("SERVO_TOKEN", "t"),
    ]);
    let refused = caller_permissions(Access::AgentBash, Some(PermissionMode::Manual), gone);
    assert!(refused.is_err());
}

/// What a definition says about a worktree, what the command line says, and who is
/// asking each have their say, in that order from last to first.
#[test]
fn a_definition_decides_the_worktree_where_the_command_line_does_not() {
    let plain = ChildSpec::new("");
    let working = ChildSpec::new("").with_workspace(AgentWorkspace::Own);
    let reading = ChildSpec::new("").with_read_only(true);
    let named = || WorktreeChoice::New(Some("fix".to_owned()));
    for (spec, choice, access, expected) in [
        (
            &plain,
            WorktreeChoice::Auto,
            Access::Human,
            Some(WorktreeChoice::Auto),
        ),
        (&plain, named(), Access::Human, Some(named())),
        (
            &working,
            WorktreeChoice::Auto,
            Access::Human,
            Some(WorktreeChoice::New(None)),
        ),
        (
            &working,
            WorktreeChoice::Off,
            Access::Human,
            Some(WorktreeChoice::Off),
        ),
        (&working, named(), Access::Human, Some(named())),
        // A file is no way around what a bash tool call may not ask for.
        (&working, WorktreeChoice::Auto, Access::AgentBash, None),
        (
            &working,
            WorktreeChoice::Off,
            Access::AgentBash,
            Some(WorktreeChoice::Off),
        ),
        (
            &reading,
            WorktreeChoice::Auto,
            Access::Human,
            Some(WorktreeChoice::Off),
        ),
        (&reading, named(), Access::Human, None),
    ] {
        let settled = defined_worktree(spec, choice.clone(), access);
        assert_eq!(settled.ok(), expected, "{choice:?} for {access:?}");
    }
}

fn schema_for(value: &serde_json::Value) -> AnswerSchema {
    let dir = tempfile::tempdir().expect("temp");
    let path = dir.path().join("schema.json");
    fs::write(&path, value.to_string()).expect("a schema");
    AnswerSchema::read(&crate::answer::SchemaSource::File(path))
        .unwrap_or_else(|fail| panic!("{fail}"))
}

#[test]
fn a_misfit_is_said_with_its_reasons_and_the_answer() {
    let result = AnswerResult::misfit(
        vec![AnswerError::new("/n", "want number\u{1b}[31m")],
        "{\"n\": \"x\u{202e}\"}",
    );
    let lines = misfit_lines(&result, false);
    assert!(lines[0].contains("the answer does not fit --output-schema"));
    assert_eq!(lines[1], "  at /n: want number");
    assert_eq!(lines[2..], ["the answer was:", "{\"n\": \"x\"}"]);
    assert_eq!(
        misfit_lines(&result, true).len(),
        2,
        "the log on stdout has the answer"
    );
    let silent = AnswerResult::misfit(vec![AnswerError::new("", "nothing")], "");
    assert_eq!(misfit_lines(&silent, false).len(), 2);
    assert!(misfit_lines(&AnswerResult::fits(true.into()), false).is_empty());
}

/// `12` is a number, and so is what is left of `123` when it is cut off.
#[tokio::test]
async fn a_reply_that_was_cut_off_is_no_answer_even_when_it_fits() {
    use servo_agent_core::EventSink as _;
    let schema = schema_for(&serde_json::json!({"type": "integer"}));
    let (url, _) = model(Vec::new());
    let held = Held::on(&url).await;
    assert!(checked(&schema, &reply("12"), held.sink.cut_short()).valid);

    let truncated = servo_agent_plugin_sdk::CommittedPayload::Warning {
        code: "truncated".to_owned(),
        message: "the reply was cut off".to_owned(),
        hint: None,
    };
    held.sink
        .write(servo_agent_plugin_sdk::Event::committed(
            1, "now", truncated,
        ))
        .expect("written");
    let result = checked(&schema, &reply("12"), held.sink.cut_short());
    assert!(!result.valid);
    assert_eq!(result.answer.as_deref(), Some("12"));
}

/// What is left of it fits, and is not what the model answered.
#[tokio::test]
async fn an_answer_that_had_a_secret_is_none() {
    let schema = schema_for(&serde_json::json!({"type": "object"}));
    let (url, _) = model(Vec::new());
    let held = Held::on(&url).await;
    let left = r#"{"key":"[redacted]"}"#;
    assert!(checked(&schema, &reply(left), held.sink.cut_short()).valid);
    let result = checked(&schema, &LastReply::new(left, true), held.sink.cut_short());
    assert!(!result.valid);
    assert_eq!(result.answer.as_deref(), Some(left));
    assert!(result.errors[0].message.contains("a secret"));
}

fn reply(text: &str) -> LastReply {
    LastReply::new(text, false)
}

/// Every write to it fails.
struct Full;

impl Write for Full {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("no space left"))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// An escape stands for the same character, so a parser reads what the model wrote.
#[test]
fn the_answer_is_printed_whole_and_safe_for_a_terminal() {
    let mut out = Vec::new();
    write_answer(&mut out, "\n{\"a\": \"x\u{202e}y\"}\n").expect("written");
    let printed = String::from_utf8(out).expect("UTF-8");
    assert_eq!(printed, "{\"a\": \"x\\u202ey\"}\n");
}

#[test]
fn a_run_whose_answer_was_not_written_does_not_end_clean() {
    let written = write_answer(&mut Full, "{}").map_err(|error| error.to_string());
    assert_eq!(written, Err("no space left".to_owned()));
    assert_eq!(delivered(written), 1);
    assert_eq!(delivered(Ok(())), 0);
}

#[tokio::test]
async fn a_write_nobody_reads_ends_when_the_run_is_interrupted() {
    let cancel = CancellationToken::new();
    let written = unless_cancelled(|| Ok(()), &cancel).await;
    assert!(written.is_some_and(|written| written.is_ok()));

    let (_held, never) = std::sync::mpsc::channel::<()>();
    cancel.cancel();
    let stuck = move || never.recv().map_err(std::io::Error::other);
    assert!(unless_cancelled(stuck, &cancel).await.is_none());
}

#[tokio::test]
async fn the_clock_cancels_a_run_when_its_time_is_up() {
    let cancel = CancellationToken::new();
    let clock = super::Clock::start(std::time::Duration::from_millis(1), cancel.clone());
    cancel.cancelled().await;
    assert!(clock.stop());
}

#[tokio::test]
async fn the_clock_takes_no_credit_for_a_run_that_something_else_ended() {
    let hour = std::time::Duration::from_secs(3600);
    let cancel = CancellationToken::new();
    let stopped_first = super::Clock::start(hour, cancel.clone());
    assert!(!stopped_first.stop(), "the run ended in time");
    assert!(!cancel.is_cancelled());

    let interrupted = super::Clock::start(std::time::Duration::from_millis(1), cancel.clone());
    cancel.cancel();
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    assert!(!interrupted.stop(), "it was interrupted before its time");
}

#[test]
fn a_time_limit_says_how_to_go_on() {
    let [said, hint] = super::time_lines("30m", true);
    assert!(
        said.contains("time limit reached: 30m, the limit on this run"),
        "{said}"
    );
    assert!(hint.contains("servo run -r"), "{hint}");
    let [_, hint] = super::time_lines("30m", false);
    assert!(hint.contains("run it again"), "{hint}");
    assert!(!hint.contains("servo run -r"), "{hint}");
}

/// What is piped in beside a task, read from `bytes`.
fn piped(bytes: &[u8]) -> Result<Option<String>, Fail> {
    read_piped(bytes, LARGEST_INPUT, STILL_READING)
}

#[test]
fn piped_input_follows_the_task_as_what_it_is() {
    let input = piped(b"one\ntwo\n").expect("text").expect("some of it");
    assert_eq!(
        with_piped("review this", &input),
        "review this\n\n<stdin>\none\ntwo\n</stdin>"
    );
}

/// `</dev/null`, and a command that printed nothing, are the same as no pipe.
#[test]
fn empty_piped_input_adds_nothing() {
    assert_eq!(piped(b"").expect("nothing"), None);
    assert_eq!(piped(b" \n\n").expect("nothing"), None);
}

#[test]
fn piped_input_that_is_not_text_or_is_too_large_is_refused_with_another_way_in() {
    let most = vec![b'a'; LARGEST_INPUT];
    assert_eq!(
        piped(&most)
            .expect("the limit itself")
            .map(|text| text.len()),
        Some(LARGEST_INPUT)
    );
    for (bytes, why) in [
        (vec![b'a'; LARGEST_INPUT + 1], "over 1 MiB"),
        (vec![0xff, 0xfe], "not text"),
        (b"a\0b".to_vec(), "not text"),
    ] {
        let failure = piped(&bytes).expect_err("refused");
        assert!(failure.message().contains(why), "{failure}");
        assert!(failure.message().contains("--attach"), "{failure}");
        assert!(failure.message().contains("a file"), "{failure}");
    }
}
