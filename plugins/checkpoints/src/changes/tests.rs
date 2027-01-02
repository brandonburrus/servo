use std::sync::atomic::Ordering;

use super::*;
use crate::git::testing::run;
use crate::testing::{Project, Shape};
use servo_agent_plugin_sdk::{ChangeSide, ChangeStatus, ChangedFile, LineSide, StorageRoom};

async fn set(project: &Project, view: ChangeView) -> ChangeSet {
    let set = Turns.files(&*project.handle, &view).await.expect("files");
    let there = |root: &PathBuf| root.join(".git").exists();
    assert!(set.root.as_ref().is_none_or(there), "{:?}", set.root);
    assert!(set.files.is_empty() || set.root.is_some());
    set
}

/// Each file as `git diff --stat` would say it.
async fn seen(project: &Project, view: ChangeView) -> Vec<String> {
    stat(&set(project, view).await)
}

fn stat(set: &ChangeSet) -> Vec<String> {
    let letter = |file: &ChangedFile| match file.status {
        ChangeStatus::Added => 'A',
        ChangeStatus::Deleted => 'D',
        ChangeStatus::Renamed => 'R',
        _ => 'M',
    };
    set.files
        .iter()
        .map(|file| {
            let counts = file.counts.map_or("binary".to_owned(), |counts| {
                format!("+{} -{}", counts.added, counts.removed)
            });
            format!("{} {} {counts}", letter(file), file.path)
        })
        .collect()
}

/// The changed lines of one file, as `git diff` marks them.
async fn lines(project: &Project, view: ChangeView, path: &str) -> Vec<String> {
    let set = set(project, view).await;
    let at = set.files.iter().position(|file| file.path == path);
    let diff = Turns
        .hunks(&*project.handle, &set, at.expect("the file changed"), 3)
        .await
        .expect("hunks");
    let FileDiff::Hunks { hunks } = diff else {
        return vec![format!("{diff:?}")];
    };
    hunks
        .into_iter()
        .flat_map(|hunk| hunk.lines)
        .map(|line| match line.side {
            LineSide::Before => format!("-{}", line.text),
            LineSide::After => format!("+{}", line.text),
            _ => format!(" {}", line.text),
        })
        .collect()
}

#[tokio::test]
async fn the_last_turn_has_every_change_made_while_it_ran_and_none_made_after() {
    let project = Project::new();
    project.write("before.txt", "mine\n");
    project.turn("round the totals").await;
    project.settled().await;
    project.write("early.txt", "before the first command\n");
    project
        .call("Edit the readme", "x", |p| p.write("README", "hello\nx\n"))
        .await;
    project.write("late.txt", "after the last command\n");
    project.end_turn().await;
    project.write("README", "something else\n");
    project.write("after.txt", "mine\n");

    let set = set(&project, ChangeView::Turn).await;
    assert_eq!(
        set.about,
        "Since you asked \u{201c}round the totals\u{201d}. Includes your own edits and jobs."
    );
    assert!(set.notes.is_empty(), "{:?}", set.notes);
    assert_eq!(
        seen(&project, ChangeView::Turn).await,
        ["M README +1 -0", "A early.txt +1 -0", "A late.txt +1 -0"]
    );
    assert_eq!(
        lines(&project, ChangeView::Turn, "README").await,
        [" hello", "+x"]
    );
    assert_eq!(
        lines(&project, ChangeView::Turn, "late.txt").await,
        ["+after the last command"]
    );
}

#[tokio::test]
async fn a_running_turn_is_compared_with_now_and_one_that_never_ended_says_so() {
    let project = Project::new();
    project.turn("go").await;
    project.handle.busy.store(true, Ordering::SeqCst);
    project.call("Make a", "x", |p| p.write("a", "1\n")).await;
    assert!(set(&project, ChangeView::Turn).await.notes.is_empty());
    assert_eq!(seen(&project, ChangeView::Turn).await, ["A a +1 -0"]);

    project.write("a", "1\n2\n");
    assert_eq!(seen(&project, ChangeView::Turn).await, ["A a +2 -0"]);

    project.handle.busy.store(false, Ordering::SeqCst);
    let set = set(&project, ChangeView::Turn).await;
    assert_eq!(
        set.notes,
        ["Servo did not see this turn end, so this compares with the files now"]
    );
}

