//! `/diff` over a real session: what each view compares, and what it never does.

use serde_json::json;
use servo_agent_e2e::common::agents::{after, says};

use super::*;

const DOWN: &str = "\u{1b}[B";
const ESC: &str = "\u{1b}";
const TAB: &str = "\t";
const CTRL_R: &str = "\u{12}";

/// A project with a file of code in it, on a branch of its own.
pub(super) fn shop() -> Workspace {
    let workspace = Workspace::repo();
    workspace.configure(&json!({"sandbox": {"mode": "none"}}));
    workspace.write(
        "shop/totals.py",
        "def total(lines):\n    return round(sum(lines), 2)\n",
    );
    workspace.git(&["add", "."]);
    workspace.git(&["commit", "--quiet", "-m", "add totals"]);
    workspace.git(&["switch", "--quiet", "-c", "fix/cents"]);
    workspace
}

/// A surface over `workspace` in a terminal wide enough for a file beside the list.
pub(super) fn wide(workspace: &Workspace, mock: &Mock) -> Surface {
    if workspace.project.join(".git").exists() {
        workspace.succeeds(mock, &["trust", "grant"]);
    }
    let mut surface = over(workspace, &[], mock);
    surface.wait_until_ready();
    let size = PtySize {
        rows: 36,
        cols: 130,
        pixel_width: 0,
        pixel_height: 0,
    };
    surface.screen = Screen::new(130, 36);
    surface.master.resize(size).expect("the pty takes a size");
    surface.wait_for(SETTLED);
    surface
}

/// Whether a file under `dir` has a path that ends in `path`.
fn holds(dir: &Path, path: &str) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .any(|found| found.ends_with(path) || (found.is_dir() && holds(&found, path)))
    })
}

#[test]
fn each_view_compares_what_it_says() {
    let workspace = shop();
    let mock = Mock::start(vec![
        runs("echo from the first turn > first.txt; echo 'more' >> README"),
        says("the first is done"),
        runs(
            "sed -i.old 's/round(sum(lines), 2)/to_cents(sum(lines))/' shop/totals.py; \
             rm shop/totals.py.old",
        ),
        says("the second is done"),
    ]);
    // What was there before the session is in no view of it.
    workspace.write("before.txt", "mine\n");
    let mut surface = wide(&workspace, &mock);
    surface.type_at("start\r");
    surface.wait_for("the first is done");
    surface.wait_until_idle();
    surface.type_at("round once at the end\r");
    surface.wait_for("the second is done");
    surface.wait_until_idle();
    // Only what came while the turn ran counts, and it is over once its end is kept.
    wait_until(&surface, "the end of the turn", || {
        holds(&workspace.home, "refs/servo/turn-end")
    });
    workspace.write("after.txt", "mine\n");

    surface.type_at("/diff\r");
    surface.wait_for("Diff \u{b7} 1 file \u{b7} +1 -1");
    surface.wait_for("Since you asked \u{201c}round once at the end\u{201d}.");
    surface.wait_for("2 +     return to_cents(sum(lines))");
    surface.wait_for("2 -     return round(sum(lines), 2)");
    surface.wait_for("Changed by  work with an agent");

    surface.type_at(TAB);
    surface.wait_for("Since the last commit, \u{201c}add totals\u{201d}.");
    surface.wait_for_row("A before.txt", &["+1"]);
    surface.wait_for_row("A after.txt", &["+1"]);
    surface.wait_for_row("M README", &["+1"]);

    surface.type_at(TAB);
    surface.wait_for("Since before this session's first turn.");
    surface.wait_for_row("A first.txt", &["+1"]);
    surface.wait_until_gone("before.txt");

    workspace.git(&["commit", "--quiet", "-am", "cents"]);
    surface.type_at(TAB);
    surface.wait_for("Since fix/cents left main.");
    surface.wait_for_row("M totals.py", &["+1", "-1"]);
    surface.wait_for_row("A before.txt", &[]);

    surface.type_at(ESC);
    surface.wait_for(SETTLED);
    assert_eq!(mock.received(), 4, "it asks no model");
    leave_from(&mut surface, 0);
}

#[test]
fn it_follows_a_turn_that_runs_and_shows_what_came_since_when_asked() {
    let workspace = shop();
    let mock = Mock::start(vec![
        runs("echo one > one.txt; until test -e go; do sleep 0.05; done; echo two > two.txt"),
        says("done"),
    ]);
    let mut surface = wide(&workspace, &mock);
    surface.type_at("work\r");
    wait_until(&surface, "the first file", || {
        workspace.project.join("one.txt").exists()
    });
    surface.type_at("/diff\r");
    surface.wait_for("still running");
    surface.wait_for_row("A one.txt", &["+1"]);
    workspace.write("go", "");
    surface.wait_for("Files changed since you opened this  Ctrl+R shows them");
    surface.wait_until_gone("still running");
    surface.type_at(CTRL_R);
    surface.wait_for("Showing the files as they are now");
    surface.wait_for_row("A two.txt", &["+1"]);
    surface.type_at(CTRL_R);
    surface.wait_for("Nothing has changed since");
}

