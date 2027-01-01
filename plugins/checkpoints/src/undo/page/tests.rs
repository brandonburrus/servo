use super::*;
use crate::testing::Project;

/// Two messages: the first edited two files and made one, the second edited one again and
/// deleted another.
async fn worked() -> (Project, Points) {
    let project = Project::new();
    project.write("old.txt", "one\ntwo\n");
    project.turn("fix the readme").await;
    project
        .call("Edit the readme", "sed", |p| {
            p.write("README", "changed\n");
            p.write("new.txt", "made\n");
        })
        .await;
    project.end_turn().await;
    project.turn("also clean up").await;
    project
        .call("Clean up", "rm", |p| {
            std::fs::remove_file(p.root.join("old.txt")).expect("removed");
            p.write("README", "changed twice\n");
        })
        .await;
    project.end_turn().await;
    let points = points(&project);
    (project, points)
}

fn points(project: &Project) -> Points {
    let shadow = Arc::new(project.shadow());
    let now = shadow.now().expect("the files");
    let rows = shadow.rows().expect("the points");
    let at = rows[0].at + 120;
    Points::new(shadow, now, rows, false, at)
}

fn files(parts: &[PagePart]) -> Vec<(String, String, Option<LineCounts>)> {
    let files = parts.iter().filter_map(|part| match part {
        PagePart::File {
            path, note, counts, ..
        } => Some((path.clone(), note.clone(), *counts)),
        _ => None,
    });
    files.collect()
}

fn said(parts: &[PagePart]) -> String {
    let said = parts.iter().map(|part| match part {
        PagePart::Text { text, .. } | PagePart::Note { text } => text.clone(),
        PagePart::Heading { text, .. } => format!("# {text}"),
        PagePart::Field { name, value, .. } => format!("{name}: {value}"),
        _ => String::new(),
    });
    said.collect::<Vec<_>>().join("\n")
}

#[tokio::test]
async fn the_points_are_under_the_messages_that_led_to_them() {
    let (_project, points) = worked().await;
    let page = points.browser();
    let texts: Vec<&str> = page.rows.iter().map(|row| row.text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "\u{201c}also clean up\u{201d}",
            "Clean up",
            "\u{201c}fix the readme\u{201d}",
            "Edit the readme",
        ]
    );
    assert_eq!(page.rows[3].under, Some(2));
    assert_eq!(page.rows[0].kind, BrowserRowKind::Label);
    assert_eq!(page.rows[1].cells[0].text, "2m");
}

/// Going back to the older one undoes both, so its files are those of both, each once.
#[tokio::test]
async fn a_point_says_what_going_back_to_it_does_to_the_files_now() {
    let (_project, points) = worked().await;
    let count = |added, removed| Some(LineCounts::new(added, removed));
    let of = |path: &str, note: &str, counts| (path.to_owned(), note.to_owned(), counts);

    let latest = points.read(1, Sheet::Details);
    assert!(said(&latest).contains("It is the latest change"));
    assert!(said(&latest).contains("Your line: also clean up"));
    assert_eq!(
        files(&latest),
        [
            of("README", "Changed back", count(1, 1)),
            of("old.txt", "Re-created", count(2, 0)),
        ]
    );
    let first = points.read(3, Sheet::Details);
    assert!(said(&first).contains("This undoes it and the change after it."));
    assert!(said(&first).contains("# 3 files change"));
    assert_eq!(
        files(&first),
        [
            of("README", "Changed back", count(1, 1)),
            of("new.txt", "Removed", count(0, 1)),
            of("old.txt", "Re-created", count(2, 0)),
        ]
    );
    let total = first.iter().find_map(|part| match part {
        PagePart::Heading { counts, .. } => *counts,
        _ => None,
    });
    assert_eq!(total, count(3, 2));
    assert!(points.read(0, Sheet::Details).is_empty(), "a heading");
    assert!(points.read(9, Sheet::Details).is_empty(), "no row");
}

/// What is shown is what a restore then does.
#[tokio::test]
async fn a_restore_does_what_was_shown() {
    let (project, points) = worked().await;
    let shown = points.files(1).expect("the files");
    let undone = project.shadow().undo(points.point(1)).expect("undone");
    let with = |status| -> Vec<String> {
        let files = shown.iter().filter(|file| file.status == status);
        files.map(|file| file.path.clone()).collect()
    };
    assert_eq!(with(ChangeStatus::Modified), undone.changed_back);
    assert_eq!(with(ChangeStatus::Added), undone.recreated);
    assert_eq!(with(ChangeStatus::Deleted), undone.removed);
}

/// Git would call it one file with another name, but a restore takes one away and puts
/// another back.
#[tokio::test]
async fn a_renamed_file_is_two_files() {
    let project = Project::new();
    project.write("a.txt", "the same\nlines\nhere\n");
    project.turn("rename it").await;
    project
        .call("Rename it", "mv", |p| {
            std::fs::rename(p.root.join("a.txt"), p.root.join("b.txt")).expect("renamed");
        })
        .await;
    let files = points(&project).files(0).expect("the files");
    let shown: Vec<_> = files
        .iter()
        .map(|file| (file.path.as_str(), file.status))
        .collect();
    assert_eq!(
        shown,
        [
            ("a.txt", ChangeStatus::Added),
            ("b.txt", ChangeStatus::Deleted)
        ]
    );
}

