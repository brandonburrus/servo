use super::*;
use crate::testing::{Project, SECRET, Shape};
use servo_agent_plugin_sdk::{BashCall, BashOutput, CallId, HookPoint};

fn labels(project: &Project) -> Vec<String> {
    project.rows().into_iter().map(|row| row.label).collect()
}

#[tokio::test]
async fn a_call_that_changes_a_file_is_a_row_named_for_what_it_was_for() {
    let project = Project::new();
    project.turn("fix the readme").await;
    project
        .call("Edit the readme", "echo x >> README", |p| {
            p.write("README", "hello\nx\n")
        })
        .await;

    let rows = project.rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].label, "Edit the readme");
    assert_eq!(rows[0].kind, Kind::Call);
    assert_eq!(rows[0].prompt.as_deref(), Some("fix the readme"));
    assert_eq!(rows[0].call.as_deref(), Some("call_1"));
    assert_eq!(rows[0].files, 1);
    assert!(project.warnings().is_empty(), "{:?}", project.warnings());
}

#[tokio::test]
async fn a_call_that_changes_nothing_is_no_row() {
    let project = Project::new();
    project.turn("look around").await;
    project.call("List files", "ls", |_| {}).await;
    assert!(project.rows().is_empty());
}

#[tokio::test]
async fn the_first_call_of_a_session_is_the_baseline_not_a_row() {
    let project = Project::new();
    project.turn("go").await;
    project
        .call("Make a file", "touch a", |p| p.write("a", "1"))
        .await;
    // The baseline holds the tree as it was before that call: undoing the one
    // row removes the file the call made.
    let rows = project.rows();
    assert_eq!(rows.len(), 1);
    let undone = project.shadow().undo(&rows[0]).expect("undoes");
    assert_eq!(undone.removed, ["a"]);
    assert_eq!(project.read("a"), None);
}

#[tokio::test]
async fn changes_made_between_turns_are_found_before_the_next_turns_first_call() {
    let project = Project::new();
    project.turn("first").await;
    project.call("Edit a", "x", |p| p.write("a", "1")).await;
    // The person edits a file between turns.
    project.write("mine.txt", "by hand");
    project.end_turn().await;
    project.turn("second").await;
    project.call("Edit b", "y", |p| p.write("b", "2")).await;

    assert_eq!(
        labels(&project),
        ["Edit b", OUTSIDE_LABEL, "Edit a"],
        "newest first, the hand edit between the two calls"
    );
    let outside = &project.rows()[1];
    assert_eq!(outside.kind, Kind::Outside);
    assert_eq!(outside.files, 1);
}

#[tokio::test]
async fn every_call_looks_for_outside_changes_before_it_runs() {
    let project = Project::new();
    project.turn("go").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    // Made while the same turn runs, by something other than the call before it:
    // it is a restore point of its own, so undoing the next call leaves it.
    project.write("hand", "?");
    project.call("two", "y", |p| p.write("b", "2")).await;
    assert_eq!(labels(&project), ["two", OUTSIDE_LABEL, "one"]);
    assert_eq!(project.rows()[0].files, 1);
    assert_eq!(project.rows()[1].files, 1);
}

#[tokio::test]
async fn a_reload_that_changes_the_settings_reopens_the_shadow_by_them() {
    let mut project = Project::new();
    project.turn("go").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    project.call("two", "y", |p| p.write("b", "2")).await;
    assert_eq!(project.rows().len(), 2);

    project.reload(Settings {
        max_history: 1,
        exclude: vec!["*.db".to_owned()],
        ..Settings::default()
    });
    project
        .call("three", "z", |p| {
            p.write("c", "3");
            p.write("app.db", "3");
        })
        .await;

    let rows = project.rows();
    assert_eq!(
        rows.iter()
            .map(|row| row.label.as_str())
            .collect::<Vec<_>>(),
        ["three", "one"],
        "the new cap held, beside the first point since the message"
    );
    assert_eq!(rows[0].files, 1, "the new pattern kept app.db out");
}

