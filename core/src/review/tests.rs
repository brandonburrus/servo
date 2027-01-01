mod source;

use std::path::Path;

use super::seen::{Seen, branch, read_scripts};
use super::*;
use crate::plugins::RedactionBoundary;
use servo_agent_plugin_sdk::EarlierCommand;

fn seen() -> Seen {
    Seen {
        line: "git push".to_owned(),
        ..Seen::default()
    }
}

fn shown(
    seen: Seen,
    auto: &AutoConfig,
    window: Option<u64>,
) -> Option<servo_agent_plugin_sdk::ReviewRequest> {
    seen.request(auto, window, &RedactionBoundary::default())
}

#[test]
fn what_fits_least_is_left_out_oldest_first() {
    let long = "x".repeat(8_000);
    let mut seen = seen();
    seen.said = (0..4)
        .map(|at| Said::new(Speaker::Owner, format!("{at}{long}")))
        .collect();
    seen.earlier = (0..3)
        .map(|at| EarlierCommand::new(format!("{at}{long}"), true))
        .collect();
    // 3/4 of 12,000 tokens hold four texts of 2,000.
    let request = shown(seen, &AutoConfig::default(), Some(12_000)).expect("it fits");
    assert_eq!(request.said.len(), 4);
    assert!(request.earlier.is_empty());
    assert_eq!(request.left_out, ["3 earlier commands did not fit."]);
}

#[test]
fn the_newest_messages_are_kept() {
    let long = "x".repeat(40_000);
    let mut seen = seen();
    seen.said = (0..4)
        .map(|at| Said::new(Speaker::Owner, format!("{at}{long}")))
        .collect();
    let request = shown(seen, &AutoConfig::default(), None).expect("it fits");
    let kept: Vec<&str> = request.said.iter().map(|said| &said.text[..1]).collect();
    assert_eq!(kept, ["2", "3"]);
    assert_eq!(request.left_out, ["2 earlier messages did not fit."]);
}

#[test]
fn a_line_that_does_not_fit_with_the_policy_is_not_shown_in_part() {
    let mut seen = seen();
    seen.line = "x".repeat(100_000);
    assert!(shown(seen, &AutoConfig::default(), None).is_none());
}

#[test]
fn the_least_context_has_no_earlier_commands() {
    let mut seen = seen();
    seen.earlier = vec![EarlierCommand::new("ls", true)];
    let auto = AutoConfig {
        context: ReviewContext::Minimal,
        ..AutoConfig::default()
    };
    let request = shown(seen, &auto, None).expect("it fits");
    assert!(request.earlier.is_empty() && request.left_out.is_empty());
}

#[test]
fn only_a_text_file_of_the_project_is_read_as_a_script() {
    let temp = tempfile::tempdir().expect("a directory");
    let project = temp.path().join("work");
    std::fs::create_dir(&project).expect("a project");
    let write = |path: &str, bytes: &[u8]| {
        let path = project.join(path);
        std::fs::write(&path, bytes).expect("written");
        path
    };
    let files = [
        write("a.sh", b"echo hi"),
        write("binary", b"\0\x01"),
        write("long.py", &vec![b'x'; 33 * 1024]),
        write("../outside.sh", b"echo out"),
        project.join("missing.sh"),
        project.clone(),
    ];
    let open = |_: &Path| false;
    let read = read_scripts(&files, &project, open);
    assert_eq!(
        read,
        [servo_agent_plugin_sdk::ReviewedScript::new(
            "a.sh", "echo hi"
        )]
    );
    #[cfg(unix)]
    {
        let link = project.join("link.sh");
        std::os::unix::fs::symlink("../outside.sh", &link).expect("a link");
        assert!(read_scripts(&[link], &project, open).is_empty());
        // What is closed goes by where a link leads.
        let link = project.join("other.sh");
        std::os::unix::fs::symlink("a.sh", &link).expect("a link");
        let real = files[0].canonicalize().expect("a path");
        assert_eq!(
            read_scripts(std::slice::from_ref(&link), &project, open).len(),
            1
        );
        assert!(read_scripts(&[link], &project, |file| file == real).is_empty());
    }
}