/// The work of an agent that has a copy of its own is behind a row of its own, and in no
/// other view.
#[test]
fn the_work_of_an_agent_in_its_own_copy_is_a_row_to_go_into() {
    let workspace = shop();
    let mock = Mock::start(vec![
        runs("agent start --worktree --name exporter 'write the export'"),
        to(
            "write the export",
            after(2, runs("echo 'import csv' > shop/export.py")),
        ),
        to("write the export", says("it is written")),
        says("waiting"),
        says("all done"),
    ]);
    let mut surface = wide(&workspace, &mock);
    surface.type_at("have it exported\r");
    surface.wait_for("all done");
    surface.wait_until_idle();
    surface.type_at("/diff\r");
    surface.wait_for("The last turn changed no files.");
    surface.wait_for("In an agent's own copy");
    surface.wait_for("Task    write the export");
    surface.type_at("\r");
    surface.wait_for("Diff \u{203a} Agent exporter \u{203a} shop/export.py");
    surface.wait_for("1 + import csv");
    surface.type_at(ESC);
    surface.wait_for("In an agent's own copy");
    assert!(!workspace.project.join("shop/export.py").exists());
}

/// Nothing a repository configures runs, whatever view is opened, and an attribute hides
/// no change.
#[test]
fn a_repository_can_neither_run_a_program_nor_hide_a_change() {
    let workspace = shop();
    let ran = workspace.project.join("ran");
    let trap = |name: &str| format!("touch {}.{name}; cat", ran.display());
    for (key, value) in [
        ("filter.trap.clean", trap("clean")),
        ("filter.trap.smudge", trap("smudge")),
        ("filter.trap.process", trap("process")),
        ("diff.external", trap("external")),
        ("diff.trap.command", trap("command")),
        ("diff.trap.textconv", trap("textconv")),
        ("core.fsmonitor", trap("fsmonitor")),
    ] {
        workspace.git(&["config", key, &value]);
    }
    let mock = Mock::start(vec![
        runs(
            "printf '*.py -diff\\n*.bin filter=trap diff=trap\\n' > .gitattributes; \
             echo 'x = 1' > shop/hidden.py; echo stored > model.bin",
        ),
        says("done"),
    ]);
    let mut surface = wide(&workspace, &mock);
    surface.type_at("work\r");
    surface.wait_for("done");
    surface.wait_until_idle();
    surface.type_at("/diff uncommitted\r");
    surface.wait_for_row("A hidden.py", &["+1"]);
    surface.wait_for_row("model.bin", &["filtered"]);
    surface.type_at("/");
    surface.type_at("x = 1");
    surface.wait_for("1 of ");
    surface.wait_for("1 + x = 1");
    surface.type_at(ESC);
    surface.wait_until_gone("1 of ");
    for view in ["Session", "Branch", "Last turn"] {
        surface.type_at(TAB);
        surface.wait_for(&format!("Diff \u{203a} {view}"));
        surface.wait_for_row("A hidden.py", &["+1"]);
    }
    let left: Vec<_> = std::fs::read_dir(&workspace.project)
        .expect("the project")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("ran."))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn without_a_plugin_or_a_checkout_it_says_what_is_missing() {
    let workspace = shop();
    workspace.configure(&json!({"checkpoints": {"disabled": true}}));
    let mock = Mock::start(Vec::new());
    let mut surface = wide(&workspace, &mock);
    surface.type_at("/diff\r");
    surface.wait_for("Diff \u{203a} Uncommitted");
    surface.wait_for("needs a git checkout and the checkpoints plugin");
    surface.wait_for("Everything is committed.");
    surface.type_at(ESC);
    surface.wait_for(SETTLED);
    surface.type_at("/diff HEAD\r");
    surface.wait_for("/diff has no view called HEAD");
    drop(surface);

    let nowhere = Workspace::new();
    let mut surface = wide(&nowhere, &mock);
    surface.type_at("/diff\r");
    surface.wait_for("There is nothing to compare here.");
}

/// The target of the spec: at most 300 ms for 200 files, from the key to the list.
#[test]
fn it_opens_on_two_hundred_files_at_once() {
    let workspace = shop();
    let lines: String = (0..200).map(|line| format!("line {line}\n")).collect();
    for file in 0..200 {
        workspace.write(&format!("src/d{}/f{file}.txt", file % 10), &lines);
    }
    let mock = Mock::start(Vec::new());
    let mut surface = wide(&workspace, &mock);
    let began = Instant::now();
    surface.type_at("/diff uncommitted\r");
    surface.wait_for("200 files \u{b7} +40000");
    let took = began.elapsed();
    // Room for a build without optimizations and a machine that runs other tests.
    assert!(took < Duration::from_secs(3), "{took:?}");
    eprintln!("opened in {took:?}");
    surface.type_at(DOWN);
    surface.wait_for("Diff \u{203a} Uncommitted \u{203a} src/d0/f10.txt");
}
