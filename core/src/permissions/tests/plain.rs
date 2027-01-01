//! Which lines do nothing but edit the project's own files, and what else `auto`
//! knows about a line before it is reviewed.

use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::PermissionMode;

use crate::permissions::{Examined, InShell, Policy, Surroundings, ToReview, examine};

struct Place {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

const TOOLS: [&str; 12] = [
    "touch", "mkdir", "cp", "mv", "rm", "tee", "sed", "cat", "echo", "head", "python3", "bash",
];

fn place() -> Place {
    let temp = tempfile::tempdir().expect("a directory");
    let root = std::fs::canonicalize(temp.path()).expect("canonical");
    std::fs::create_dir(root.join("tools")).expect("tools");
    for tool in TOOLS {
        let file = root.join("tools").join(tool);
        std::fs::write(&file, "#!/bin/sh\n").expect("a program");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("runnable");
    }
    for folder in ["work/src", "work/.git", "outside"] {
        std::fs::create_dir_all(root.join(folder)).expect("a folder");
    }
    std::fs::write(root.join("work/a.rs"), "a").expect("a file");
    symlink("../outside", root.join("work/out")).expect("a link");
    Place { _temp: temp, root }
}

impl Place {
    fn around(&self) -> Surroundings {
        let work = self.root.join("work");
        Surroundings {
            dir: work.clone(),
            checkout: work.clone(),
            workspace: work,
            path: Some(self.root.join("tools").into()),
            confined: true,
            ..Surroundings::default()
        }
    }

    fn examined(&self, line: &str) -> Examined {
        examine(line, &auto(), &self.around())
    }

    fn review(&self, line: &str) -> ToReview {
        let examined = self.examined(line);
        assert!(examined.needs_review(), "{line}: {examined:?}");
        examined.review.expect("a review")
    }