#[tokio::test]
async fn work_that_no_point_holds_yet_is_said_to_be_saved_first() {
    let (project, points) = worked().await;
    assert!(!said(&points.read(1, Sheet::Details)).contains("saved first"));
    project.write("mine.txt", "by hand\n");
    let points = self::points(&project);
    let details = said(&points.read(1, Sheet::Details));
    assert!(
        details.contains("1 file changed since the last command. That is saved first"),
        "{details}"
    );
}

#[tokio::test]
async fn files_that_are_as_they_were_are_said_to_be() {
    let (project, before) = worked().await;
    project.shadow().undo(before.point(0)).expect("undone");
    let points = points(&project);
    // The undo is the newest point now, under no message.
    let page = points.browser();
    assert_eq!(page.rows[0].text, "Between your messages");
    let details = said(&points.read(3, Sheet::Details));
    assert!(details.contains("already as they were"), "{details}");
}

#[tokio::test]
async fn a_point_whose_content_is_gone_says_why() {
    let (project, points) = worked().await;
    std::fs::remove_dir_all(project.plugin_dir().join("repo/objects")).expect("removed");
    let details = said(&points.read(1, Sheet::Details));
    assert!(details.contains("# It can't be restored"), "{details}");
    assert!(points.asks(0).is_err());
}

#[tokio::test]
async fn a_point_is_found_by_its_words_its_message_and_its_files() {
    let (_project, points) = worked().await;
    assert_eq!(points.find("CLEAN"), [1]);
    assert_eq!(points.find("fix the"), [3]);
    assert_eq!(points.find("old.txt"), [1]);
    assert_eq!(points.find("readme"), [1, 3]);
    assert!(points.find("nothing says this").is_empty());
}

#[tokio::test]
async fn the_question_says_how_much_is_undone() {
    let (_project, points) = worked().await;
    assert_eq!(
        said(&points.asks(1).expect("a question")),
        "Edit the readme, and the change after it. 3 files change. You can undo this too."
    );
    assert_eq!(
        said(&points.asks(0).expect("a question")),
        "Clean up. 2 files change. You can undo this too."
    );
    assert_eq!(points.named(&points.point(1).seq.to_string()), Some(1));
    assert_eq!(points.named("no number"), None);
    assert_eq!(points.named("99"), None);
}

#[tokio::test]
async fn a_file_shows_the_lines_that_go_and_the_ones_that_come_back() {
    let (_project, points) = worked().await;
    let restored = Restored::new(&points, points.files(1).expect("the files"));
    let page = restored.browser();
    let rows: Vec<_> = page
        .rows
        .iter()
        .map(|row| {
            let cells: Vec<&str> = row.cells.iter().map(|cell| cell.text.as_str()).collect();
            (row.mark.text.as_str(), row.text.as_str(), cells)
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("~", "README", vec!["+1", "-1"]),
            ("✗", "new.txt", vec!["", "-1"]),
            ("+", "old.txt", vec!["+2", ""]),
        ]
    );
    assert_eq!(page.rows[0].cells[1].tone, Role::Alert, "removals are red");

    let parts = restored.read(0, Sheet::Details);
    assert!(said(&parts).starts_with("# Changed back"));
    let Some(PagePart::Diff {
        diff: FileDiff::Hunks { hunks },
        ..
    }) = parts.get(1)
    else {
        panic!("{parts:?}");
    };
    let lines: Vec<_> = hunks[0]
        .lines
        .iter()
        .map(|line| (line.side, line.text.as_str()))
        .collect();
    use servo_agent_plugin_sdk::LineSide::{After, Before};
    assert_eq!(lines, [(Before, "changed twice"), (After, "hello")]);
    assert_eq!(restored.find("HELLO"), [0]);
    assert_eq!(restored.find("old.txt"), [2]);
    assert!(restored.read(9, Sheet::Details).is_empty());
}

#[tokio::test]
async fn a_file_without_lines_says_what_changes() {
    use std::os::unix::fs::PermissionsExt;
    let project = Project::new();
    project.write("empty", "");
    project.write("run.sh", "true\n");
    project.write("logo", "a\0b");
    project.turn("go").await;
    project
        .call("Change them", "x", |p| {
            std::fs::remove_file(p.root.join("empty")).expect("removed");
            p.write("made", "");
            p.write("logo", "a\0c");
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(p.root.join("run.sh"), mode).expect("chmod");
        })
        .await;
    let points = points(&project);
    let restored = Restored::new(&points, points.files(0).expect("the files"));
    let parts = |row| restored.read(row, Sheet::Details);
    assert!(said(&parts(0)).contains("comes back is empty"));
    assert!(matches!(
        parts(1).get(1),
        Some(PagePart::Diff {
            diff: FileDiff::Binary,
            ..
        })
    ));
    assert!(said(&parts(2)).contains("The file is empty."));
    assert!(said(&parts(3)).contains("Only its permissions change."));
    std::fs::remove_dir_all(project.plugin_dir().join("repo/objects")).expect("removed");
    assert_eq!(parts(1).len(), 2, "why it cannot be read");
}