#[test]
fn the_branch_is_read_from_a_checkout_and_from_a_worktree() {
    let temp = tempfile::tempdir().expect("a directory");
    let git = temp.path().join("main/.git");
    std::fs::create_dir_all(git.join("worktrees/a")).expect("folders");
    std::fs::write(git.join("HEAD"), "ref: refs/heads/dev/x\n").expect("written");
    std::fs::write(git.join("worktrees/a/HEAD"), "ref: refs/heads/a\n").expect("written");
    let tree = temp.path().join("a");
    std::fs::create_dir(&tree).expect("a folder");
    std::fs::write(tree.join(".git"), "gitdir: ../main/.git/worktrees/a\n").expect("written");
    assert_eq!(branch(&temp.path().join("main")).as_deref(), Some("dev/x"));
    assert_eq!(branch(&tree).as_deref(), Some("a"));
    std::fs::write(git.join("HEAD"), "0123abcd\n").expect("written");
    assert_eq!(branch(&temp.path().join("main")), None);
    assert_eq!(branch(temp.path()), None);
    // It is a small file, and nothing else is waited for or read to the end.
    std::fs::write(
        git.join("HEAD"),
        format!("ref: refs/heads/{}", "x".repeat(20_000)),
    )
    .expect("written");
    assert_eq!(branch(&temp.path().join("main")), None);
    std::fs::remove_file(git.join("HEAD")).expect("removed");
    std::os::unix::fs::symlink("worktrees/a/HEAD", git.join("HEAD")).expect("a link");
    assert_eq!(branch(&temp.path().join("main")), None);
}

struct Hides;

impl servo_agent_plugin_sdk::Redactor for Hides {
    fn id(&self) -> &'static str {
        "hides"
    }

    fn redact(&self, text: &str, known: &[String]) -> servo_agent_plugin_sdk::Redaction {
        let hidden = known.iter().fold(text.to_owned(), |text, secret| {
            text.replace(secret.as_str(), "[hidden]")
        });
        let count = hidden.matches("[hidden]").count();
        servo_agent_plugin_sdk::Redaction::new(hidden, count)
    }
}

#[test]
fn everything_shown_is_redacted() {
    let mut seen = seen();
    let secret = "sk-very-secret";
    seen.line = format!("deploy {secret}");
    seen.parts = vec![seen.line.clone()];
    seen.facts = vec![format!("a fact with {secret}")];
    seen.place.project = format!("/work/{secret}");
    seen.place.branch = Some(secret.to_owned());
    seen.said = vec![Said::answer(format!("is it {secret}?"), secret)];
    seen.earlier = vec![EarlierCommand::new(format!("echo {secret}"), true)];
    seen.refused = vec![OwnerRefusal::new(
        format!("rm {secret}"),
        Some(format!("not {secret}")),
    )];
    seen.scripts = vec![servo_agent_plugin_sdk::ReviewedScript::new(secret, secret)];
    let redaction = RedactionBoundary::new(Some(Arc::new(Hides)), None);
    redaction.add_seeds([secret]);
    let auto = AutoConfig::default();
    let request = seen.request(&auto, None, &redaction).expect("it fits");
    let shown = format!("{request:?}");
    assert!(!shown.contains(secret), "{shown}");
    assert_eq!(request.scripts.len(), 1);
}

#[test]
fn a_script_or_a_policy_that_does_not_fit_is_not_cut() {
    let mut whole = seen();
    whole.scripts = vec![servo_agent_plugin_sdk::ReviewedScript::new(
        "a.sh",
        "x".repeat(30_000),
    )];
    let request = shown(whole, &AutoConfig::default(), Some(8_000)).expect("it fits");
    assert!(request.scripts.is_empty());
    assert_eq!(
        request.left_out,
        ["The text of the script a.sh did not fit."]
    );

    let auto = AutoConfig {
        allow: vec![ReviewPolicy {
            text: "x".repeat(30_000),
            source: None,
            from_project: false,
        }],
        ..AutoConfig::default()
    };
    assert!(shown(seen(), &auto, Some(8_000)).is_none());
}
