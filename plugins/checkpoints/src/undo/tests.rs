use std::sync::atomic::Ordering;

use super::*;
use crate::testing::{Project, Shape, Surface};

async fn run(project: &Project, surface: &Surface, args: &str) {
    let handle: Arc<dyn SessionHandle> = project.handle.clone();
    Undo.run(args, surface, handle)
        .await
        .expect("the command answers");
}

/// A session that edited `README` and made `new.txt` in one call.
async fn after_one_edit() -> Project {
    let project = Project::new();
    project.turn("fix the readme").await;
    project
        .call("Edit the readme", "sed", |p| {
            p.write("README", "changed\n");
            p.write("new.txt", "made\n");
        })
        .await;
    project
}

#[test]
fn an_age_is_the_largest_whole_unit() {
    let now = 1_000_000;
    assert_eq!(age(now, now), "0s ago");
    assert_eq!(age(now, now - 59), "59s ago");
    assert_eq!(age(now, now - 60), "1m ago");
    assert_eq!(age(now, now - 3599), "59m ago");
    assert_eq!(age(now, now - 3600), "1h ago");
    assert_eq!(age(now, now - 86_399), "23h ago");
    assert_eq!(age(now, now - 86_400), "1d ago");
    assert_eq!(age(now, now + 500), "0s ago", "a clock that ran backwards");
}

#[tokio::test]
async fn the_picker_names_each_change_with_its_size_prompt_and_age() {
    let project = after_one_edit().await;
    let surface = Surface::choosing(None);
    run(&project, &surface, "").await;

    let offered = surface.offered.lock().unwrap();
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].label, "Edit the readme");
    assert_eq!(
        offered[0].detail.as_deref(),
        Some("2 files \u{b7} \"fix the readme\"")
    );
    assert!(
        offered[0]
            .trailing
            .as_deref()
            .is_some_and(|age| age.ends_with("s ago")),
        "{:?}",
        offered[0].trailing
    );
}

#[tokio::test]
async fn one_file_and_no_prompt_read_plainly() {
    let row = Row {
        seq: 1,
        label: "x".to_owned(),
        kind: crate::shadow::Kind::Call,
        call: None,
        prompt: None,
        files: 1,
        at: 0,
        before: String::new(),
        after: String::new(),
    };
    assert_eq!(item(&row, 0).detail.as_deref(), Some("1 file"));
}

#[tokio::test]
async fn picking_a_change_puts_the_files_back_and_names_what_moved() {
    let project = after_one_edit().await;
    let surface = Surface::choosing(Some(0));
    run(&project, &surface, "").await;

    assert_eq!(project.read("README").as_deref(), Some("hello\n"));
    assert_eq!(project.read("new.txt"), None);
    let said = surface.text();
    assert!(
        said.contains("Restored the workspace to before \"Edit the readme\""),
        "{said}"
    );
    assert!(said.contains("Changed back (1): README"), "{said}");
    assert!(said.contains("Removed (1): new.txt"), "{said}");
}

#[tokio::test]
async fn the_model_is_told_at_its_next_message_and_only_then() {
    let project = after_one_edit().await;
    run(&project, &Surface::choosing(Some(0)), "").await;

    let sent = project.turn("carry on").await;
    assert!(
        sent.starts_with("carry on\n\n[checkpoints: the person ran /undo"),
        "{sent}"
    );
    assert!(sent.contains("Changed back: README."), "{sent}");
    assert!(sent.contains("Removed: new.txt."), "{sent}");
    assert_eq!(project.turn("more").await, "more");
}

#[tokio::test]
async fn an_undo_can_itself_be_undone() {
    let project = after_one_edit().await;
    run(&project, &Surface::choosing(Some(0)), "").await;

    // Newest first: the undo is the top row, and picking it brings the changes back.
    let surface = Surface::choosing(Some(0));
    run(&project, &surface, "").await;
    let offered: Vec<String> = surface
        .offered
        .lock()
        .unwrap()
        .iter()
        .map(|item| item.label.clone())
        .collect();
    assert_eq!(
        offered,
        ["/undo to before Edit the readme", "Edit the readme"]
    );
    assert_eq!(project.read("README").as_deref(), Some("changed\n"));
    assert_eq!(project.read("new.txt").as_deref(), Some("made\n"));
}