#[tokio::test]
async fn a_new_turn_starts_over_and_the_session_goes_on() {
    let project = Project::new();
    project.turn("first").await;
    project.call("Make a", "x", |p| p.write("a", "1\n")).await;
    project.end_turn().await;
    project.turn("second").await;
    project.end_turn().await;
    assert!(seen(&project, ChangeView::Turn).await.is_empty());
    assert_eq!(seen(&project, ChangeView::Session).await, ["A a +1 -0"]);

    project.turn("third").await;
    project
        .call("Drop a", "x", |p| {
            std::fs::remove_file(p.root.join("a")).unwrap();
        })
        .await;
    project.end_turn().await;
    assert_eq!(seen(&project, ChangeView::Turn).await, ["D a +0 -1"]);
    assert!(seen(&project, ChangeView::Session).await.is_empty());
}

#[tokio::test]
async fn a_turn_with_more_commands_than_the_history_holds_is_whole() {
    let project = Project::shaped(Shape {
        max_history: 2,
        ..Shape::default()
    });
    project.turn("go").await;
    for name in ["a", "b", "c", "d"] {
        project.call(name, "x", |p| p.write(name, "1\n")).await;
    }
    project.end_turn().await;
    // The two newest, and the first one since the owner's message.
    assert_eq!(project.rows().len(), 3);
    let set = set(&project, ChangeView::Turn).await;
    assert_eq!(set.files.len(), 4);

    let paths: Vec<String> = set.files.iter().map(|file| file.path.clone()).collect();
    let causes = Turns.causes(&*project.handle, &paths).await.expect("known");
    let labels: Vec<_> = causes
        .iter()
        .map(|causes| Some(causes.as_ref()?.last()?.label.as_str()))
        .collect();
    // What the dropped rows held is not known, and not said to be older.
    assert_eq!(causes[0], None);
    assert_eq!(labels, [None, None, Some("c"), Some("d")]);
}

#[tokio::test]
async fn a_file_names_the_commands_that_changed_it() {
    let project = Project::new();
    project.write("old", "older than the session\n");
    project.turn("go").await;
    project.call("Write a", "x", |p| p.write("a", "1\n")).await;
    project.call("Fix a", "x", |p| p.write("a", "2\n")).await;
    project.write("mine", "by hand\n");
    let paths = ["a", "mine", "old"].map(str::to_owned);
    let causes = Turns.causes(&*project.handle, &paths).await.expect("known");
    let told = |at: usize| -> Vec<(String, Option<String>)> {
        let causes = causes[at].clone().expect("every row is there");
        causes
            .into_iter()
            .map(|one| (one.label, one.call))
            .collect()
    };
    assert_eq!(
        told(0),
        [
            ("Write a".to_owned(), Some("call_1".to_owned())),
            ("Fix a".to_owned(), Some("call_2".to_owned())),
        ]
    );
    assert_eq!(told(1), [(String::new(), None)], "found before any call");
    assert_eq!(told(2), []);
}

#[tokio::test]
async fn attributes_of_the_checkout_hide_nothing() {
    let project = Project::new();
    project.write(".gitattributes", "* -diff\n*.txt diff=evil filter=evil\n");
    run(&project.root, &["config", "diff.evil.command", "touch ran"]);
    run(
        &project.root,
        &["config", "diff.evil.textconv", "touch ran"],
    );
    run(&project.root, &["config", "filter.evil.clean", "touch ran"]);
    project.turn("go").await;
    project
        .call("Hide", "x", |p| {
            p.write("a.txt", "one\n");
            p.write("b.bin", "a\0b");
            p.write("-x --", "odd\n");
        })
        .await;
    project.end_turn().await;
    assert_eq!(
        seen(&project, ChangeView::Turn).await,
        ["A -x -- +1 -0", "A a.txt +1 -0", "A b.bin binary"]
    );
    assert_eq!(lines(&project, ChangeView::Turn, "a.txt").await, ["+one"]);
    assert_eq!(lines(&project, ChangeView::Turn, "b.bin").await, ["Binary"]);
    assert_eq!(lines(&project, ChangeView::Turn, "-x --").await, ["+odd"]);
    assert!(!project.root.join("ran").exists());
}

