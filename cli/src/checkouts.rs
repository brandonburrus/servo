//! A repository and a linked worktree of it in an isolated home, for the tests that count
//! how often an operation walks each of them to decide on trust.

use std::fs;
use std::path::{Path, PathBuf};

use servo_agent_core::{PluginSet, ProjectContent, Sources, TrustStore, project_walks};

/// The main checkout trusts what it holds or nothing does. The worktree holds the same
/// files, so it inherits.
pub(crate) struct Checkouts(tempfile::TempDir);

/// The skill both checkouts hold, which is a slash command only where it is trusted.
const SKILL: &str = "from-project";

impl Checkouts {
    pub(crate) fn untrusted() -> Self {
        let checkouts = Self(tempfile::tempdir().expect("temp dir"));
        let (main, worktree) = (checkouts.main(), checkouts.worktree());
        let admin = main.join(".git/worktrees/wt");
        write(
            &checkouts.home().join("config.json"),
            r#"{
                "model": {"default": "openai/gpt-5"},
                "providers": {
                    "openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}
                },
                "trust": {"deny_behavior": "no_config"}
            }"#,
        );
        write(&admin.join("commondir"), "../..\n");
        let pointer = worktree.join(".git");
        write(&admin.join("gitdir"), &pointer.display().to_string());
        write(&pointer, &format!("gitdir: {}\n", admin.display()));
        for root in [main, worktree] {
            write(
                &root.join(".servo.json"),
                r#"{"mcp": {"servers": {"demo": {"command": "servo-test-no-such-program"}}}}"#,
            );
            write(
                &skill(&root),
                &format!("---\nname: {SKILL}\ndescription: A skill.\n---\nBody.\n"),
            );
        }
        checkouts
    }

    /// [`Self::untrusted`], with the main checkout granted.
    pub(crate) fn trusted() -> Self {
        let checkouts = Self::untrusted();
        let content = ProjectContent::resolve(&checkouts.main()).expect("content");
        checkouts.store().grant(&content).expect("grant");
        checkouts
    }

    pub(crate) fn main(&self) -> PathBuf {
        self.0.path().join("main")
    }

    pub(crate) fn worktree(&self) -> PathBuf {
        self.0.path().join("wt")
    }

    fn home(&self) -> PathBuf {
        self.0.path().join("home/.servo")
    }

    pub(crate) fn store(&self) -> TrustStore {
        TrustStore::at(self.home().join(servo_agent_core::TRUST_FILE))
    }

    pub(crate) fn sources(&self, cwd: &Path) -> Sources {
        let home = self.home();
        let user = home.parent().expect("the user's home");
        Sources::new(cwd)
            .with_user_config(home.join("config.json"))
            .with_env("HOME", user.to_str().expect("utf8"))
            .with_env("SERVO_HOME", home.to_str().expect("utf8"))
            .with_env("K", "sk-test")
    }

    /// Change what the main checkout is trusted for.
    pub(crate) fn edit_skill(&self) {
        write(&skill(&self.main()), "---\nname: other\n---\nNew.\n");
    }

    /// How often the main checkout, and the worktree, have been walked.
    pub(crate) fn walked(&self) -> (usize, usize) {
        (project_walks(&self.main()), project_walks(&self.worktree()))
    }

    /// How often `operation` walks the main checkout, and the worktree.
    pub(crate) fn walks<T>(&self, operation: impl FnOnce() -> T) -> ((usize, usize), T) {
        let before = self.walked();
        let done = operation();
        let after = self.walked();
        ((after.0 - before.0, after.1 - before.1), done)
    }

    /// Where an operation runs, with the walks one trust decision there takes.
    pub(crate) fn each(&self) -> [(PathBuf, (usize, usize)); 2] {
        [(self.main(), (1, 0)), (self.worktree(), (1, 1))]
    }
}

/// Whether `plugins` were registered for a project they were told is trusted.
pub(crate) fn has_project_skill(plugins: &PluginSet) -> bool {
    crate::plugins::commands(plugins)
        .iter()
        .any(|command| command.name() == SKILL)
}

fn skill(root: &Path) -> PathBuf {
    root.join(".agents/skills").join(SKILL).join("SKILL.md")
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().expect("a parent")).expect("directories");
    fs::write(path, text).expect("write");
}
