//! Which edits of the project's own files run without a review.
//!
//! Only a sandboxed session has any, and no sandbox works on every platform, so these
//! run in an executor that only says it is one. What it would hold back is not in them.

use serde_json::json;
use servo_agent_e2e::common::agents::{runs, says, to};

use super::World;

/// A project with an ignored file, a tracked one that is ignored too, a folder that
/// holds one, and a link that leads out.
fn furnished(world: World) -> World {
    let work = &world.workspace;
    work.write(".gitignore", "*.log\n");
    work.write("notes.txt", "one\ntwo\n");
    work.write("tracked.log", "kept by Git\n");
    work.write("full/a.txt", "a\n");
    work.write("full/b.log", "ignored\n");
    work.git(&[
        "add",
        "-f",
        ".gitignore",
        "notes.txt",
        "tracked.log",
        "full/a.txt",
    ]);
    work.git(&["commit", "--quiet", "-m", "furnish"]);
    work.write("ignored.log", "not in Git\n");
    std::os::unix::fs::symlink(&work.home, work.project.join("out")).expect("a link");
    world
}

fn sed(script: &str) -> String {
    let in_place = if cfg!(target_os = "macos") {
        "-i ''"
    } else {
        "-i"
    };
    format!("sed {in_place} '{script}' notes.txt")
}

#[test]
fn a_plain_project_edit_that_can_be_undone_is_not_reviewed() {
    let (substitute, delete) = (sed("s/one/ONE/gi"), sed("/two/d"));
    let world = World::running(
        &[
            "touch made",
            "mkdir -p deep/er",
            "cat > deep/er/a.rs <<'EOF'\nfn main() {}\nEOF",
            "cp notes.txt copy.txt && mv copy.txt deep/moved.txt",
            "echo more | tee -a deep/moved.txt",
            &substitute,
            &delete,
            "rm deep/moved.txt",
            "echo end >> notes.txt",
        ],
        [],
    );
    let world = furnished(world).sandboxed();
    world.goes();
    assert!(world.reviewed().is_empty(), "{:?}", world.reviewed());
    assert!(world.refusals().is_empty() && world.records("permission.reviewed").is_empty());
    let ran = world.records("tool.started");
    assert!(ran.iter().all(|ran| ran["allowed"]["by"] == "project_edit"));
    let notes = std::fs::read_to_string(world.workspace.project.join("notes.txt"));
    assert_eq!(notes.expect("the notes"), "ONE\nend\n");
    assert!(world.has("deep/er/a.rs") && !world.has("deep/moved.txt"));
}

#[test]
fn an_edit_that_leads_out_or_cannot_be_undone_is_reviewed() {
    let (writes, flagged, runs) = (
        sed("w copied"),
        sed("s/one/1/w copied"),
        sed("s/one/date/e"),
    );
    let lines = [
        // An option that Servo does not list, and a command it does not.
        "cp -l notes.txt hard",
        "python3 -c pass",
        // Outside the project, by a link and as a source.
        "touch out/planted",
        "cp /etc/hosts here",
        // What no checkpoint holds.
        "echo x > ignored.log",
        "echo x > tracked.log",
        "echo x > new.log",
        "rm -r full",
        "touch .git/planted",
        // A `sed` that writes elsewhere or runs something.
        &writes,
        &flagged,
        &runs,
    ];
    let world = furnished(World::running(&lines, [])).sandboxed();
    world.goes();
    assert_eq!(world.reviewed(), lines);
    let fact = r#"Their names, as the agent wrote them: \"ignored.log\"."#;
    assert!(
        world.reviews()[4].shown.contains(fact),
        "{}",
        world.reviews()[4].shown
    );
}

#[test]
fn without_a_sandbox_or_checkpoints_every_edit_is_reviewed() {
    let lines = ["touch made", "echo x > notes.txt"];
    let unconfined = furnished(World::running(&lines, []));
    let unsaved = furnished(World::running(&lines, []))
        .sandboxed()
        .with(&json!({"checkpoints": {"disabled": true}}));
    for world in [unconfined, unsaved] {
        world.goes();
        assert_eq!(world.reviewed(), lines);
    }
}

#[test]
fn an_agents_edit_is_plain_in_its_own_worktree_only() {
    for (start, reviewed) in [
        ("agent start --worktree --name w 'do it'", false),
        ("agent start 'do it'", true),
    ] {
        let mut replies = vec![
            to("go", runs(start)),
            to("do it", runs("touch made")),
            to("do it", says("did it")),
            to("go", says("done")),
            to("go", says("noted")),
        ];
        if !reviewed {
            // It is told once that nobody commits the file for it.
            replies.push(to("do it", says("did it")));
        }
        let world = World::scripted(replies, []);
        let world = furnished(world).sandboxed();
        world.goes();
        assert_eq!(!world.reviewed().is_empty(), reviewed, "{start}");
    }
}

/// What an earlier command changed in a named shell can make a later one there do
/// something else, so neither an edit nor the start of an agent goes without a review.
#[test]
fn a_shell_that_was_changed_has_no_plain_edits() {
    let in_shell = |command: &str| {
        let mut reply = runs(command);
        reply.tool_calls[0].arguments["shell"] = json!("py");
        reply
    };
    let lines = ["export ANY=x", "touch made", "agent start 'do it'"];
    let mut replies = vec![to("go", in_shell("touch first"))];
    replies.extend(lines.map(|line| to("go", in_shell(line))));
    replies.extend([
        to("do it", says("did it")),
        to("go", says("done")),
        to("go", says("noted")),
    ]);
    let world = furnished(World::scripted(replies, [])).sandboxed();
    world.goes();
    // The first one is reviewed too where Git was slow to say that it can be undone.
    let reviews = world.reviews();
    let after = usize::from(world.reviewed()[0] == "touch first");
    assert_eq!(world.reviewed()[after..], lines);
    let shown = &reviews[after + 1].shown;
    let fact = r#"named here as the agent wrote them: \"ANY\"."#;
    assert!(shown.contains(fact), "{shown}");
}
