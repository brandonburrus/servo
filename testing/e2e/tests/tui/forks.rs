//! `/fork` and `/fork take` over real sessions: what the pages show, and what is done from
//! them.

use servo_agent_e2e::common::agents::{runs, says};

use super::diff::{shop, wide};
use super::*;

const DOWN: &str = "\u{1b}[B";

/// The person chooses the files of a fork, looks at what it did in the fork itself and from
/// its source, where the fork is still open in a process of its own, and takes it.
#[test]
fn what_a_fork_did_is_looked_at_and_taken() {
    let workspace = shop();
    let mock = Mock::start(vec![
        says("hello yourself"),
        runs("echo later > later.txt"),
        says("wrote it"),
        runs("sed -i.old 's/, 2)/, 0)/' shop/totals.py; rm shop/totals.py.old"),
        says("rounded"),
        runs("echo two >> README"),
        says("added"),
        says("understood"),
    ]);
    let here = |path: &str| workspace.project.join(path);
    let read = |path: &str| std::fs::read_to_string(here(path)).unwrap_or_default();
    let readme = read("README");
    let mut surface = wide(&workspace, &mock);
    for (prompt, answer) in [("hello", "hello yourself"), ("write", "wrote it")] {
        surface.type_at(&format!("{prompt}\r"));
        surface.wait_for(answer);
        surface.wait_until_idle();
    }

    surface.type_at("/fork 1\r");
    surface.wait_for("Fork from turn 1");
    surface.wait_for("as they were when turn 1 ended");
    surface.wait_for_row("+ later.txt", &["New", "+1"]);
    surface.type_at(DOWN);
    surface.wait_for("files as they are, uncommitted changes");
    surface.type_at("\r");
    surface.wait_for("Forked at turn 1. This is the copy, on branch agents/");
    surface.wait_for("Files: as they are now");
    surface.wait_for(SETTLED);
    let text = surface.screen.text();
    let source = text
        .split_once("/resume ")
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .expect("the way back")
        .to_owned();

    // In the fork, its own changes are meant.
    surface.type_at("round it\r");
    surface.wait_for("rounded");
    surface.wait_until_idle();
    surface.type_at("/fork take\r");
    surface.wait_for("Bring these changes back");
    surface.wait_for("1 file");
    surface.type_at(DOWN);
    surface.wait_for("2 -     return round(sum(lines), 2)");
    surface.wait_for("2 +     return round(sum(lines), 0)");
    assert!(read("shop/totals.py").contains(", 2)"), "only looked at");
    surface.type_at("t");
    surface.wait_for("Took 1 file from agents/");
    surface.wait_for(SETTLED);
    assert!(read("shop/totals.py").contains(", 0)"));

    // From the source, what is new since is found in the list.
    surface.type_at("add a line\r");
    surface.wait_for("added");
    surface.wait_until_idle();
    surface.type_at(&format!("/resume {source}\r"));
    surface.wait_for("wrote it");
    surface.wait_for(SETTLED);
    surface.type_at("/fork take\r");
    surface.wait_for("1 file to take");
    surface.wait_for_row("~ README", &["Changed", "+1"]);
    surface.type_at("\r");
    surface.wait_for("Bring these changes back");
    surface.type_at("t");
    surface.wait_for("/fork take --undo puts them back.");
    surface.wait_for(SETTLED);
    assert_eq!(read("README"), format!("{readme}two\n"));

    surface.type_at("/fork take --undo\r");
    surface.wait_for("Put back 1 file in ");
    surface.wait_for(SETTLED);
    assert_eq!(read("README"), readme);
    assert!(read("shop/totals.py").contains(", 0)"), "the take before");

    surface.type_at("go on\r");
    surface.wait_for("understood");
    let requests = mock.requests();
    let sent = &last_message(requests.last().expect("a request")).1;
    assert!(sent.contains("shop/totals.py"), "{sent}");
    leave_from(&mut surface, 0);
}