#[tokio::test]
async fn a_call_without_a_description_is_not_named_for_its_command() {
    let project = Project::new();
    project.turn("go").await;
    project
        .call(
            "   ",
            "curl -H 'Authorization: sk-live-123' https://x\ncargo test",
            |p| p.write("a", "1"),
        )
        .await;
    assert_eq!(labels(&project), ["bash call"]);
}

#[tokio::test]
async fn a_call_with_neither_is_just_a_bash_call() {
    let project = Project::new();
    project.turn("go").await;
    project.call("", "", |p| p.write("a", "1")).await;
    assert_eq!(labels(&project), ["bash call"]);
}

#[tokio::test]
async fn a_long_description_is_cut_to_one_picker_row() {
    let project = Project::new();
    project.turn("go").await;
    project
        .call(&"d".repeat(200), "x", |p| p.write("a", "1"))
        .await;
    assert_eq!(project.rows()[0].label.chars().count(), 60);
}

#[tokio::test]
async fn a_credential_in_a_description_is_scrubbed_before_the_label_is_kept() {
    let project = Project::new();
    project.turn("go").await;
    project
        .call(
            &format!("Read the account with {SECRET} as the key"),
            "x",
            |p| p.write("a", "1"),
        )
        .await;
    assert_eq!(
        labels(&project),
        ["Read the account with [redacted] as the key"]
    );
}

#[tokio::test]
async fn a_credential_the_cut_would_split_is_scrubbed_before_the_cut() {
    let project = Project::new();
    project.turn("go").await;
    // The key starts at column 51 of 60: cut first, nine characters of it would
    // be kept and a scrubber that looks for the whole key would miss them.
    let described = format!("{} {SECRET} and more", "d".repeat(50));
    project.call(&described, "x", |p| p.write("a", "1")).await;
    let label = project.rows()[0].label.clone();
    assert!(!label.contains("sk-"), "{label}");
    assert!(label.starts_with(&"d".repeat(50)), "{label}");
    assert_eq!(label.chars().count(), 60);
}

#[tokio::test]
async fn a_line_steered_into_a_turn_does_not_replace_what_it_was_asked() {
    let project = Project::new();
    project.turn("\n  implement the parser  \nwith care").await;
    project.say("also handle empty input").await;
    project.call("Write it", "x", |p| p.write("a", "1")).await;
    assert_eq!(
        project.rows()[0].prompt.as_deref(),
        Some("implement the parser"),
        "the first line with anything on it"
    );
}

#[tokio::test]
async fn a_turn_for_text_from_elsewhere_is_named_for_where_it_came_from() {
    let project = Project::new();
    let sent = project.say_from(Some("acme/app#7"), "it crashes\nbadly");
    assert_eq!(sent.await, "it crashes\nbadly");
    project.call("Write it", "x", |p| p.write("a", "1")).await;
    assert_eq!(
        project.rows()[0].prompt.as_deref(),
        Some("from acme/app#7: it crashes")
    );
}

#[tokio::test]
async fn the_next_turn_forgets_the_last_ones_prompt() {
    let project = Project::new();
    project.turn("first").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    project.end_turn().await;
    project.turn("second").await;
    project.call("two", "y", |p| p.write("b", "2")).await;
    assert_eq!(project.rows()[0].prompt.as_deref(), Some("second"));
}

#[tokio::test]
async fn outside_a_checkout_the_plugin_says_so_once_and_stays_off() {
    let project = Project::shaped(Shape {
        checkout: false,
        ..Shape::default()
    });
    project.turn("go").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    project.turn("again").await;
    project.call("two", "y", |p| p.write("b", "2")).await;

    let warnings = project.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0]
            .message
            .starts_with("checkpoints: checkpoints are off: "),
        "{warnings:?}"
    );
    assert!(
        warnings[0].message.contains("is not a git checkout"),
        "{warnings:?}"
    );
    assert!(
        !project.plugin_dir().join("repo").exists(),
        "no repository was made"
    );
}