#[tokio::test]
async fn a_file_ignored_since_is_not_a_change() {
    let project = Project::new();
    project.write("notes", "mine\n");
    project.turn("go").await;
    project.end_turn().await;
    std::fs::write(project.root.join(".git/info/exclude"), "notes\n").unwrap();
    assert!(seen(&project, ChangeView::Turn).await.is_empty());
    assert!(seen(&project, ChangeView::Session).await.is_empty());
}

#[tokio::test]
async fn there_is_nothing_to_compare_before_the_first_turn() {
    let project = Project::new();
    let views = Turns.views(&*project.handle).await;
    assert_eq!(views, [ChangeView::Turn, ChangeView::Session]);
    let set = set(&project, ChangeView::Turn).await;
    assert_eq!(set.about, "No turn has run in this session yet.");
    assert!(set.files.is_empty());
    assert!(!project.plugin_dir().join("repo").exists());
}

#[tokio::test]
async fn no_view_is_offered_without_a_checkout_or_with_the_hooks_off() {
    let plain = Project::shaped(Shape {
        checkout: false,
        ..Shape::default()
    });
    plain.turn("go").await;
    assert!(Turns.views(&*plain.handle).await.is_empty());
    assert!(
        plain.warnings().is_empty(),
        "a turn that runs no command is told of nothing"
    );

    let off = Project::new();
    *off.handle.hooks_off.lock().unwrap() = Some(ID.to_owned());
    assert!(Turns.views(&*off.handle).await.is_empty());
}

#[tokio::test]
async fn content_that_no_set_can_have_named_is_refused() {
    let project = Project::new();
    project.turn("go").await;
    project.call("a", "x", |p| p.write("a", "1\n")).await;
    let mut set = set(&project, ChangeView::Turn).await;
    set.files[0].content.1 = Some("--output=/tmp/x".to_owned());
    let refused = Turns.hunks(&*project.handle, &set, 0, 3).await;
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("names no content")
    );
}

#[tokio::test]
async fn a_file_is_there_whole_as_it_was_before_and_after() {
    let project = Project::new();
    project.write("a", "1\n");
    project.turn("go").await;
    project
        .call("a and b", "x", |p| {
            p.write("a", "2\0\n");
            p.write("b", "new\n");
        })
        .await;
    let mut set = set(&project, ChangeView::Turn).await;
    for (file, before, after) in [(0, "1\n", "2\0\n"), (1, "", "new\n")] {
        for (side, text) in [(ChangeSide::Before, before), (ChangeSide::After, after)] {
            let content = Turns.content(&*project.handle, &set, file, side).await;
            assert_eq!(content.expect("content"), text.as_bytes());
        }
    }
    let missing = Turns.content(&*project.handle, &set, 2, ChangeSide::After);
    assert!(missing.await.is_err());
    set.files[0].content.1 = Some("--output=/tmp/x".to_owned());
    let refused = Turns.content(&*project.handle, &set, 0, ChangeSide::After);
    assert!(
        refused
            .await
            .unwrap_err()
            .to_string()
            .contains("names no content")
    );
}

#[tokio::test]
async fn a_turn_that_there_was_no_room_to_keep_is_not_compared_with_the_one_before() {
    let project = Project::new();
    project.turn("first").await;
    project.settled().await;
    project.write("a", "1\n");
    project.end_turn().await;
    project.rooms(|| StorageRoom::Stop("the disk is full".to_owned()));
    project.turn("second").await;
    project.settled().await;
    project.write("b", "2\n");
    project.end_turn().await;
    let turn = set(&project, ChangeView::Turn).await;
    assert!(turn.files.is_empty());
    assert!(turn.about.contains("there was no room"), "{}", turn.about);
    assert!(project.warnings().is_empty(), "no command ran");
    let session = seen(&project, ChangeView::Session).await;
    assert_eq!(session, ["A a +1 -0", "A b +1 -0"]);
}

