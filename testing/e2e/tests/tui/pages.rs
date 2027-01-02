//! `/undo` and `/worktree` over a real session: what their pages show, and what is done
//! from them.

use servo_agent_e2e::common::agents::{runs, says};

use super::diff::{shop, wide};
use super::*;

const DOWN: &str = "\u{1b}[B";
const ESC: &str = "\u{1b}";

/// The person sees what an undo does to each file before they agree to it, and what they
/// agree to is what happens.
#[test]
fn undo_shows_the_files_and_their_lines_and_restores_once_confirmed() {
    let workspace = shop();
    let mock = Mock::start(vec![
        runs("sed -i.old 's/, 2)/, 0)/' shop/totals.py; rm shop/totals.py.old"),
        says("rounded"),
        runs("echo made > new.txt; rm README"),
        says("cleaned"),
        says("understood"),
    ]);
    let read = |path: &str| std::fs::read_to_string(workspace.project.join(path));
    let readme = read("README").expect("a file");
    let mut surface = wide(&workspace, &mock);
    surface.type_at("/undo\r");
    surface.wait_for("There is nothing to undo yet.");
    surface.press_until_gone(ESC, "There is nothing to undo yet.");
    surface.wait_for(SETTLED);
    for (prompt, answer) in [("round it", "rounded"), ("clean up", "cleaned")] {
        surface.type_at(&format!("{prompt}\r"));
        surface.wait_for(answer);
        surface.wait_until_idle();
    }

    surface.type_at("/undo\r");
    surface.wait_for("\u{201c}clean up\u{201d}");
    surface.wait_for("\u{201c}round it\u{201d}");
    surface.wait_for("It is the latest change, so only this one is undone.");
    surface.wait_for_row("+ README", &["Re-created", "+1"]);
    surface.wait_for_row("\u{2717} new.txt", &["Removed", "-1"]);
    surface.type_at(DOWN);
    surface.wait_for("This undoes it and the change after it.");
    surface.wait_for("3 files change");
    surface.wait_for_row("~ shop/totals.py", &["Changed back", "+1 -1"]);

    // Enter only looks, and Esc comes back to the change.
    surface.type_at("\r");
    surface.wait_for("\u{256d} Undo \u{203a} work with an agent \u{2500}");
    surface.type_at("/totals\r");
    surface.wait_for("2 +     return round(sum(lines), 2)");
    surface.wait_for("2 -     return round(sum(lines), 0)");
    surface.wait_for("- goes away, + comes back");
    surface.type_at("r");
    surface.wait_for("Restore the files to before this change?");
    surface.press_until_gone("\r", "Restore the files to before this change?");
    assert!(workspace.project.join("new.txt").exists(), "kept");

    surface.type_at("r");
    surface.wait_for("and the change after it. 3 files change.");
    surface.type_at(DOWN);
    surface.press_until_gone("\r", "Restore the files to before this change?");
    surface.wait_for("Restored the workspace to before");
    surface.wait_for(SETTLED);
    assert_eq!(read("README").expect("it is back"), readme);
    assert!(read("shop/totals.py").expect("a file").contains(", 2)"));
    assert!(!workspace.project.join("new.txt").exists());

    surface.type_at("go on\r");
    surface.wait_for("understood");
    let requests = mock.requests();
    let sent = &last_message(requests.last().expect("a request")).1;
    assert!(sent.starts_with("The user ran /undo"), "{sent}");
    leave_from(&mut surface, 0);
}

/// Every step of one worktree's life, from the page: made, gone to, left, and removed.
#[test]
fn worktrees_are_made_gone_to_and_removed_on_their_page() {
    let workspace = shop();
    let mock = Mock::start(vec![says("hello from the main checkout")]);
    let mut surface = wide(&workspace, &mock);
    surface.type_at("hello\r");
    surface.wait_for("hello from the main checkout");
    surface.wait_until_idle();

    surface.type_at("/worktree\r");
    surface.wait_for("You are here");
    surface.wait_for("this is the main checkout");
    surface.type_at("n");
    surface.wait_for("Name the new worktree");
    surface.type_at("\u{15}Not this\r");
    surface.wait_for("It must start with a lowercase letter or a digit");
    surface.type_at("\u{15}second\r");
    surface.wait_for("Opened a new session in");
    surface.wait_for("agents/second");

    // The session that was left goes on in the main checkout, so that is in use.
    surface.type_at("/worktree\r");
    surface.wait_for("\u{25cf} second");
    surface.wait_for("In use");
    surface.type_at(DOWN);
    surface.wait_for("Enter Go to its session");
    surface.type_at("\r");
    surface.wait_for("hello from the main checkout");
    surface.wait_for(SETTLED);

    // A worktree that nobody is in can be removed, which says what goes with it.
    let made = workspace.git(&["worktree", "list", "--porcelain"]);
    let root = made
        .lines()
        .find_map(|line| line.strip_prefix("worktree ")?.strip_suffix("/second"))
        .expect("the worktree")
        .to_owned();
    let spare = std::path::Path::new(&root).join("spare");
    let path = spare.display().to_string();
    workspace.git(&["worktree", "add", "--quiet", "-b", "agents/spare", &path]);
    std::fs::write(spare.join("scratch"), "left by hand").expect("a file");
    surface.type_at("/worktree\r");
    surface.wait_for("  spare");
    surface.type_at("/spare\r");
    surface.wait_for("none is using it");
    surface.type_at("x");
    surface.wait_for("Remove agents/spare?");
    surface.wait_for("These were never committed, and are deleted");
    surface.wait_for("scratch");
    surface.press_until_gone("\r", "Remove agents/spare?");
    assert!(spare.exists(), "Enter alone keeps it");
    surface.type_at("x");
    surface.wait_for("Remove agents/spare?");
    surface.type_at(DOWN);
    surface.press_until_gone("\r", "Remove agents/spare?");
    surface.wait_for("Removed ");
    assert!(!spare.exists());
    surface.wait_for("Nothing matches");

    // Esc ends the search, and then closes the page. The first one can come before the
    // command is through with the removal.
    surface.press_until_gone(ESC, "Nothing matches");
    surface.press_until_gone(ESC, "\u{256d} Worktrees ");
    surface.wait_for(SETTLED);
    leave_from(&mut surface, 0);
}