#[tokio::test]
async fn a_session_with_no_handle_on_itself_checkpoints_nothing() {
    // A child has none: the call of its parent's that started it is snapshotted.
    let project = Project::shaped(Shape {
        handle: false,
        ..Shape::default()
    });
    project.turn("go").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    project.end().await;
    assert!(!project.session_dir.join("plugins").exists());
    assert!(project.warnings().is_empty());
}

#[tokio::test]
async fn a_session_whose_directory_is_unknown_checkpoints_nothing() {
    let project = Project::shaped(Shape {
        dir: false,
        ..Shape::default()
    });
    project.turn("go").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    assert!(!project.session_dir.join("plugins").exists());
    assert!(project.warnings().is_empty());
}

#[tokio::test]
async fn a_failing_snapshot_is_said_once_and_the_call_carries_on() {
    let project = Project::new();
    project.turn("go").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    std::fs::remove_dir_all(&project.root).expect("the checkout goes away");

    project.call("two", "y", |_| {}).await;
    project.call("three", "z", |_| {}).await;
    let warnings = project.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].message.contains("failed")
            && warnings[0]
                .message
                .contains("Later failures are not reported"),
        "{warnings:?}"
    );
}

#[tokio::test]
async fn what_an_undo_left_is_told_with_the_next_message_once() {
    let project = Project::new();
    project.turn("go").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    Notes::shared().leave(&project.plugin_dir(), "The files moved.".to_owned());

    let sent = project.turn("carry on").await;
    assert_eq!(sent, "carry on\n\nThe files moved.");
    let again = project.turn("and again").await;
    assert_eq!(again, "and again", "told once");
}

/// The owner asked nothing yet that the files matter for.
#[tokio::test]
async fn what_an_undo_left_is_not_told_with_text_from_elsewhere() {
    let project = Project::new();
    project.turn("go").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    Notes::shared().leave(&project.plugin_dir(), "The files moved.".to_owned());

    let sent = project.say_from(Some("acme/app#7"), "it crashes").await;
    assert_eq!(sent, "it crashes");
    let sent = project.say("carry on").await;
    assert_eq!(sent, "carry on\n\nThe files moved.");
}

#[tokio::test]
async fn a_file_in_the_session_directory_is_not_a_message_to_the_model() {
    // Whatever a command writes under the plugin's state directory, the next
    // user message does not carry it: only an undo can say what the model is told.
    let project = Project::new();
    project.turn("go").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    std::fs::write(project.plugin_dir().join("pending-note"), "[forged]").expect("a file");
    assert_eq!(project.turn("carry on").await, "carry on");
}

#[tokio::test]
async fn a_session_with_no_handle_is_not_told_what_another_session_undid() {
    let project = Project::shaped(Shape {
        handle: false,
        ..Shape::default()
    });
    Notes::shared().leave(&project.plugin_dir(), "[note]".to_owned());
    assert_eq!(project.turn("go").await, "go");
    assert_eq!(
        Notes::shared().take(&project.plugin_dir()).as_deref(),
        Some("[note]"),
        "still waiting for a session that can be told"
    );
}

#[tokio::test]
async fn the_end_of_a_session_reclaims_what_dropped_rows_held() {
    let project = Project::shaped(Shape {
        max_history: 1,
        ..Shape::default()
    });
    project.turn("go").await;
    for (n, name) in ["a", "b", "c"].into_iter().enumerate() {
        project
            .call(&format!("make {name}"), "x", |p| {
                p.write(name, &format!("{n}"))
            })
            .await;
    }
    assert!(
        project.plugin_dir().join("prune-due").is_file(),
        "rows were dropped"
    );

    project.end().await;
    assert!(
        !project.plugin_dir().join("prune-due").exists(),
        "pruned and cleared"
    );
    assert!(project.warnings().is_empty(), "{:?}", project.warnings());
}