#[tokio::test]
async fn a_file_that_is_too_large_is_in_neither_view_and_is_named() {
    let project = Project::shaped(Shape {
        max_file_size: 1024,
        ..Shape::default()
    });
    project.turn("go").await;
    project.settled().await;
    project.write("a", "1\n");
    project.write("large.bin", &"x".repeat(2000));
    assert_eq!(seen(&project, ChangeView::Turn).await, ["A a +1 -0"]);
    project.end_turn().await;
    assert_eq!(seen(&project, ChangeView::Turn).await, ["A a +1 -0"]);
    assert_eq!(seen(&project, ChangeView::Session).await, ["A a +1 -0"]);
    let warnings = project.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].message.contains("large.bin"), "{warnings:?}");
}

/// An app asks once a turn is over, and by then the next one can have started.
#[tokio::test]
async fn a_turn_can_be_asked_for_by_its_id_until_two_others_have_started() {
    let project = Project::new();
    let of = |id: &str| ChangeView::OneTurn { turn_id: id.into() };
    project.turn_of("turn_a", "first").await;
    project.call("Make a", "x", |p| p.write("a", "1\n")).await;
    assert_eq!(seen(&project, of("turn_a")).await, ["A a +1 -0"]);
    project.end_turn().await;
    let changes = set(&project, of("turn_a")).await;
    assert!(changes.about.starts_with("Since this turn started."));
    assert!(changes.notes.is_empty(), "{:?}", changes.notes);

    project.turn_of("turn_b", "second").await;
    project.call("Make b", "x", |p| p.write("b", "1\n")).await;
    project.end_turn().await;
    assert_eq!(seen(&project, of("turn_a")).await, ["A a +1 -0"]);
    assert_eq!(seen(&project, of("turn_b")).await, ["A b +1 -0"]);
    assert_eq!(lines(&project, of("turn_a"), "a").await, ["+1"]);

    project.turn_of("turn_c", "third").await;
    let gone = set(&project, of("turn_a")).await;
    assert!(gone.files.is_empty());
    assert_eq!(gone.about, "What this turn changed is not kept any more.");
    assert_eq!(seen(&project, of("turn_b")).await, ["A b +1 -0"]);

    // One without an end is not kept once the next has started.
    project.turn_of("turn_d", "fourth").await;
    assert!(seen(&project, of("turn_c")).await.is_empty());
    assert!(seen(&project, of("turn_b")).await.is_empty());
}

#[tokio::test]
async fn a_single_turn_is_a_view_that_no_list_offers() {
    let project = Project::new();
    let one = ChangeView::OneTurn {
        turn_id: "turn_a".into(),
    };
    assert!(Turns.has(&*project.handle, &one).await);
    assert!(!Turns.has(&*project.handle, &ChangeView::Branch).await);
    assert!(!Turns.views(&*project.handle).await.contains(&one));
}

/// What each of `calls` changed, newest first.
async fn by_command(project: &Project, calls: &[String]) -> Vec<(ChangeView, Vec<String>)> {
    let sets = Turns.commands(&*project.handle, calls).await;
    let sets = sets.expect("the commands").into_iter();
    sets.map(|set| (set.view.clone(), stat(&set))).collect()
}