#[tokio::test]
async fn the_persons_own_changes_are_saved_first_and_named() {
    let project = after_one_edit().await;
    project.write("mine.txt", "by hand");
    let surface = Surface::choosing(Some(0));
    run(&project, &surface, "").await;

    let said = surface.text();
    assert!(said.contains("saved first (mine.txt)"), "{said}");
    let labels: Vec<String> = project.rows().into_iter().map(|row| row.label).collect();
    assert!(
        labels.contains(&"Changes since the last checkpoint".to_owned()),
        "{labels:?}"
    );
}

#[tokio::test]
async fn the_checkout_is_found_from_the_directory_the_session_is_in() {
    let project = after_one_edit().await;
    // `/undo` is built for the directory the process started in, not for the
    // session's: it must find the checkout from the session itself.
    project.enter("src/deep");
    let surface = Surface::choosing(Some(0));
    run(&project, &surface, "").await;
    assert_eq!(project.read("README").as_deref(), Some("hello\n"));
    assert!(surface.text().contains("Restored"), "{}", surface.text());
}

#[tokio::test]
async fn pressing_escape_changes_nothing() {
    let project = after_one_edit().await;
    let surface = Surface::choosing(None);
    run(&project, &surface, "").await;
    assert_eq!(project.read("README").as_deref(), Some("changed\n"));
    assert!(surface.text().contains("Nothing was changed"));
    assert_eq!(Notes::shared().take(&project.plugin_dir()), None, "no note");
}

#[tokio::test]
async fn a_picked_change_is_restored_only_after_a_second_answer() {
    let project = after_one_edit().await;
    // Keep, which is the row an Enter would take, and Esc.
    for answer in [Some(0), None] {
        let surface = Surface::answering([Some(0), answer]);
        run(&project, &surface, "").await;

        let asked = surface.asked.lock().unwrap();
        let (title, rows) = asked.as_ref().expect("asked before restoring");
        assert_eq!(title, "Restore the files to before this change?");
        assert_eq!(rows[0].label, "Keep");
        assert_eq!(rows[1].label, "Restore");
        assert_eq!(
            rows[1].detail.as_deref(),
            Some("to just before: Edit the readme")
        );
        assert_eq!(project.read("README").as_deref(), Some("changed\n"));
        assert!(surface.text().contains("Nothing was changed"));
        assert_eq!(Notes::shared().take(&project.plugin_dir()), None, "no note");
    }
}

#[tokio::test]
async fn a_pick_that_is_not_in_the_list_changes_nothing() {
    let project = after_one_edit().await;
    let surface = Surface::choosing(Some(7));
    run(&project, &surface, "").await;
    assert_eq!(project.read("README").as_deref(), Some("changed\n"));
    assert!(
        surface.text().contains("not in the list"),
        "{}",
        surface.text()
    );
}

#[tokio::test]
async fn an_undo_that_changes_no_file_says_so_and_leaves_the_model_no_note() {
    let project = after_one_edit().await;
    run(&project, &Surface::choosing(Some(0)), "").await;
    let _ = project.turn("clear the note").await;
    // The files already match before the edit: picking the same row again.
    let surface = Surface::choosing(Some(1));
    run(&project, &surface, "").await;
    assert!(
        surface.text().contains("nothing was changed"),
        "{}",
        surface.text()
    );
    assert_eq!(Notes::shared().take(&project.plugin_dir()), None, "no note");
}

/// Whether `/undo <args>` says that it did its work, answering its lists with `picks`.
async fn did_its_work<const N: usize>(
    project: &Project,
    args: &str,
    picks: [Option<usize>; N],
) -> bool {
    let surface = Surface::answering(picks);
    run(project, &surface, args).await;
    surface.done.into_inner()
}

/// The report of a restore comes after a question, so it does not say by itself that the
/// files were put back. Files that were as asked already are as good as restored.
#[tokio::test]
async fn files_that_are_as_they_were_before_the_change_are_work_done() {
    let project = after_one_edit().await;
    assert!(did_its_work(&project, "", [Some(0), Some(1)]).await);
    assert_eq!(project.read("README").as_deref(), Some("hello\n"));
    assert!(did_its_work(&project, "", [Some(1), Some(1)]).await);
    assert_eq!(project.read("README").as_deref(), Some("hello\n"));
}