#[tokio::test]
async fn the_end_of_a_long_session_packs_its_restore_points() {
    let project = Project::new();
    project.turn("go").await;
    project.call("start", "x", |_| {}).await;
    project
        .call("make a lot", "x", |p| {
            for n in 0..100 {
                p.write(&format!("{n}.txt"), &n.to_string());
            }
        })
        .await;
    assert!(crate::shadow::compacting_is_due(&project.plugin_dir()));
    project.end().await;
    assert!(!crate::shadow::compacting_is_due(&project.plugin_dir()));
    assert!(project.warnings().is_empty(), "{:?}", project.warnings());
    assert_eq!(project.rows().len(), 1);
}

#[tokio::test]
async fn a_session_that_dropped_nothing_has_nothing_to_prune_at_its_end() {
    let project = Project::new();
    project.turn("go").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    project.end().await;
    assert!(project.warnings().is_empty());
    assert_eq!(project.rows().len(), 1);
}

#[tokio::test]
async fn a_session_that_took_no_checkpoint_ends_without_making_a_repository() {
    let project = Project::new();
    project.end().await;
    assert!(!project.session_dir.join("plugins").exists());
}

#[test]
fn the_plugins_hooks_are_one_per_point_it_listens_at() {
    let shared = Arc::new(Shared::new(Settings::default()));
    let mut points: Vec<_> = all(&shared).iter().map(|hook| hook.point()).collect();
    points.sort_by_key(|point| point.as_str());
    let mut expected = vec![
        HookPoint::TurnStart,
        HookPoint::TurnEnd,
        HookPoint::UserMessage,
        HookPoint::ToolBefore,
        HookPoint::ToolAfter,
        HookPoint::SessionEnd,
    ];
    expected.sort_by_key(|point| point.as_str());
    assert_eq!(points, expected);
    for hook in all(&shared) {
        assert_eq!(
            hook.fault_policy(),
            FaultPolicy::FailOpen,
            "{:?}",
            hook.point()
        );
    }
}

#[test]
fn the_checkout_is_the_nearest_ancestor_with_a_git_entry_or_the_directory_itself() {
    let temp = tempfile::tempdir().expect("temp");
    let base = temp.path().canonicalize().expect("canonical");
    let outer = base.join("outer");
    let inner = outer.join("packages/inner");
    std::fs::create_dir_all(inner.join("src")).expect("dirs");
    std::fs::create_dir_all(outer.join(".git")).expect("a checkout");
    let loose = base.join("loose/deep");
    std::fs::create_dir_all(&loose).expect("dirs");

    assert_eq!(checkout_root(&inner.join("src")), outer, "found above");
    assert_eq!(checkout_root(&outer), outer, "at the top itself");
    // A nested checkout is its own root, whether its `.git` is a directory or a
    // file, as a linked worktree's is.
    std::fs::write(inner.join(".git"), "gitdir: /elsewhere\n").expect("a gitfile");
    assert_eq!(checkout_root(&inner.join("src")), inner, "the nearer one");
    assert_eq!(checkout_root(&loose), loose, "outside any checkout: itself");
}

#[tokio::test]
async fn the_settings_a_session_was_registered_with_shape_its_checkpoints() {
    let project = Project::shaped(Shape {
        max_history: 1,
        exclude: &["*.db"],
        ..Shape::default()
    });
    project.turn("go").await;
    project
        .call("one", "x", |p| {
            p.write("a", "1");
            p.write("app.db", "1");
        })
        .await;
    project.call("two", "y", |p| p.write("b", "2")).await;
    project.call("three", "z", |p| p.write("c", "3")).await;

    let rows = project.rows();
    assert_eq!(
        rows.iter()
            .map(|row| row.label.as_str())
            .collect::<Vec<_>>(),
        ["three", "one"],
        "the history is capped, beside the first point since the message"
    );
    assert_eq!(rows[1].files, 1, "the excluded file is not in the row");
}