/// An app asks right after the call is over, when its files are still being kept.
#[tokio::test]
async fn each_command_has_the_files_that_it_changed_itself() {
    let project = Project::new();
    project.turn("go").await;
    project.settled().await;
    project.write("mine", "1\n");
    let write = |p: &Project| {
        p.write("a", "1\n2\n");
        p.write("b", "1\n");
    };
    let first = project.call("Make two", "x", write).await;
    let nothing = project.call("Look", "x", |_| {}).await;
    project.write("a", "mine too\n");
    let second = project.call("Edit b", "x", |p| p.write("b", "2\n")).await;
    let of = |call: &str| ChangeView::command(call);
    let changed = |call: &str, files: &[&str]| {
        let files = files.iter().map(|&file| file.to_owned());
        (of(call), files.collect::<Vec<_>>())
    };
    let calls = [&first, &nothing, &second, "call_gone"].map(str::to_owned);
    assert_eq!(
        by_command(&project, &calls).await,
        [
            changed(&second, &["M b +1 -1"]),
            changed(&first, &["A a +2 -0", "A b +1 -0"]),
        ]
    );
    // What came later is not in the lines either.
    assert_eq!(lines(&project, of(&first), "a").await, ["+1", "+2"]);
    assert_eq!(seen(&project, of(&second)).await, ["M b +1 -1"]);
    let none = set(&project, of(&nothing)).await;
    assert!(none.files.is_empty());
    assert!(none.about.starts_with("This command changed no file"));
    assert!(by_command(&project, &[]).await.is_empty());
    assert!(Turns.has(&*project.handle, &of(&first)).await);
}

/// A list of sessions shows one that no process has open.
#[tokio::test]
async fn what_a_command_changed_is_read_without_the_session() {
    let project = Project::new();
    let dir = project.plugin_dir();
    let asked = |folder: &Path, call: &str| {
        commands_of(&dir, folder, &[call.to_owned()]).expect("the commands")
    };
    let folder = (&*project.handle as &dyn SessionOps)
        .cwd()
        .expect("a folder");
    assert!(asked(&folder, "call_1").is_empty());
    project.turn("go").await;
    let call = project.call("Make a", "x", |p| p.write("a", "1\n")).await;
    project.settled().await;
    let sets = asked(&folder, &call);
    assert_eq!(sets[0].view, ChangeView::command(&call));
    assert_eq!(stat(&sets[0]), ["A a +1 -0"]);
    let file = file_of(&dir, &folder, &sets[0].files[0], 3).expect("its lines");
    assert!(matches!(file, FileDiff::Hunks { hunks } if hunks.len() == 1));
    let gone = folder.join("gone");
    assert!(asked(&folder, "call_9").is_empty());
    assert!(
        commands_of(&gone, &folder, &[call])
            .expect("nothing")
            .is_empty()
    );
    assert!(file_of(&gone, &folder, &sets[0].files[0], 3).is_err());
}

/// The files of a commit are only in the repository of the project, where git removes what
/// nothing points to any more.
#[tokio::test]
async fn a_file_that_git_removed_hides_only_its_own_command() {
    let project = Project::new();
    project.turn("go").await;
    project.settled().await;
    let root = project.root.clone();
    let blob = run(&root, &["rev-parse", "HEAD:README"]);
    let edit = |p: &Project| p.write("README", "2\n");
    let first = project.call("Edit it", "x", edit).await;
    let second = project.call("Make b", "x", |p| p.write("b", "2\n")).await;
    let (folder, name) = blob.trim().split_at(2);
    let object = root.join(".git/objects").join(folder).join(name);
    let calls = [first, second];
    assert_eq!(by_command(&project, &calls).await.len(), 2);
    std::fs::remove_file(object).expect("the object");
    assert_eq!(
        by_command(&project, &calls).await,
        [(ChangeView::command(&calls[1]), vec!["A b +1 -0".to_owned()])]
    );
    let none = Turns.commands(&*project.handle, &calls[..1]).await;
    assert!(none.is_err(), "nobody can tell");
}

#[tokio::test]
async fn an_id_that_two_calls_have_says_nothing() {
    let project = Project::new();
    project.turn("go").await;
    project.settled().await;
    let call = project.call("Make a", "x", |p| p.write("a", "1\n")).await;
    assert_eq!(
        by_command(&project, std::slice::from_ref(&call))
            .await
            .len(),
        1
    );
    *project.calls.lock().unwrap() = 0;
    let again = project.call("Make b", "x", |p| p.write("b", "1\n")).await;
    assert_eq!(again, call);
    assert!(by_command(&project, &[call]).await.is_empty());
}