/// A line sent behind it was written for the files as they were before the change.
#[tokio::test]
async fn files_that_were_not_put_back_are_not_work_done() {
    let project = after_one_edit().await;
    assert!(!did_its_work(&project, "3", []).await, "arguments");
    assert!(!did_its_work(&project, "", [None]).await, "nothing picked");
    assert!(
        !did_its_work(&project, "", [Some(7), Some(1)]).await,
        "no such row"
    );
    assert!(
        !did_its_work(&project, "", [Some(0), Some(0)]).await,
        "kept"
    );
    assert!(!did_its_work(&project, "", [Some(0), None]).await, "kept");
    project.handle.busy.store(true, Ordering::SeqCst);
    assert!(
        !did_its_work(&project, "", [Some(0), Some(1)]).await,
        "a turn runs"
    );
    assert_eq!(project.read("README").as_deref(), Some("changed\n"));

    let untouched = Project::new();
    assert!(
        !did_its_work(&untouched, "", [Some(0), Some(1)]).await,
        "nothing to undo"
    );
}

#[tokio::test]
async fn a_running_turn_refuses_the_undo() {
    let project = after_one_edit().await;
    project.handle.busy.store(true, Ordering::SeqCst);
    let surface = Surface::choosing(Some(0));
    run(&project, &surface, "").await;
    assert!(
        surface.text().contains("running a turn"),
        "{}",
        surface.text()
    );
    assert_eq!(project.read("README").as_deref(), Some("changed\n"));
    assert!(
        surface.offered.lock().unwrap().is_empty(),
        "no picker was shown"
    );
}

#[tokio::test]
async fn a_session_whose_checkpoint_hooks_are_off_refuses_the_undo_and_changes_nothing() {
    let project = after_one_edit().await;
    *project.handle.hooks_off.lock().unwrap() = Some(ID.to_owned());
    let surface = Surface::choosing(Some(0));
    run(&project, &surface, "").await;

    let said = surface.text();
    assert!(
        said.contains("One or more checkpoint hooks are switched off"),
        "{said}"
    );
    assert!(said.contains("Nothing was changed"), "{said}");
    assert_eq!(project.read("README").as_deref(), Some("changed\n"));
    assert_eq!(project.read("new.txt").as_deref(), Some("made\n"));
    assert!(
        surface.offered.lock().unwrap().is_empty(),
        "no picker was shown"
    );
    assert_eq!(
        Notes::shared().take(&project.plugin_dir()),
        None,
        "no note the model could not be given"
    );
}

#[tokio::test]
async fn another_plugins_hooks_being_off_does_not_stop_the_undo() {
    let project = after_one_edit().await;
    *project.handle.hooks_off.lock().unwrap() = Some("jobs".to_owned());
    let surface = Surface::choosing(Some(0));
    run(&project, &surface, "").await;
    assert!(surface.text().contains("Restored"), "{}", surface.text());
    assert_eq!(project.read("README").as_deref(), Some("hello\n"));
}

#[tokio::test]
async fn arguments_are_refused() {
    let project = after_one_edit().await;
    let surface = Surface::choosing(Some(0));
    run(&project, &surface, "3").await;
    assert!(
        surface.text().contains("takes no arguments"),
        "{}",
        surface.text()
    );
    assert_eq!(project.read("README").as_deref(), Some("changed\n"));
}

#[tokio::test]
async fn before_any_call_there_is_nothing_to_undo_and_no_repository_is_made() {
    let project = Project::new();
    let surface = Surface::choosing(Some(0));
    run(&project, &surface, "").await;
    assert!(
        surface.text().contains("Nothing to undo yet"),
        "{}",
        surface.text()
    );
    assert!(!project.plugin_dir().join("repo").exists());
}