#[test]
fn the_state_directory_is_private_to_its_owner() {
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().join("plugins/checkpoints");
    make_private_dir(&dir).expect("made");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for path in [&dir, &temp.path().join("plugins")] {
            let mode = std::fs::metadata(path).expect("meta").permissions().mode();
            assert_eq!(mode & 0o777, 0o700, "{}", path.display());
        }
    }
    make_private_dir(&dir).expect("again is fine");
}

/// Answers from `answers`, and then that there is room.
fn answering(
    project: &Project,
    answers: Vec<StorageRoom>,
) -> std::sync::Arc<std::sync::Mutex<Vec<StorageRoom>>> {
    let left = std::sync::Arc::new(std::sync::Mutex::new(answers));
    let asked = left.clone();
    project.rooms(move || {
        let mut left = asked.lock().unwrap();
        match left.is_empty() {
            true => StorageRoom::Free,
            false => left.remove(0),
        }
    });
    left
}

#[tokio::test]
async fn nothing_is_recorded_while_there_is_no_room_and_it_is_said_once() {
    let project = Project::new();
    project.turn("go").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    project.rooms(|| StorageRoom::Stop("the disk is full".to_owned()));
    project.call("two", "x", |p| p.write("a", "2")).await;
    project.call("three", "x", |p| p.write("a", "3")).await;
    assert_eq!(project.rows().len(), 1);
    let warnings = project.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0]
            .message
            .contains("stopped, because the disk is full."),
        "{warnings:?}"
    );

    // What it missed is a restore point of its own, and not the next call's.
    project.rooms(|| StorageRoom::Free);
    project.call("four", "x", |p| p.write("b", "4")).await;
    let labels: Vec<_> = project.rows().into_iter().map(|row| row.label).collect();
    assert_eq!(labels, ["four", OUTSIDE_LABEL, "one"]);
}

#[tokio::test]
async fn a_call_that_ends_with_room_again_is_not_said_to_have_changed_it_all() {
    let project = Project::new();
    project.turn("go").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    answering(&project, vec![StorageRoom::Stop("it is full".to_owned())]);
    project.call("two", "x", |p| p.write("a", "2")).await;
    let labels: Vec<_> = project.rows().into_iter().map(|row| row.label).collect();
    assert_eq!(labels, [OUTSIDE_LABEL, "one"]);
}

#[tokio::test]
async fn the_oldest_go_but_not_those_since_the_last_message() {
    let project = Project::new();
    project.turn("first").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    project.call("two", "x", |p| p.write("a", "2")).await;
    project.turn("second").await;
    project.call("three", "x", |p| p.write("a", "3")).await;
    let left = answering(
        &project,
        vec![
            StorageRoom::Trim(u64::MAX),
            StorageRoom::Free,
            StorageRoom::Free,
        ],
    );
    project.call("four", "x", |p| p.write("a", "4")).await;
    assert!(left.lock().unwrap().is_empty(), "it asked again");
    let labels: Vec<_> = project.rows().into_iter().map(|row| row.label).collect();
    assert_eq!(labels, ["four", "three"]);
    assert!(project.warnings().is_empty(), "{:?}", project.warnings());
}

#[tokio::test]
async fn a_host_that_only_asks_for_more_is_not_asked_for_ever() {
    let project = Project::new();
    project.turn("go").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    project.rooms(|| StorageRoom::Trim(u64::MAX));
    project.call("two", "x", |p| p.write("a", "2")).await;
    let labels: Vec<_> = project.rows().into_iter().map(|row| row.label).collect();
    assert_eq!(labels, ["one"], "it is of this turn, so it stays");
}

#[tokio::test]
async fn a_file_that_is_too_large_is_named_once() {
    let project = Project::shaped(Shape {
        max_file_size: 1024,
        ..Shape::default()
    });
    project.turn("go").await;
    let large = "x".repeat(2000);
    project
        .call("one", "x", |p| p.write("one.bin", &large))
        .await;
    project
        .call("two", "x", |p| p.write("two.bin", &large))
        .await;
    assert!(project.rows().is_empty());
    let warnings = project.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].message.contains("larger than 1.0 KiB")
            && warnings[0].message.contains("one.bin"),
        "{warnings:?}"
    );
}

