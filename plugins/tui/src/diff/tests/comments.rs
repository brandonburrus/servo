//! Comments, and the ways from a changed file to the editor and to `/inspect`.

use std::path::Path;

use super::*;
use crate::diff::At;

/// The last turn of [`shop`], with its files in `root`.
fn shop_at(root: Option<&Path>) -> Arc<FakeTree> {
    let tree = shop();
    for (_, compared) in tree.changes.lock().unwrap().iter_mut() {
        if let Ok((set, _)) = compared {
            set.root = root.map(Path::to_path_buf);
        }
    }
    tree
}

/// The screen on the lines of `shop/totals.py`, with the cursor on its first change.
async fn on_totals(tree: &Arc<FakeTree>) -> Surface {
    let mut surface = Surface::over(tree).await;
    surface.press(KeyCode::Down).await;
    surface.press(KeyCode::Enter).await;
    surface
}

/// The file as the last turn left it.
fn write_totals(root: &Path, first: &str) {
    let blank = "\n".repeat(15);
    let between = "\n".repeat(20);
    let text = format!(
        "{first}{blank}def invoice_total(lines, country):\n    total = sum(lines)\n    \
         return total.quantize(CENT, ROUND_HALF_EVEN)\n\n{between}def discount(total, percent):\n    \
         \"\"\"Take a percentage off.\"\"\"\n    off = total * percent / 100\n    return total - off\n"
    );
    std::fs::create_dir_all(root.join("shop")).unwrap();
    std::fs::write(root.join("shop/totals.py"), text).unwrap();
}

impl Surface {
    async fn comment(&mut self, text: &str) {
        self.press(KeyCode::Char('c')).await;
        self.types(text).await;
        self.press(KeyCode::Enter).await;
    }

    fn prompt(&self) -> String {
        self.app.input.draft().text
    }
}

#[tokio::test(start_paused = true)]
async fn a_comment_is_written_under_its_line_and_counted_until_it_is_sent() {
    let mut surface = on_totals(&shop()).await;
    surface.press(KeyCode::Char('c')).await;
    let frame = surface.wide();
    assert!(frame.contains("▏Your comment"), "{frame}");
    assert!(frame.contains("Enter Save  Esc Cancel"), "{frame}");
    // Every key is a letter of it now.
    surface.types("Why `s` & q?").await;
    surface.press(KeyCode::Left).await;
    surface.types("!").await;
    assert!(surface.wide().contains("Why `s` & q!▏?"));
    surface.press(KeyCode::Enter).await;

    surface.press(KeyCode::Char(']')).await;
    surface.press(KeyCode::Char(' ')).await;
    surface.press(KeyCode::Down).await;
    surface.press(KeyCode::Down).await;
    assert!(surface.wide().contains("Space End selection"));
    surface
        .comment("Say what it is a percentage of, and refuse one over 100.")
        .await;
    insta::assert_snapshot!("commented_file", surface.wide());
    surface.press(KeyCode::Esc).await;
    insta::assert_snapshot!("commented_list", surface.wide());

    surface.press(KeyCode::Char('s')).await;
    assert!(surface.app.diff.is_none(), "it closes");
    assert_eq!(
        surface.prompt(),
        "shop/totals.py:18\n\
         > -    return total.quantize(CENT, ROUND_HALF_UP)\n\
         Why `s` & q!?\n\
         \n\
         shop/totals.py:41\n\
         > +    \"\"\"Take a percentage off.\"\"\"\n\
         > +    off = total * percent / 100\n\
         > +    return total - off\n\
         Say what it is a percentage of, and refuse one over 100.\n"
    );
    surface.open(None);
    surface.settle().await;
    assert!(!surface.wide().contains("not sent"));
}

#[tokio::test(start_paused = true)]
async fn what_is_sent_is_pasted_after_what_the_prompt_has() {
    let mut surface = on_totals(&shop()).await;
    surface.app.input.insert("Fix these:");
    surface.comment("/help @README !ls").await;
    surface.press(KeyCode::Char('s')).await;
    let draft = surface.app.input.draft();
    assert!(
        draft.text.starts_with("Fix these:\nshop/totals.py:18\n> -"),
        "{}",
        draft.text
    );
    let at = draft.text.find("@README").expect("it is there");
    assert!(draft.typed_at(0) && !draft.typed_at(at));
}