#[tokio::test]
async fn changes_from_an_interrupted_first_call_can_be_picked_and_undone() {
    let project = Project::new();
    project.turn("go").await;
    project
        .interrupted_call("Edit the readme", |p| {
            p.write("README", "half done\n");
            p.write("new.txt", "made\n");
        })
        .await;
    // No hook ran after the call, so there is no row of its own yet.
    let surface = Surface::choosing(Some(0));
    run(&project, &surface, "").await;

    let offered = surface.offered.lock().unwrap();
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].label, "Changes since the last checkpoint");
    drop(offered);
    assert_eq!(project.read("README").as_deref(), Some("hello\n"));
    assert_eq!(project.read("new.txt"), None);
    assert!(surface.text().contains("Restored"), "{}", surface.text());
}

#[tokio::test]
async fn a_session_that_only_looked_has_nothing_to_undo() {
    let project = Project::new();
    project.turn("look").await;
    project.call("List", "ls", |_| {}).await;
    let surface = Surface::choosing(Some(0));
    run(&project, &surface, "").await;
    assert!(
        surface.text().contains("Nothing to undo yet"),
        "{}",
        surface.text()
    );
}

/// What Servo removes from a closed session is what the manifest lists.
fn trim(project: &Project) {
    for extra in crate::plugin().manifest().extras {
        for path in &*extra.paths {
            let path = project.plugin_dir().join(&**path);
            match path.is_dir() {
                true => std::fs::remove_dir_all(path).expect("a folder"),
                false => drop(std::fs::remove_file(path)),
            }
        }
    }
}

#[tokio::test]
async fn restore_points_that_were_removed_to_free_space_are_said_to_be_gone() {
    let mut project = after_one_edit().await;
    trim(&project);
    // Only a closed session is trimmed, so the next look opens the history again.
    project.reload(crate::settings::Settings {
        max_history: 7,
        exclude: Vec::new(),
    });
    let surface = Surface::choosing(Some(0));
    run(&project, &surface, "").await;
    let gone = "older restore points were removed to free disk space";
    assert!(surface.text().contains(gone), "{}", surface.text());

    // A new history does not hide it, with nothing in it and with a point in it.
    project.turn("look").await;
    let surface = Surface::choosing(Some(0));
    run(&project, &surface, "").await;
    assert!(surface.text().contains(gone), "{}", surface.text());
    project
        .call("Edit the readme", "sed", |p| p.write("README", "again\n"))
        .await;
    let surface = Surface::answering([Some(0), Some(1)]);
    run(&project, &surface, "").await;
    assert_eq!(project.read("README").as_deref(), Some("changed\n"));
}

#[tokio::test]
async fn a_session_with_no_directory_keeps_no_checkpoints() {
    let project = Project::shaped(Shape {
        dir: false,
        ..Shape::default()
    });
    let surface = Surface::choosing(Some(0));
    run(&project, &surface, "").await;
    assert!(
        surface.text().contains("keeps no checkpoints"),
        "{}",
        surface.text()
    );
}

#[tokio::test]
async fn a_directory_that_is_not_a_checkout_is_named() {
    let project = Project::shaped(Shape {
        checkout: false,
        ..Shape::default()
    });
    let surface = Surface::choosing(Some(0));
    run(&project, &surface, "").await;
    assert!(
        surface.text().contains("is not a git checkout"),
        "{}",
        surface.text()
    );
}

#[tokio::test]
async fn a_repository_that_cannot_be_opened_is_reported_not_raised() {
    let project = after_one_edit().await;
    // Not a repository any longer: git refuses, and the command says what it said.
    std::fs::remove_dir_all(project.plugin_dir().join("repo/objects")).expect("removed");
    let surface = Surface::choosing(Some(0));
    let handle: Arc<dyn SessionHandle> = project.handle.clone();
    let result = Undo.run("", &surface, handle).await;
    assert!(result.is_ok(), "{result:?}");
    assert!(!surface.text().is_empty());
    assert_eq!(project.read("README").as_deref(), Some("changed\n"));
}

#[test]
fn the_command_is_named_and_described_for_help() {
    let command = Undo;
    assert_eq!(command.name(), "undo");
    assert!(command.aliases().is_empty());
    assert!(!command.summary().is_empty());
    assert!(command.details().contains("git ignores"));
    assert!(
        !command.cancellable(),
        "a restore must not be dropped half-way"
    );
}