/// The session is not idle before its hooks are done, and a person who undoes the turn the
/// moment it ends would be told that it still runs.
#[tokio::test]
async fn the_end_of_a_turn_holds_nobody_up_and_whoever_reads_it_waits() {
    let project = Project::new();
    project.turn("write it").await;
    project.call("Write it", "x", |p| p.write("a", "1")).await;
    let kept = project.plugin_dir().join("repo/refs/servo/turn-end");
    let ctx = project.ctx();
    let input = TurnEndInput::new(
        servo_agent_plugin_sdk::TurnId::from("turn_1"),
        servo_agent_plugin_sdk::TurnReason::Completed,
    );
    let shared = Arc::new(Shared::new(Settings::default()));
    // Nothing else runs on this thread until something waits.
    TurnEnd(shared).call(input, &ctx).await.expect("hook");
    assert!(!kept.exists());
    ended(&project.plugin_dir()).await;
    assert!(kept.exists());
}

/// The model gets the output meanwhile, and the next command would change the files under it.
#[tokio::test]
async fn what_a_call_changed_is_recorded_behind_it_and_the_next_one_waits() {
    let project = Project::new();
    project.turn("write it").await;
    project.call("Look", "ls", |_| {}).await;
    let ctx = project.ctx();
    let call = BashCall::new(
        BashArgs::new("x".to_owned(), "Write it".to_owned(), None, None),
        CallId::from("call_9"),
    );
    let shared = Arc::new(Shared::new(Settings::default()));
    let before = Before(shared.clone());
    let next = ToolBeforeInput::new(call);
    before.call(next.clone(), &ctx).await.expect("hook");
    project.write("a", "1");
    let output = BashOutput::new(
        CallId::from("call_9"),
        Some(0),
        None,
        false,
        false,
        1,
        String::new(),
        false,
        None,
        0,
        0,
        false,
    );
    // Nothing else runs on this thread until something waits.
    let (after, input) = (After(shared), ToolAfterInput::new(output));
    after.call(input, &ctx).await.expect("hook");
    assert_eq!(labels(&project), Vec::<String>::new());
    before.call(next, &ctx).await.expect("hook");
    assert_eq!(labels(&project), ["Write it"]);
}

/// A turn that runs no command needs no checkpoint, so it does not say why there is none.
#[tokio::test]
async fn a_checkout_that_cannot_be_kept_is_named_by_the_first_command() {
    let project = Project::new();
    std::fs::remove_dir_all(project.root.join(".git/objects")).expect("removed");
    project.turn("hello").await;
    project.end_turn().await;
    assert!(project.warnings().is_empty(), "{:?}", project.warnings());
    project.turn("write it").await;
    project.call("Write it", "x", |p| p.write("a", "1")).await;
    assert_eq!(project.warnings().len(), 1);
}

#[tokio::test]
async fn a_long_run_can_be_taken_back_to_the_owners_latest_message() {
    let project = Project::shaped(Shape {
        max_history: 2,
        ..Shape::default()
    });
    project.turn("first").await;
    project.call("Edit a", "x", |p| p.write("a", "1")).await;
    project.write("mine.txt", "by hand");
    project.turn("second").await;
    for n in 2..=6 {
        project
            .call("Edit a", "x", |p| p.write("a", &n.to_string()))
            .await;
    }

    let rows = project.rows();
    assert_eq!(rows.len(), 3);
    project.shadow().undo(&rows[2]).expect("undoes");

    assert_eq!(project.read("a").as_deref(), Some("1"));
    assert_eq!(project.read("mine.txt").as_deref(), Some("by hand"));
}

#[tokio::test]
async fn a_message_steered_into_a_turn_moves_the_point_that_is_kept() {
    let project = Project::shaped(Shape {
        max_history: 1,
        ..Shape::default()
    });
    project.turn("go").await;
    project.call("Edit a", "x", |p| p.write("a", "1")).await;
    project.say("and then b").await;
    for n in 2..=4 {
        project
            .call("Edit a", "x", |p| p.write("a", &n.to_string()))
            .await;
    }

    let rows = project.rows();
    assert_eq!(rows.len(), 2);
    project.shadow().undo(&rows[1]).expect("undoes");
    assert_eq!(project.read("a").as_deref(), Some("1"));
}

