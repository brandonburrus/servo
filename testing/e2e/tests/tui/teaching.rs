//! What the terminal shows of the keys, the branch and the line that is written.

use super::*;

fn configured(scratch: &Path, config: &str) {
    std::fs::create_dir_all(scratch.join(".servo")).expect("a config directory");
    std::fs::write(scratch.join(".servo/config.json"), config).expect("a user config");
}

/// `symbols` draws the keys as a Mac does, on every system, and `/reload` takes a change.
#[test]
#[cfg(not(target_os = "macos"))]
fn keys_are_named_as_the_owner_has_them() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    configured(scratch.path(), r#"{"tui": {"key_names": "symbols"}}"#);
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    // A key held with Shift is in words even so.
    surface.wait_for("Shift+Enter Newline");
    surface.wait_for("⌃O Browse");
    assert!(
        !surface.screen.text().contains("Ctrl+"),
        "{}",
        surface.screen.text()
    );

    // A click on a key is that key, however it is named.
    surface.type_at("above");
    surface.wait_for("│ above");
    surface.click("Shift+Enter Newline");
    surface.type_at("below");
    surface.wait_for("│ below");
    surface.type_at("\u{3}");
    surface.wait_until_gone("│ below");

    // Either spelling finds a key.
    surface.type_at("/keybinds ctrl+o\r");
    surface.wait_for("⌃O");
    surface.wait_for("⌃R Reset");
    surface.type_at("\u{1b}");
    surface.wait_for("/ to search");
    surface.type_at("\u{1b}");
    surface.wait_for("Shift+Enter Newline");

    configured(scratch.path(), r#"{"tui": {"key_names": "words"}}"#);
    surface.type_at("/reload\r");
    surface.wait_for("Ctrl+O Browse");
    leave_from(&mut surface, 0);
}

/// A switch that a `!` line made, and one that another program made, are both on screen
/// without a turn or a command between.
#[test]
fn the_title_row_follows_the_branch() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let project = committed_project(scratch.path());
    git_in(&project, &["branch", "elsewhere"]);
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start_in(&project, scratch.path(), &[], &mock);
    surface.trust_the_project();
    surface.wait_until_ready();
    surface.wait_for("~/project ⤷ main");

    surface.type_at("!git switch --quiet -c from-the-line\r");
    surface.wait_for("~/project ⤷ from-the-line");

    git_in(&project, &["switch", "--quiet", "elsewhere"]);
    surface.wait_for("~/project ⤷ elsewhere");
    leave_from(&mut surface, 0);
}

/// Markdown only changes how a line looks: the model gets every character of it.
#[test]
fn a_line_with_markdown_is_sent_as_it_was_typed() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![saying("done")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    let line = "keep **both** `marks` and # this";
    surface.type_at(line);
    surface.wait_for(line);
    // Bold, which nothing else on this screen is.
    surface.wait_for_paint("\u{1b}[1m");
    surface.type_at("\r");
    surface.wait_for("done");
    assert_eq!(last_message(&mock.requests()[0]).1, line);
    leave_from(&mut surface, 0);
}