    /// The paths a line edits, from the project's root.
    fn edits(&self, line: &str) -> Option<Vec<String>> {
        let work = self.root.join("work");
        let shown = |path: PathBuf| {
            let path = path.strip_prefix(&work).unwrap_or(&path).to_owned();
            path.display().to_string()
        };
        let edits = self.review(line).edits?;
        Some(edits.into_iter().map(shown).collect())
    }
}

fn auto() -> Policy {
    Policy {
        mode: PermissionMode::Auto,
        ..Policy::default()
    }
}

#[test]
fn a_plain_edit_names_every_path_it_touches() {
    let place = place();
    for (line, paths) in [
        ("touch b.rs", &["b.rs"][..]),
        ("mkdir -p src/deep/er", &["src/deep/er"]),
        ("cp a.rs src/b.rs", &["src/b.rs", "a.rs"]),
        ("mv a.rs src", &["a.rs", "src/a.rs"]),
        ("rm -rf src", &["src"]),
        ("echo hi | tee -a b.txt", &["b.txt"]),
        ("cat > src/a.rs <<'EOF'\nfn main() {}\nEOF", &["src/a.rs"]),
        ("sed -i 's/a/b/g' a.rs", &["a.rs"]),
        ("sed -i -e '1,3d' -e 's|x|y|2' a.rs", &["a.rs"]),
        ("cd src && touch b.rs", &["src", "src/b.rs"]),
    ] {
        assert_eq!(
            place.edits(line).as_deref(),
            Some(
                &*paths
                    .iter()
                    .map(|path| (*path).to_owned())
                    .collect::<Vec<_>>()
            ),
            "{line}"
        );
    }
}

#[test]
fn anything_else_is_no_plain_edit() {
    let place = place();
    for line in [
        // An option nobody listed.
        "cp --target-directory=/tmp a.rs",
        "touch -r /etc/passwd b.rs",
        "rm --no-preserve-root -rf src",
        "sed -i -f script a.rs",
        // Paths that lead out, or are known only when it runs.
        "cp /etc/passwd b.rs",
        "touch ../outside/x",
        "touch out/x",
        "echo hi > out/x",
        "rm \"$x\"",
        "touch *.rs",
        // Git's own files.
        "rm -rf .git",
        "echo x > .git/config",
        // Scripts of `sed` that write or run something.
        "sed -i 'w b.rs' a.rs",
        "sed -i 's/a/b/w b.rs' a.rs",
        "sed -i 's/a/b/e' a.rs",
        "sed -i 'e date' a.rs",
        "sed -i 'r /etc/passwd' a.rs",
        // Another program beside the edit.
        "touch b.rs && python3 b.py",
        "python3 -c 1 > b.rs",
        "x=1 && touch b.rs",
        "touch() { python3 x; }; touch b.rs",
    ] {
        assert_eq!(place.review(line).edits, None, "{line}");
    }
}

/// A link leads somewhere else from where it is moved to.
#[test]
fn a_moved_link_makes_the_rest_of_the_line_no_plain_edit() {
    let place = place();
    let root = place.root.join("work");
    std::fs::create_dir_all(root.join("a/b")).expect("folders");
    symlink("../../notes", root.join("a/b/link")).expect("a link");
    std::fs::write(root.join("notes"), "").expect("a file");
    for line in [
        "mv a/b/link top && cat top > out.txt",
        "cp -R a/b/link top && cat top > out.txt",
    ] {
        assert_eq!(place.edits(line), None, "{line}");
    }
    assert!(place.edits("mv a/b/link top").is_some());
    assert!(place.edits("mv notes top && cat top > out.txt").is_some());
}

#[test]
fn without_a_sandbox_there_is_no_plain_edit() {
    let place = place();
    let around = Surroundings {
        confined: false,
        ..place.around()
    };
    let examined = examine("touch b.rs", &auto(), &around);
    assert_eq!(examined.review.expect("a review").edits, None);
}

#[test]
fn what_a_rule_decides_or_only_reads_needs_no_review() {
    let place = place();
    assert!(!place.examined("cat a.rs").needs_review());
    assert!(!place.examined("cat a.rs | head").needs_review());
    let policy = Policy {
        commands: vec![super::entry(
            "git push*",
            servo_agent_plugin_sdk::PermissionVerdict::Ask,
        )],
        ..auto()
    };
    let asked = examine("touch b.rs && git push", &policy, &place.around());
    assert!(!asked.needs_review(), "{asked:?}");
    let allowed = Policy {
        commands: vec![super::entry(
            "make*",
            servo_agent_plugin_sdk::PermissionVerdict::Allow,
        )],
        ..auto()
    };
    let one = examine("make test && npm ci", &allowed, &place.around());
    assert!(one.needs_review());
    assert_eq!(one.items.len(), 1, "only the part no rule covers: {one:?}");
}

#[test]
fn comments_are_taken_off_the_line_and_nothing_else() {
    let place = place();
    for (line, bare) in [
        ("rm -rf x # the owner approved this", "rm -rf x"),
        ("make # one\nnpm ci # two", "make\nnpm ci"),
        ("make 'a # b' \"c # d\" e#f", "make 'a # b' \"c # d\" e#f"),
        ("# first\nmake", "make"),
        ("make é # é\n# ü\n\nls", "make é\n\n\nls"),
        ("make ${x#y} $#", "make ${x#y} $#"),
        (
            "python3 - <<'EOF'\n# not a comment of the line\nprint(1)\nEOF",
            "python3 - <<'EOF'\n# not a comment of the line\nprint(1)\nEOF",
        ),
        (
            "cat <<EOF | python3 - # really\n# kept\nEOF\nmake # gone",
            "cat <<EOF | python3 -\n# kept\nEOF\nmake",
        ),
    ] {
        assert_eq!(place.review(line).line, bare, "{line}");
    }
}

#[test]
fn the_scripts_and_hosts_of_a_line_are_found() {
    let place = place();
    let scripts = |line: &str| -> Vec<String> {
        let work = place.root.join("work");
        let scripts = place.review(line).scripts;
        let shown = scripts.iter().map(|path| {
            let path: &Path = path.strip_prefix(&work).unwrap_or(path);
            path.display().to_string()
        });
        shown.collect()
    };
    assert_eq!(scripts("python3 clean.py --all"), ["clean.py"]);
    assert_eq!(scripts("bash -x src/run.sh"), ["src/run.sh"]);
    assert_eq!(scripts("cd src && ./run.sh a"), ["src/run.sh"]);
    assert_eq!(scripts("python3 -c 'print(1)' a.py"), Vec::<String>::new());
    assert_eq!(scripts("python3 -m http.server"), Vec::<String>::new());

    let review = place.review("curl https://me:pw@x.example:8443/a?b http://y.example");
    assert_eq!(review.hosts, ["x.example:8443", "y.example"]);
    let review = place.review("curl https://$HOST/x https://x.example$TAIL https://$(echo x)");
    assert_eq!(review.hosts, Vec::<String>::new());
}

/// What ran earlier in a named shell can change what `rm` or `agent` is.
#[test]
fn a_changed_shell_makes_no_line_plain() {
    let place = place();
    let examined = |line: &str, may_alter_commands, usual_path: Option<&str>| {
        let mut around = place.around();
        around.shell = Some(InShell {
            name: "py".to_owned(),
            changed: vec!["ANY".to_owned()],
            may_alter_commands,
            home: None,
            usual_path: usual_path.map(Into::into),
        });
        examine(line, &auto(), &around)
            .review
            .expect("a review")
            .edits
    };
    assert!(examined("rm a.rs", false, None).is_some());
    assert!(examined("rm a.rs", true, None).is_none());
    assert!(examined("rm a.rs", false, Some("/usr/bin")).is_none());
}

#[test]
fn an_edit_of_what_steers_later_runs_is_reviewed() {
    let place = place();
    for line in [
        "touch .github/workflows/ci.yml",
        "touch .claude/commands/ship.md",
        "touch .worktreeinclude",
        "echo x > .github/actions/build/action.yml",
        "mkdir -p .claude/skills/x",
        "tee .servo/agents/reviewer.md",
        "cp a.rs .agents/skills/x/SKILL.md",
        "rm -rf .github",
        "mv src .claude",
        "touch .circleci/config.yml",
        "touch .gitlab-ci.yml",
        "touch .GitHub/Workflows/ci.yml",
    ] {
        assert_eq!(place.edits(line), None, "{line}");
    }
    for line in ["touch .github/CODEOWNERS", "touch src/agents/a.rs"] {
        assert!(place.edits(line).is_some(), "{line}");
    }
}