/// Whether the change a call is about to make to `files` could be taken back, asked
/// where the host asks it: after the hooks before the call.
async fn undoable(project: &Project, files: &[&str]) -> bool {
    let paths: Vec<_> = files.iter().map(|file| project.root.join(file)).collect();
    project.before("looking").await;
    Undoable.can_undo(&paths, &project.ctx()).await
}

#[tokio::test]
async fn a_change_can_be_taken_back_where_a_checkpoint_holds_the_files() {
    let project = Project::new();
    project.write(".gitignore", "*.log\nbuild/\nkept\n");
    project.write("src/a.rs", "a");
    project.write("logs/x.log", "x");
    project.write("logs/y.txt", "y");
    project.write("kept", "tracked and ignored");
    crate::git::testing::run(&project.root, &["add", "-f", "kept"]);
    std::fs::create_dir_all(project.root.join("lib/.git")).expect("mkdir");
    project.write("lib/z.rs", "z");
    std::os::unix::fs::symlink("src", project.root.join("link")).expect("link");
    project.turn("go").await;

    for held in [
        &["src/a.rs"][..],
        &["src", "new.rs"],
        &["deep/er/new.rs"],
        &["logs/y.txt"],
        // Git takes no path beyond a link, so it is asked about where that leads.
        &["link/a.rs"],
        &["link"],
        &["a [b]*?.rs"],
    ] {
        assert!(undoable(&project, held).await, "{held:?}");
    }
    for skipped in [
        &["src/a.rs", "logs/x.log"][..],
        &["new.log"],
        &["build"],
        &["build/out"],
        // It holds a file that is skipped.
        &["logs"],
        &["kept"],
        &["lib/z.rs"],
        &["lib"],
        &[".git/config"],
        &["src/.GIT/x"],
        &["."],
        &["../elsewhere"],
    ] {
        assert!(!undoable(&project, skipped).await, "{skipped:?}");
    }
}

#[tokio::test]
async fn what_changed_after_the_checkpoint_cannot_be_taken_back() {
    let project = Project::new();
    project.write("a", "1");
    project.turn("go").await;
    assert!(undoable(&project, &["a"]).await);
    project.write("a", "somebody else, a moment ago");
    let ctx = project.ctx();
    assert!(!Undoable.can_undo(&[project.root.join("a")], &ctx).await);
}

#[tokio::test]
async fn nothing_can_be_taken_back_without_a_checkpoint_before_the_call() {
    let project = Project::new();
    let ctx = project.ctx();
    let paths = [project.root.join("README")];
    assert!(!Undoable.can_undo(&paths, &ctx).await, "none was taken");

    project.turn("go").await;
    assert!(undoable(&project, &["README"]).await);
    let index = project.plugin_dir().join("index");
    std::fs::remove_file(&index).expect("the index");
    std::fs::create_dir(&index).expect("mkdir");
    assert!(
        !undoable(&project, &["README"]).await,
        "the last one failed"
    );

    let child = Project::shaped(Shape {
        handle: false,
        ..Shape::default()
    });
    child.turn("go").await;
    assert!(!undoable(&child, &["README"]).await);
}

#[tokio::test]
async fn an_edit_is_not_undoable_where_no_checkpoint_covers_it() {
    let project = Project::shaped(Shape {
        max_file_size: 1024,
        ..Shape::default()
    });
    project.write("large.bin", &"x".repeat(2000));
    project.turn("go").await;
    assert!(undoable(&project, &["README"]).await);
    assert!(!undoable(&project, &["large.bin"]).await);
    project.rooms(|| StorageRoom::Stop("the disk is full".to_owned()));
    assert!(!undoable(&project, &["README"]).await);
    project.rooms(|| StorageRoom::Free);
    assert!(undoable(&project, &["README"]).await);
}

