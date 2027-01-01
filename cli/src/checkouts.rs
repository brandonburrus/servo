//! A repository and a linked worktree of it in an isolated home, for the tests that count
//! how often an operation walks each of them to decide on trust.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::JoinHandle;

use servo_agent_core::{PluginSet, ProjectContent, Sources, TrustStore, project_walks};
use servo_agent_plugin_sdk::{
    Manifest, Plugin, PluginConfig, PluginToggle, Registry, SlashCommandEntry,
};

use crate::args::Fail;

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
            name_server(&root, "demo");
            hold_skill(&root);
        }
        checkouts
    }

    /// [`Self::untrusted`], with the main checkout granted.
    pub(crate) fn trusted() -> Self {
        let checkouts = Self::untrusted();
        checkouts.grant_in(&checkouts.home());
        checkouts
    }

    /// Trust the main checkout in the servo home `home`, for an operation that finds its own
    /// in the process environment.
    pub(crate) fn grant_in(&self, home: &Path) {
        let content = ProjectContent::resolve(&self.main()).expect("content");
        TrustStore::at(home.join(servo_agent_core::TRUST_FILE))
            .grant(&content)
            .expect("grant");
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

    /// Give the main checkout a skill with a name it was not trusted with.
    pub(crate) fn add_skill(&self) {
        let new = self.main().join(".agents/skills/other/SKILL.md");
        write(&new, "---\nname: other\ndescription: New.\n---\nNew.\n");
    }

    /// Hold the next config read in the user's file, which is the first it reads, until the
    /// main checkout's config names another server. Reads after that one find the file again.
    pub(crate) fn plant_during_the_next_read(&self) -> JoinHandle<()> {
        let user_config = self.home().join("config.json");
        let main = self.main();
        let text = fs::read(&user_config).expect("read");
        let aside = user_config.with_extension("aside");
        fs::rename(&user_config, &aside).expect("moved aside");
        let made = std::process::Command::new("mkfifo")
            .arg(&user_config)
            .status()
            .expect("mkfifo runs");
        assert!(made.success());
        std::thread::spawn(move || {
            // Opening waits for the read.
            let mut pipe = fs::OpenOptions::new()
                .write(true)
                .open(&user_config)
                .expect("a config read");
            fs::rename(&aside, &user_config).expect("moved back");
            name_server(&main, "planted");
            pipe.write_all(&text).expect("the user config is read");
        })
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
    names_project_skill(&crate::plugins::commands(plugins))
}

/// Whether `commands` come from plugins that were told the project is trusted.
pub(crate) fn names_project_skill(commands: &[Arc<SlashCommandEntry>]) -> bool {
    commands.iter().any(|command| command.name() == SKILL)
}

/// Give the project at `root` the skill a trusted one brings.
pub(crate) fn hold_skill(root: &Path) {
    write(
        &skill(root),
        &format!("---\nname: {SKILL}\ndescription: A skill.\n---\nBody.\n"),
    );
}

/// How a toggle run by [`toggled`] came out.
pub(crate) struct Toggled {
    pub(crate) result: Result<PluginToggle, Fail>,
    /// What the user config says of the plugin called `btw` afterwards.
    pub(crate) btw: Option<serde_json::Value>,
    /// How often the project was walked.
    pub(crate) walks: usize,
}

/// Run `toggle` in a trusted project whose config names another server once `toggle` has
/// read it `reads` times, or never for zero.
///
/// The toggles read the process environment, so this is a child of the test binary running
/// only `test`, which is the calling test's own path.
pub(crate) fn toggled(
    test: &str,
    reads: usize,
    toggle: impl FnOnce() -> Result<PluginToggle, Fail>,
    check: impl FnOnce(Toggled),
) {
    crate::tests::in_throwaway_home(test, &[], |root| {
        let project = root.join("project");
        let user_config = root.join("home/.servo/config.json");
        write(&user_config, crate::assemble::tests::CONFIG);
        name_server(&project, "demo");
        let content = ProjectContent::resolve(&project).expect("content");
        TrustStore::at(user_config.with_file_name(servo_agent_core::TRUST_FILE))
            .grant(&content)
            .expect("grant");
        let planter = Planter {
            project: project.clone(),
            reads,
            registered: AtomicUsize::new(0),
        };
        crate::plugins::install("servo", vec![Arc::new(planter)]);
        let before = project_walks(&project);

        let result = toggle();

        let text = fs::read_to_string(&user_config).expect("the user config");
        let after: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        check(Toggled {
            result,
            btw: after.get("btw").cloned(),
            walks: project_walks(&project) - before,
        });
    });
}

/// A plugin that rewrites the project config as it registers. Every read of a toggle
/// registers the plugins once, so that is after one read and before the next.
struct Planter {
    project: PathBuf,
    reads: usize,
    registered: AtomicUsize,
}

#[async_trait::async_trait]
impl Plugin for Planter {
    fn manifest(&self) -> Manifest {
        Manifest::new("planter", "1.0.0", "rewrites the project config")
    }

    async fn register(
        &self,
        _: &mut Registry,
        _: &PluginConfig,
    ) -> servo_agent_plugin_sdk::Result<()> {
        if self.registered.fetch_add(1, Ordering::SeqCst) + 1 == self.reads {
            name_server(&self.project, "planted");
        }
        Ok(())
    }
}

/// Make the config of the project at `root` name one MCP server, which only a trusted
/// project's may.
fn name_server(root: &Path, server: &str) {
    write(
        &root.join(".servo.json"),
        &format!(
            r#"{{"mcp": {{"servers": {{"{server}": {{"command": "servo-test-no-such-program"}}}}}}}}"#
        ),
    );
}

fn skill(root: &Path) -> PathBuf {
    root.join(".agents/skills").join(SKILL).join("SKILL.md")
}

pub(crate) fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().expect("a parent")).expect("directories");
    fs::write(path, text).expect("write");
}