#[tokio::test(start_paused = true)]
async fn c_goes_on_with_a_comment_and_an_empty_one_goes_away() {
    let mut surface = on_totals(&shop()).await;
    surface.comment("One").await;
    assert!(surface.wide().contains("c Edit comment"));
    surface.press(KeyCode::Char('c')).await;
    surface.types(" two").await;
    surface.press(KeyCode::Esc).await;
    let frame = surface.wide();
    assert!(
        frame.contains("You  One") && !frame.contains("two"),
        "{frame}"
    );
    surface.comment(" two").await;
    assert!(surface.wide().contains("You  One two"));

    // More lines than it was about, which end on the same one.
    surface.press(KeyCode::Up).await;
    surface.press(KeyCode::Char(' ')).await;
    surface.press(KeyCode::Down).await;
    surface.comment("").await;
    assert!(surface.wide().contains("You on 2 lines  One two"));

    surface.press(KeyCode::Char('c')).await;
    surface.chord(KeyCode::Char('u'), KeyModifiers::NONE).await;
    for _ in 0..20 {
        surface.press(KeyCode::Backspace).await;
    }
    surface.press(KeyCode::Enter).await;
    let frame = surface.wide();
    assert!(
        !frame.contains("You") && !frame.contains("not sent"),
        "{frame}"
    );
    surface.press(KeyCode::Char('s')).await;
    assert!(surface.wide().contains("There are no comments to send"));
}

#[tokio::test(start_paused = true)]
async fn a_selection_goes_over_a_gap_in_either_direction_and_esc_ends_it_first() {
    let mut surface = on_totals(&shop()).await;
    surface.press(KeyCode::Char(']')).await;
    surface.press(KeyCode::Char(' ')).await;
    for _ in 0..2 {
        surface.press(KeyCode::Up).await;
    }
    let buffer = surface.buffer(120, 36);
    let fill = |text| cell_of(&buffer, text).1;
    assert_eq!(fill("def discount"), fill("Take a percentage"));
    assert_ne!(fill("def discount"), fill("off = total"));
    surface.press(KeyCode::Char('c')).await;
    surface.press(KeyCode::Esc).await;
    assert!(
        surface.screen().anchor.is_some(),
        "only the writing is over"
    );
    surface.press(KeyCode::Esc).await;
    assert!(surface.screen().anchor.is_none() && surface.screen().open.is_some());

    // The cursor is at the end of what was selected.
    surface.press(KeyCode::Char(' ')).await;
    for _ in 0..2 {
        surface.press(KeyCode::Up).await;
    }
    surface.comment("Both").await;
    surface.press(KeyCode::Char('s')).await;
    assert_eq!(
        surface.prompt(),
        "shop/totals.py:19\n>  \n> \u{22ef}\n>  def discount(total, percent):\n\
         > +    \"\"\"Take a percentage off.\"\"\"\nBoth\n"
    );
}

#[tokio::test(start_paused = true)]
async fn a_comment_quotes_twenty_lines_at_most() {
    let tree = shop();
    let lines: Vec<String> = (1..=23).map(|line| format!("+line {line}")).collect();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let file = changed(
        "long.txt",
        ChangeStatus::Added,
        vec![hunk(0, 1, "", &lines)],
    );
    change(&tree, &ChangeView::Turn, vec![file]);
    let mut surface = Surface::over(&tree).await;
    surface.press(KeyCode::Enter).await;
    surface.press(KeyCode::Char(' ')).await;
    surface.chord(KeyCode::End, KeyModifiers::CONTROL).await;
    surface.comment("Shorter").await;
    let text = surface.screen().comments.message();
    assert!(text.starts_with("long.txt:1\n> +line 1\n"), "{text}");
    assert!(
        text.ends_with("> +line 20\n> \u{2026} 3 more lines\nShorter\n"),
        "{text}"
    );
    surface.press(KeyCode::Char('s')).await;
    assert!(
        surface.app.input.text().starts_with("[Pasted 23 lines]"),
        "{}",
        surface.app.input.text()
    );
}