#[tokio::test]
async fn what_was_missed_since_the_latest_message_is_kept_with_it() {
    let project = Project::new();
    project.turn("first").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    project.end_turn().await;
    project.turn("second").await;
    project.settled().await;
    project.rooms(|| StorageRoom::Stop("it is full".to_owned()));
    project.call("two", "x", |p| p.write("a", "2")).await;
    project.rooms(|| StorageRoom::Free);
    project.call("three", "x", |p| p.write("a", "3")).await;
    project.shadow().drop_oldest(u64::MAX, false).unwrap();
    assert_eq!(labels(&project), ["three", OUTSIDE_LABEL]);
}

/// The host says to stop when it is asked again and nothing has gone.
#[tokio::test]
async fn the_start_of_a_turn_trims_when_it_is_told_to() {
    let project = Project::new();
    project.turn("first").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    project.end_turn().await;
    let left = answering(
        &project,
        vec![StorageRoom::Trim(u64::MAX), StorageRoom::Free],
    );
    project.turn("second").await;
    project.settled().await;
    assert!(left.lock().unwrap().is_empty(), "it asked again");
    assert!(project.rows().is_empty());
}

/// What differs after such a call has more than one source, so it is not the call's alone.
#[tokio::test]
async fn a_call_is_not_said_to_have_changed_what_a_failed_snapshot_missed() {
    let project = Project::new();
    project.turn("go").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    let index = project.plugin_dir().join("index");
    let good = std::fs::read(&index).expect("an index");
    project.write("README", "edited by hand\n");
    std::fs::write(&index, "not an index").expect("damaged");
    project
        .call("two", "x", |p| {
            std::fs::write(&index, &good).expect("mended");
            p.write("a", "2");
        })
        .await;
    assert_eq!(labels(&project), [OUTSIDE_LABEL, "one"]);
    project.call("three", "x", |p| p.write("a", "3")).await;
    assert_eq!(labels(&project), ["three", OUTSIDE_LABEL, "one"]);
}

#[tokio::test]
async fn a_failed_snapshot_does_not_forget_that_the_one_before_it_was_missed() {
    let project = Project::new();
    project.turn("go").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    let index = project.plugin_dir().join("index");
    let good = std::fs::read(&index).expect("an index");
    let room = || StorageRoom::Free;
    let none = || StorageRoom::Stop("it is full".to_owned());
    project
        .call("two", "x", |p| {
            p.write("a", "2");
            p.rooms(none);
        })
        .await;
    project.rooms(room);
    std::fs::write(&index, "not an index").expect("damaged");
    project
        .call("three", "x", |p| {
            std::fs::write(&index, &good).expect("mended");
            p.write("b", "3");
        })
        .await;
    assert_eq!(labels(&project), [OUTSIDE_LABEL, "one"]);
}

/// The loop drops a hook's future when the owner interrupts the turn.
#[tokio::test]
async fn a_hook_that_is_stopped_halfway_loses_nothing_that_the_next_one_needs() {
    let project = Project::new();
    project.turn("first").await;
    project.call("one", "x", |p| p.write("a", "1")).await;
    project.end_turn().await;
    project.turn("second").await;
    let before = Before(Arc::new(Shared::new(Settings::default())));
    let call = BashCall::new(
        BashArgs::new("x".to_owned(), "Stopped".to_owned(), None, None),
        CallId::from("call_9"),
    );
    let ctx = project.ctx();
    let stopped = before.call(ToolBeforeInput::new(call), &ctx);
    let stopped = tokio::time::timeout(std::time::Duration::ZERO, stopped).await;
    assert!(stopped.is_err(), "it was waiting");

    project.call("two", "x", |p| p.write("a", "2")).await;
    // Only what came since the second message is kept.
    project.shadow().drop_oldest(u64::MAX, false).unwrap();
    assert_eq!(labels(&project), ["two"]);
}