#[tokio::test(start_paused = true)]
async fn a_comment_follows_its_lines_and_says_when_they_changed() {
    let project = tempfile::tempdir().unwrap();
    write_totals(project.path(), "");
    let mut surface = on_totals(&shop_at(Some(project.path()))).await;
    surface.press(KeyCode::Down).await;
    surface.comment("Which rounding?").await;

    // Two lines more above it.
    write_totals(project.path(), "import os\n\n");
    surface.press(KeyCode::Char('s')).await;
    let sent = surface.prompt();
    assert!(sent.starts_with("shop/totals.py:20\n"), "{sent}");

    write_totals(project.path(), "");
    surface.app.input.clear();
    surface.open(None);
    surface.settle().await;
    surface.press(KeyCode::Down).await;
    surface.press(KeyCode::Enter).await;
    surface.press(KeyCode::Down).await;
    surface.comment("Which rounding?").await;
    std::fs::write(project.path().join("shop/totals.py"), "pass\n").unwrap();
    // The view is the same, so it is looked at when the screen opens.
    surface.press(KeyCode::Esc).await;
    surface.press(KeyCode::Esc).await;
    assert!(surface.app.diff.is_none());
    surface.open(None);
    surface.settle().await;
    surface.press(KeyCode::Down).await;
    let frame = surface.wide();
    assert!(
        frame.contains("The file changed here since, so this may be out of date"),
        "{frame}"
    );
    surface.press(KeyCode::Char('s')).await;
    let sent = surface.prompt();
    assert!(
        sent.starts_with(
            "shop/totals.py:18 (may be out of date)\n> +    return total.quantize(CENT, ROUND_HALF_EVEN)\n"
        ),
        "{sent}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_comment_is_shown_where_its_line_would_be_in_a_view_without_it() {
    let tree = shop();
    let mut surface = on_totals(&tree).await;
    surface.press(KeyCode::Char(']')).await;
    surface.comment("Here").await;
    let (file, _) = totals();
    let shorter = changed(
        &file.path,
        ChangeStatus::Modified,
        vec![hunk(16, 16, "", &["-a", "+b"])],
    );
    change(&tree, &ChangeView::Session, vec![shorter]);
    surface.press(KeyCode::Esc).await;
    surface.press(KeyCode::Tab).await;
    surface.press(KeyCode::Tab).await;
    let frame = surface.wide();
    assert!(frame.contains("You on line 41  Here"), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn the_work_of_an_agent_has_comments_of_its_own() {
    let mut surface = Surface::over(&shop()).await;
    for _ in 0..3 {
        surface.press(KeyCode::Down).await;
    }
    surface.press(KeyCode::Enter).await;
    surface.press(KeyCode::Char('c')).await;
    assert!(
        surface
            .wide()
            .contains("Open the file first, then comment on a line")
    );
    surface.press(KeyCode::Enter).await;
    surface.comment("Not used").await;
    surface.press(KeyCode::Esc).await;
    assert!(surface.wide().contains("1 comment    "));
    surface.press(KeyCode::Esc).await;
    let frame = surface.wide();
    assert!(frame.contains("1 comment not sent"), "{frame}");
    surface.press(KeyCode::Char('s')).await;
    assert_eq!(
        surface.prompt(),
        "csv-export: shop/export.py:1\n> +import csv\nNot used\n"
    );
}

#[tokio::test(start_paused = true)]
async fn files_that_changed_do_not_move_the_lines_under_a_comment_that_is_written() {
    let tree = shop();
    let mut surface = on_totals(&tree).await;
    surface.press(KeyCode::Char('c')).await;
    surface.types("Half").await;
    change(&tree, &ChangeView::Turn, vec![readme()]);
    surface.app.diff.as_mut().unwrap().level.again = true;
    surface.settle().await;
    assert!(surface.wide().contains("Half▏"));
    surface.press(KeyCode::Enter).await;
    let frame = surface.wide();
    assert!(
        frame.contains("README.md") && !frame.contains("totals.py"),
        "{frame}"
    );
    assert!(
        frame.contains("1 comment not sent"),
        "its file is gone: {frame}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_long_comment_is_in_view_with_its_line() {
    let mut surface = on_totals(&shop()).await;
    surface.press(KeyCode::Char(']')).await;
    surface.press(KeyCode::Down).await;
    surface.press(KeyCode::Down).await;
    surface.press(KeyCode::Char('c')).await;
    surface.app.paste(&"word after\nword ".repeat(12));
    surface.types("END").await;
    let frame = surface.frame(60, 16);
    assert!(
        frame.contains("END▏") && frame.contains("return total - off"),
        "{frame}"
    );
    surface.press(KeyCode::Enter).await;
    let frame = surface.frame(60, 16);
    assert!(
        frame.contains("END") && frame.contains("return total - off"),
        "{frame}"
    );
    for (width, height) in [(24, 8), (30, 9), (47, 40), (111, 12)] {
        surface.frame(width, height);
        surface.press(KeyCode::PageUp).await;
        surface.frame(width, height);
        surface.press(KeyCode::Char('c')).await;
        surface.frame(width, height);
        surface.press(KeyCode::Esc).await;
        surface.press(KeyCode::PageDown).await;
    }
}

#[tokio::test(start_paused = true)]
async fn the_editor_opens_the_file_at_the_line() {
    let root = Path::new("/work/shop");
    let mut surface = on_totals(&shop_at(Some(root))).await;
    let e = KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE);
    let at = |line| {
        Action::Open(At {
            file: root.join("shop/totals.py"),
            line: Some(line),
        })
    };
    // A line that is gone is where the one after it is now.
    assert_eq!(surface.app.key(e), at(18));
    surface.press(KeyCode::Char(']')).await;
    surface.press(KeyCode::Down).await;
    assert_eq!(surface.app.key(e), at(42));
    surface.press(KeyCode::Esc).await;
    assert_eq!(surface.app.key(e), at(18), "the first change");

    surface.app.status = crate::app::Status::Thinking;
    assert_eq!(surface.app.key(e), Action::None);
    let frame = surface.wide();
    assert!(
        frame.contains("A turn is running, so the editor waits"),
        "{frame}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_file_that_is_nowhere_does_not_open() {
    let tree = shop_at(Some(Path::new("/work")));
    let gone = changed(
        "old.txt",
        ChangeStatus::Deleted,
        vec![hunk(1, 0, "", &["-x"])],
    );
    change(&tree, &ChangeView::Session, vec![gone]);
    let mut surface = Surface::on(&tree, Some(ChangeView::Session)).await;
    surface.press(KeyCode::Char('e')).await;
    assert!(
        surface
            .wide()
            .contains("A deleted file has nothing to open")
    );

    let mut surface = Surface::over(&shop()).await;
    surface.press(KeyCode::Char('e')).await;
    assert!(
        surface
            .wide()
            .contains("The folder this file was in is gone")
    );
}

#[tokio::test(start_paused = true)]
async fn i_asks_for_the_command_that_changed_the_file() {
    let mut surface = Surface::over(&shop()).await;
    surface.press(KeyCode::Char('i')).await;
    let frame = surface.wide();
    assert!(
        frame.contains("No command is known to have changed this file"),
        "{frame}"
    );
    assert!(!frame.contains("Why it changed"), "{frame}");
    surface.press(KeyCode::Down).await;
    assert!(surface.wide().contains("i Why it changed"));
    let i = KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE);
    assert_eq!(surface.app.key(i), Action::Inspect("call".to_owned()));
    assert!(surface.app.diff.is_some(), "it is there after the page");
    surface.app.command_failed("there is no /inspect", "a hint");
    assert!(surface.wide().contains("there is no /inspect"));
}
