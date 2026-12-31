use std::sync::Mutex;

use serde_json::Map;
use servo_agent_core::{
    AgentOpen, ChildHost as _, ChildRequest, Children, Place, ProgramOpen, ProjectContent,
    RedactionBoundary, SessionStore, TRUST_FILE, TrustStore,
};
#[cfg(target_os = "macos")]
use servo_agent_core::{GuardedFile, PermissionsConfig};
use servo_agent_sdk::{
    AgentDefinition, AgentProgram, ApprovalReport, ChildSpawnSpec, ChildSpec, ProgramPlace,
    Sha256Hex, protocol::ApprovalPolicy,
};

use super::*;
use crate::logging::LoggingCell;
use crate::telemetry::TelemetryCell;
use crate::worktree::testing::{commit, git_in, repository};

const CONFIG: &str = r#"{
  "model": {"default": "local/m"},
  "providers": {
    "local": {"base_url": "http://127.0.0.1:9", "api": "chat_completions",
              "api_key_env": "WORKTREE_TEST_KEY"}
  }
}"#;

/// What starts agents, over a throwaway home whose project is a repository with one
/// commit.
struct World {
    runtime: tokio::runtime::Runtime,
    host: Arc<ChildSessions>,
    parent: Arc<servo_agent_core::OpenSession>,
    home: PathBuf,
    project: PathBuf,
}

impl World {
    fn new(root: &Path, mode: &str) -> Self {
        let home = root.join("home").canonicalize().expect("home");
        std::fs::write(home.join(".servo/config.json"), CONFIG).expect("config");
        let project = root.join("project").canonicalize().expect("project");
        repository(&project, false);
        let store = SessionStore::new(home.join(".servo"));
        let parent = Arc::new(
            store
                .create(servo_agent_core::NewSession {
                    cwd: project.display().to_string(),
                    model: "m".to_owned(),
                    provider: "local".to_owned(),
                    api: "chat_completions".to_owned(),
                    servo_version: crate::version::VERSION.to_owned(),
                })
                .expect("a parent"),
        );
        let host = Arc::new(ChildSessions {
            store,
            children: Children::new(),
            params: Map::new(),
            telemetry: TelemetryCell::default(),
            logging: LoggingCell::default(),
            policy: ProjectConfigPolicy::RequireTrust,
            overrides: Given::default(),
            headless: Arc::new(Mutex::new(ApprovalReport::new(ApprovalPolicy::Never))),
            permissions: Arc::<Permissions>::default(),
            sandbox: Arc::new(Mutex::new(SandboxConfig {
                mode: mode.to_owned(),
                ..SandboxConfig::default()
            })),
            hooks: Default::default(),
        });
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        Self {
            runtime,
            host,
            parent,
            home,
            project,
        }
    }

    /// Guard files from the session the agents are made for.
    #[cfg(target_os = "macos")]
    fn guard(&self, entries: &[(&str, PermissionAccess, PermissionVerdict)]) {
        self.host.permissions.configure(&PermissionsConfig {
            files: entries
                .iter()
                .map(|(glob, access, verdict)| GuardedFile {
                    rule: FileRule::new(PathGlob::parse(glob).expect("a glob"), *access, *verdict),
                    source: None,
                })
                .collect(),
            ..PermissionsConfig::default()
        });
    }

    fn write(&self, name: &str, text: &str) {
        put(&self.project, name, text);
    }

    fn place(&self, leaf: &str) -> PathBuf {
        self.home.join(".servo/worktrees/project/agents").join(leaf)
    }

    fn trust(&self) -> TrustStore {
        TrustStore::at(self.home.join(".servo").join(TRUST_FILE))
    }

    fn trusted(&self, dir: &Path) -> bool {
        let content = ProjectContent::resolve(dir).expect("content");
        self.trust().status(&content).expect("status")
    }

    fn grant(&self) {
        let content = ProjectContent::resolve(&self.project).expect("content");
        self.trust().grant(&content).expect("granted");
    }

    /// Check `spec` as `agent start` does, for a parent that works in `cwd`.
    fn prepare(
        &self,
        spec: &ChildSpec,
        cwd: &Path,
    ) -> servo_agent_sdk::Result<servo_agent_core::AgentSetup> {
        let redaction = RedactionBoundary::new(None, None);
        self.runtime.block_on(
            self.host
                .prepare_agent(&self.request(spec, cwd, &redaction)),
        )
    }

    fn request<'a>(
        &self,
        spec: &'a ChildSpec,
        cwd: &'a Path,
        redaction: &'a RedactionBoundary,
    ) -> ChildRequest<'a> {
        ChildRequest {
            parent: self.parent.meta().id,
            parent_cwd: cwd,
            depth: 1,
            parent_commands: &[],
            parent_model: "local/m",
            parent_redaction: redaction,
            spec,
            place: Place::default(),
        }
    }

    /// What the log records of an agent called `label` that has a worktree.
    fn start(&self, label: &str) -> (ChildSpawnSpec, Vec<String>) {
        let setup = self
            .prepare(&spec(label), &self.project)
            .expect("the agent can start");
        let mut recorded = ChildSpawnSpec::new("go");
        recorded.worktree = setup.worktree;
        (recorded, setup.notes)
    }

    /// Open the agent and let go of it again: where it works and what it is told.
    fn open(
        &self,
        recorded: &ChildSpawnSpec,
        session: Option<&SessionId>,
    ) -> servo_agent_sdk::Result<(SessionId, String, Vec<String>)> {
        self.open_below(&self.project, recorded, session)
    }

    /// [`open`](Self::open), for a parent that works in `parent`.
    fn open_below(
        &self,
        parent: &Path,
        recorded: &ChildSpawnSpec,
        session: Option<&SessionId>,
    ) -> servo_agent_sdk::Result<(SessionId, String, Vec<String>)> {
        let spec = spec("ignored");
        let redaction = RedactionBoundary::new(None, None);
        // The one opened before lets go of its log in tasks of its own.
        let begun = std::time::Instant::now();
        while let Some(session) = session
            && self.host.store.lock_only(session).is_err()
            && begun.elapsed() < std::time::Duration::from_secs(10)
        {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        self.runtime.block_on(async {
            let opened = self
                .host
                .clone()
                .open_agent(AgentOpen {
                    child: self.request(&spec, parent, &redaction),
                    recorded,
                    session,
                })
                .await?;
            let id = opened.session.id().clone();
            let cwd = self
                .host
                .store
                .committed(&id)
                .expect("a log")
                .iter()
                .find_map(|event| match &event.payload {
                    servo_agent_sdk::EventPayload::SessionCreated { cwd, .. } => Some(cwd.clone()),
                    _ => None,
                })
                .expect("created");
            Ok((id, cwd, opened.notes))
        })
    }

    fn close(&self, recorded: &ChildSpawnSpec) -> AgentWork {
        self.runtime.block_on(self.host.close_agent(recorded))
    }

    fn uncommitted(&self, recorded: &ChildSpawnSpec) -> Vec<String> {
        self.runtime.block_on(self.host.uncommitted(recorded))
    }

    fn retire(&self, recorded: &ChildSpawnSpec) {
        self.runtime.block_on(self.host.retire_agent(recorded));
    }

    fn branches(&self) -> String {
        git_in(&self.project, &["branch", "--list", "agents/*"])
    }
}

fn spec(label: &str) -> ChildSpec {
    ChildSpec::new("go")
        .with_worktree(true)
        .with_label(Some(label.to_owned()))
}

fn put(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("mkdir");
    std::fs::write(path, text).expect("write");
}

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap_or_else(|error| panic!("{name}: {error}"))
}

/// Run `body` in a home of its own, with git there to be configured by it alone.
fn in_world(test: &str, mode: &str, body: impl FnOnce(&World)) {
    crate::tests::in_throwaway_home(
        &format!("agent::worktree::tests::{test}"),
        &[("WORKTREE_TEST_KEY", "k"), ("GIT_CONFIG_NOSYSTEM", "1")],
        |root| body(&World::new(root, mode)),
    );
}

#[test]
fn an_agent_works_in_its_worktree_until_its_parent_ends() {
    in_world(
        "an_agent_works_in_its_worktree_until_its_parent_ends",
        "none",
        |world| {
            world.write("draft", "d\n");
            let (recorded, notes) = world.start("Parser");
            assert_eq!(
                notes,
                [format!(
                    "Branch agents/parser starts from a copy of the uncommitted changes in {}, \
                     with 1 untracked file.",
                    world.project.display()
                )]
            );
            let (id, cwd, notes) = world.open(&recorded, None).expect("opened");
            let path = world.place("parser");
            assert_eq!(Path::new(&cwd), path);
            assert_eq!(notes, Vec::<String>::new());
            assert_eq!(read(&path, "draft"), "d\n");

            put(&path, "work", "w\n");
            assert_eq!(world.uncommitted(&recorded), ["work"]);
            let work = world.close(&recorded);
            assert_eq!(work.files, Vec::<String>::new(), "nobody commits it");
            assert_eq!(work.uncommitted, ["work"]);
            assert_eq!(
                work.facts,
                [format!(
                    "Its worktree for branch agents/parser stays at {}, because it has 1 file \
                     that is not committed.",
                    path.display()
                )]
            );
            world.retire(&recorded);
            assert_eq!(read(&path, "work"), "w\n");

            commit(&path, "work", "w\n");
            assert_eq!(world.uncommitted(&recorded), Vec::<String>::new());
            let work = world.close(&recorded);
            assert_eq!(work.files, ["work"]);
            assert_eq!(work.uncommitted, Vec::<String>::new());
            assert_eq!(work.facts.len(), 2, "{:?}", work.facts);
            assert!(work.facts[0].contains("branch agents/parser: 1 commit"));
            let (_, _, notes) = world.open(&recorded, Some(&id)).expect("continued");
            assert_eq!(notes, Vec::<String>::new(), "it is where it was");

            world.retire(&recorded);
            assert!(!path.exists());
            let can =
                |spec: &ChildSpawnSpec| world.runtime.block_on(world.host.can_continue(&id, spec));
            can(&recorded).expect("it is made again");
            let (_, _, notes) = world.open(&recorded, Some(&id)).expect("continued");
            assert!(notes[0].contains("made again"), "{notes:?}");
            assert_eq!(read(&path, "work"), "w\n");

            let mut moved = recorded.clone();
            moved.worktree.as_mut().expect("a worktree").source =
                world.home.join("gone").display().to_string();
            assert!(can(&moved).expect_err("gone").to_string().contains("gone"));
            assert!(world.open(&moved, Some(&id)).is_err());
            assert!(world.close(&moved).facts[0].contains("is gone"));
        },
    );
}

#[test]
fn an_agent_is_called_by_its_label_or_its_definition() {
    in_world(
        "an_agent_is_called_by_its_label_or_its_definition",
        "none",
        |world| {
            let branch = |spec: &ChildSpec| {
                let setup = world.prepare(spec, &world.project).expect("can start");
                setup.worktree.expect("a worktree").branch
            };
            let named = ChildSpec::new("go")
                .with_worktree(true)
                .with_definition(Some(AgentDefinition::new("reviewer", Sha256Hex::new("00"))));
            assert_eq!(branch(&named), "agents/reviewer");
            assert_eq!(
                branch(&named.with_label(Some("docs".to_owned()))),
                "agents/docs"
            );
            assert_eq!(branch(&spec("docs")), "agents/docs-2");
        },
    );
}

#[test]
fn an_agent_that_cannot_have_a_worktree_is_refused_and_leaves_nothing() {
    in_world(
        "an_agent_that_cannot_have_a_worktree_is_refused_and_leaves_nothing",
        "none",
        |world| {
            let refused = |spec: &ChildSpec, cwd: &Path| {
                world.prepare(spec, cwd).expect_err("refused").to_string()
            };
            let both = refused(&spec("parser").with_read_only(true), &world.project);
            assert!(both.contains("cannot be read-only"), "{both}");
            let outside = refused(&spec("parser"), &world.home);
            assert!(outside.contains("is not in a git checkout"), "{outside}");
            put(
                &world.home,
                ".servo/config.json",
                &CONFIG.replacen('{', r#"{"worktree": {"disabled": true},"#, 1),
            );
            let disabled = refused(&spec("parser"), &world.project);
            assert!(disabled.contains("plugin is disabled"), "{disabled}");
            assert_eq!(world.branches(), "");
        },
    );
}

#[test]
fn an_agent_that_was_not_started_after_all_leaves_nothing() {
    in_world(
        "an_agent_that_was_not_started_after_all_leaves_nothing",
        "none",
        |world| {
            world.write("draft", "d\n");
            let (recorded, _) = world.start("parser");
            assert_ne!(world.branches(), "");
            world.runtime.block_on(world.host.forget_agent(&recorded));
            assert_eq!(world.branches(), "");
            assert_eq!(git_in(&world.project, &["for-each-ref", "refs/servo"]), "");
            // One with no worktree has nothing to take back.
            let plain = ChildSpawnSpec::new("go");
            world.runtime.block_on(world.host.forget_agent(&plain));
            assert_eq!(world.close(&plain), AgentWork::default());
            world.retire(&plain);
        },
    );
}

/// The call that starts an agent can be interrupted while git works.
#[test]
fn a_start_that_is_given_up_leaves_nothing() {
    in_world("a_start_that_is_given_up_leaves_nothing", "none", |world| {
        world.write("draft", "d\n");
        let spec = spec("parser");
        let redaction = RedactionBoundary::new(None, None);
        world.runtime.block_on(async {
            let request = world.request(&spec, &world.project, &redaction);
            let start = world.host.prepare_agent(&request);
            tokio::pin!(start);
            // Far enough for git to have begun, and no further.
            let polled = futures_poll(start.as_mut());
            assert!(polled.is_none(), "git takes longer than one poll");
        });
        let made = || world.branches() + &git_in(&world.project, &["for-each-ref", "refs/servo"]);
        let begun = std::time::Instant::now();
        let mut seen = false;
        while begun.elapsed() < std::time::Duration::from_secs(20) {
            match made().is_empty() {
                false => seen = true,
                true if seen => return,
                true => {}
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // It can come and go between two looks, but it cannot stay.
        assert_eq!(made(), "");
    });
}

/// What `future` gives when it is polled once.
fn futures_poll<F: Future>(future: std::pin::Pin<&mut F>) -> Option<F::Output> {
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match future.poll(&mut context) {
        std::task::Poll::Ready(output) => Some(output),
        std::task::Poll::Pending => None,
    }
}

#[test]
fn a_worktree_that_cannot_be_made_leaves_the_changes_on_the_branch() {
    in_world(
        "a_worktree_that_cannot_be_made_leaves_the_changes_on_the_branch",
        "none",
        |world| {
            world.write("draft", "d\n");
            let (recorded, _) = world.start("parser");
            let in_the_way = world.home.join(".servo/worktrees");
            std::fs::write(&in_the_way, "a file").expect("write");
            let failed = world.open(&recorded, None).expect_err("no folder");
            assert!(failed.to_string().contains("could not create"), "{failed}");
            let work = world.close(&recorded);
            assert!(work.facts[0].contains("could not be made"), "{work:?}");
            world.retire(&recorded);
            assert_eq!(
                git_in(&world.project, &["show", "agents/parser:draft"]),
                "d\n"
            );

            std::fs::remove_file(&in_the_way).expect("rm");
            let (id, cwd, _) = world.open(&recorded, None).expect("opened");
            assert_eq!(read(Path::new(&cwd), "draft"), "d\n");
            // One that did something before keeps what it did.
            commit(Path::new(&cwd), "work", "w\n");
            let work = world.close(&recorded);
            world.retire(&recorded);
            git_in(&world.project, &["add", "--all"]);
            git_in(&world.project, &["commit", "--quiet", "-m", "draft"]);
            git_in(&world.project, &["switch", "--quiet", "agents/parser"]);
            let failed = world.open(&recorded, Some(&id)).expect_err("in use");
            assert!(failed.to_string().contains("is checked out"), "{failed}");
            assert_eq!(world.close(&recorded), work);
        },
    );
}

/// A filter that fails half way leaves neither a worktree nor a lost branch.
#[test]
fn files_that_cannot_be_written_fail_the_agent() {
    in_world(
        "files_that_cannot_be_written_fail_the_agent",
        "none",
        |world| {
            commit(&world.project, ".gitattributes", "*.txt filter=f\n");
            commit(&world.project, "a.txt", "a\n");
            git_in(&world.project, &["config", "filter.f.clean", "cat"]);
            git_in(&world.project, &["config", "filter.f.smudge", "false"]);
            git_in(&world.project, &["config", "filter.f.required", "true"]);
            let (recorded, _) = world.start("parser");
            let failed = world.open(&recorded, None).expect_err("the filter fails");
            assert!(failed.to_string().contains("external filter"), "{failed}");
            assert!(!world.place("parser").exists());
            world.close(&recorded);
            assert_eq!(world.branches(), "", "nothing was uncommitted");
        },
    );
}

#[test]
fn a_worktree_is_trusted_as_its_source_is() {
    in_world("a_worktree_is_trusted_as_its_source_is", "none", |world| {
        world.write(".claude/agents/reviewer.md", "review\n");
        world.write(".servo.json", "{}\n");
        let path = world.place("parser");

        let (recorded, _) = world.start("parser");
        world.open(&recorded, None).expect("opened");
        assert!(!world.trusted(&path), "its source is not");
        world.close(&recorded);

        world.grant();
        let (recorded, notes) = world.start("lexer");
        assert_eq!(notes.len(), 1, "{notes:?}");
        world.open(&recorded, None).expect("opened");
        assert!(world.trusted(&world.place("lexer")));
        world.close(&recorded);
        let roots = world.trust().roots().expect("roots");
        assert_eq!(roots.len(), 1, "it went with the worktree: {roots:?}");
    });
}

/// What the main checkout is trusted for covers a worktree that has fewer of its files.
/// The agent does without the ones git has not, and whoever starts it is told.
#[test]
fn an_agent_missing_a_trusted_file_is_trusted_and_says_what_it_lacks() {
    in_world(
        "an_agent_missing_a_trusted_file_is_trusted_and_says_what_it_lacks",
        "none",
        |world| {
            commit(&world.project, ".gitignore", ".local\n");
            commit(
                &world.project,
                ".servo.json",
                r#"{"worktree": {"auto": true}}"#,
            );
            world.write(".local/a/SKILL.md", "a\n");
            world.write(".local/b/SKILL.md", "b\n");
            let (recorded, notes) = world.start("before");
            assert_eq!(notes, Vec::<String>::new(), "nothing here is trusted");
            world.close(&recorded);

            world.grant();
            let (recorded, notes) = world.start("parser");
            assert_eq!(
                notes,
                [
                    "The agent will run without \".local/a/SKILL.md\" and 1 more, which are \
                     not in git, so not in its worktree."
                ]
            );
            world.open(&recorded, None).expect("opened");
            let path = world.place("parser");
            assert!(world.trusted(&path));

            // It is the checkout's trust, so it ends with it.
            let content = ProjectContent::resolve(&world.project).expect("content");
            world.trust().revoke(content.root()).expect("revoked");
            assert!(!world.trusted(&path));
        },
    );
}

/// Its own grant is copied for the same files alone, and the main checkout lends none.
#[test]
fn an_agent_of_a_worktree_trusted_by_itself_is_trusted_for_all_its_files_or_not_at_all() {
    in_world(
        "an_agent_of_a_worktree_trusted_by_itself_is_trusted_for_all_its_files_or_not_at_all",
        "none",
        |world| {
            commit(&world.project, ".gitignore", ".local\n");
            commit(&world.project, ".servo.json", "{}\n");
            let source = world.project.with_file_name("beside");
            let at = source.to_string_lossy();
            git_in(
                &world.project,
                &["worktree", "add", "--quiet", "-b", "beside", &at],
            );
            let source = source.canonicalize().expect("a worktree");
            let grant = || {
                let content = ProjectContent::resolve(&source).expect("content");
                world.trust().grant(&content).expect("granted");
            };
            let start = |label: &str| {
                let setup = world.prepare(&spec(label), &source).expect("it can start");
                let mut recorded = ChildSpawnSpec::new("go");
                recorded.worktree = setup.worktree;
                world.open(&recorded, None).expect("opened");
                setup.notes
            };

            grant();
            assert_eq!(start("parser"), Vec::<String>::new());
            assert!(world.trusted(&world.place("parser")));
            assert!(!world.trusted(&world.project));

            put(&source, ".local/a/.servo.json", "{}\n");
            grant();
            assert_eq!(
                start("lexer"),
                [
                    "The agent will run without \".local/a/.servo.json\", which is not in git, so \
                     not in its worktree. It may also run as if this project were not trusted."
                ]
            );
            assert!(!world.trusted(&world.place("lexer")));
        },
    );
}

#[test]
fn an_agent_ends_whatever_became_of_the_config() {
    in_world(
        "an_agent_ends_whatever_became_of_the_config",
        "none",
        |world| {
            let (recorded, _) = world.start("parser");
            let (_, cwd, _) = world.open(&recorded, None).expect("opened");
            commit(Path::new(&cwd), "work", "w\n");
            put(&world.home, ".servo/config.json", "{not json");
            let work = world.close(&recorded);
            assert!(work.facts[0].contains("left as it is"), "{work:?}");
            put(
                &world.home,
                ".servo/config.json",
                &CONFIG.replacen('{', r#"{"worktree": {"disabled": true},"#, 1),
            );
            assert_eq!(world.close(&recorded).files, ["work"]);

            // What is left cannot be looked at without the sandbox, so it stays.
            put(Path::new(&cwd), "more", "m\n");
            world.host.sandbox.lock().expect("sandbox").mode = "nowhere".to_owned();
            let work = world.close(&recorded);
            assert!(work.facts[2].contains("could not compare"), "{work:?}");
            assert_eq!(read(Path::new(&cwd), "more"), "m\n");
        },
    );
}

/// Few of the owner's variables reach a command, and git has to know in there what they
/// ignore in every repository. The path is from the checkout, where git runs.
#[test]
fn what_the_owner_ignores_everywhere_is_not_copied() {
    crate::tests::in_throwaway_home(
        "agent::worktree::tests::what_the_owner_ignores_everywhere_is_not_copied",
        &[
            ("WORKTREE_TEST_KEY", "k"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_CONFIG_GLOBAL", "../home/gitconfig"),
        ],
        |root| {
            let world = World::new(root, "none");
            put(
                &world.home,
                "gitconfig",
                "[core]\nexcludesFile = ~/ignored\n",
            );
            put(&world.home, "ignored", "secret\n");
            world.write("secret", "s\n");
            world.write("draft", "d\n");
            let (_, notes) = world.start("parser");
            assert!(notes[0].ends_with("with 1 untracked file."), "{notes:?}");
            assert_eq!(
                git_in(
                    &world.project,
                    &["diff-tree", "-r", "--name-only", "main", "agents/parser"]
                ),
                "draft\n"
            );
        },
    );
}

/// The model can write the filter's script, so what it does counts as what the model
/// does. The parent works below the top of its checkout, where it could not write.
#[cfg(target_os = "macos")]
#[test]
fn a_filter_can_write_no_more_than_a_command_could() {
    in_world(
        "a_filter_can_write_no_more_than_a_command_could",
        "macos",
        |world| {
            let tried = [
                world.home.join("escaped"),
                world.project.join("escaped"),
                world.project.join(".git/hooks/escaped"),
                world.home.join(".servo/escaped"),
            ];
            let mut script = "#!/bin/sh\n".to_owned();
            for path in &tried {
                script.push_str(&format!("echo x > '{}' 2>/dev/null\n", path.display()));
            }
            script.push_str("mktemp \"${TMPDIR:-/tmp}/filter.XXXXXX\" > /dev/null || exit 1\n");
            for (name, from, to) in [("clean", "a-z", "A-Z"), ("smudge", "A-Z", "a-z")] {
                let path = world.home.join(name);
                std::fs::write(&path, format!("{script}exec tr {from} {to}\n")).expect("write");
                git_in(
                    &world.project,
                    &[
                        "config",
                        &format!("filter.case.{name}"),
                        &format!("sh '{}'", path.display()),
                    ],
                );
            }
            git_in(&world.project, &["config", "filter.case.required", "true"]);
            commit(&world.project, ".gitattributes", "*.txt filter=case\n");
            commit(&world.project, "old.txt", "old\n");
            world.write("sub/.servo.json", "{}\n");
            world.write("sub/new.txt", "new\n");
            for path in &tried {
                std::fs::remove_file(path).expect("nothing stops it out here");
            }

            let setup = world
                .prepare(&spec("parser"), &world.project.join("sub"))
                .expect("the agent can start");
            let mut recorded = ChildSpawnSpec::new("go");
            recorded.worktree = setup.worktree;
            assert_eq!(
                git_in(&world.project, &["show", "agents/parser:sub/new.txt"]),
                "NEW\n"
            );
            let (_, cwd, _) = world.open(&recorded, None).expect("opened");
            let path = Path::new(&cwd);
            assert_eq!(read(path, "old.txt"), "old\n");
            assert_eq!(read(path, "sub/new.txt"), "new\n");
            assert_eq!(read(path, "sub/.servo.json"), "{}\n");
            put(path, "work.txt", "work\n");
            assert_eq!(world.uncommitted(&recorded), ["work.txt"]);
            assert_eq!(world.close(&recorded).uncommitted, ["work.txt"]);
            for path in &tried {
                assert!(!path.exists(), "{}", path.display());
            }
            commit(path, "work.txt", "work\n");
            assert_eq!(world.close(&recorded).files, ["work.txt"]);
            world.retire(&recorded);
            assert!(!path.exists());
        },
    );
}

/// A commit is as good as the file to the model, which can print it with `git show`.
#[cfg(target_os = "macos")]
#[test]
fn a_file_the_owner_guards_is_not_put_in_a_commit_for_an_agent() {
    in_world(
        "a_file_the_owner_guards_is_not_put_in_a_commit_for_an_agent",
        "macos",
        |world| {
            for (name, text) in [("secrets/old", "tracked\n"), ("migrations/1.sql", "one\n")] {
                world.write(name, text);
                commit(&world.project, name, text);
                // Git reads a file again that is as new as its index, to be sure of it.
                let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
                std::fs::File::open(world.project.join(name))
                    .and_then(|file| file.set_modified(old))
                    .expect("dated");
                git_in(&world.project, &["add", name]);
            }
            world.guard(&[
                (
                    "secrets/**",
                    PermissionAccess::Read,
                    PermissionVerdict::Deny,
                ),
                (
                    "migrations/**",
                    PermissionAccess::Write,
                    PermissionVerdict::Ask,
                ),
                ("**", PermissionAccess::Write, PermissionVerdict::Ask),
            ]);
            world.write("secrets/new", "owner only\n");
            let refused = world
                .prepare(&spec("parser"), &world.project)
                .expect_err("it cannot be read")
                .to_string();
            assert!(refused.contains("secrets/new"), "{refused}");
            assert_eq!(world.branches(), "");

            // What git already holds is not taken from the owner's files, and git has to
            // write the new checkout whole, its guarded files included.
            std::fs::remove_file(world.project.join("secrets/new")).expect("rm");
            world.write("draft", "d\n");
            let (recorded, _) = world.start("parser");
            let (_, cwd, _) = world.open(&recorded, None).expect("opened");
            let path = Path::new(&cwd);
            assert_eq!(read(path, "secrets/old"), "tracked\n");
            assert_eq!(read(path, "migrations/1.sql"), "one\n");
            assert_eq!(read(path, "draft"), "d\n");
            put(path, "work", "w\n");
            assert_eq!(world.uncommitted(&recorded), ["work"]);
            commit(path, "work", "w\n");
            let left = world.close(&recorded);
            assert_eq!(left.files, ["work"], "{left:?}");
            world.retire(&recorded);
            assert!(!path.exists());
        },
    );
}

/// A filter runs while git fills the worktree, which is another checkout than the one
/// the entry was written for.
#[cfg(target_os = "macos")]
#[test]
fn a_filter_reads_no_file_the_owner_guards_in_their_checkout() {
    in_world(
        "a_filter_reads_no_file_the_owner_guards_in_their_checkout",
        "macos",
        |world| {
            let script = world.home.join("smudge");
            let key = world.project.join("secrets/key");
            std::fs::write(
                &script,
                format!("cat '{}' 2>/dev/null\nexec cat\n", key.display()),
            )
            .expect("write");
            git_in(&world.project, &["config", "filter.f.clean", "cat"]);
            let smudge = format!("sh '{}'", script.display());
            git_in(&world.project, &["config", "filter.f.smudge", &smudge]);
            commit(&world.project, ".gitignore", "secrets/\n");
            commit(&world.project, ".gitattributes", "*.txt filter=f\n");
            commit(&world.project, "a.txt", "a\n");
            world.write("secrets/key", "k\n");
            let filled = |label: &str| {
                let (recorded, _) = world.start(label);
                let (_, cwd, _) = world.open(&recorded, None).expect("opened");
                let text = read(Path::new(&cwd), "a.txt");
                world.close(&recorded);
                text
            };
            assert_eq!(filled("open"), "k\na\n", "nothing guards it yet");
            world.guard(&[(
                "secrets/**",
                PermissionAccess::Read,
                PermissionVerdict::Deny,
            )]);
            assert_eq!(filled("guarded"), "a\n");
        },
    );
}

/// The checkout's index is a file a command can replace, here with a link to one it may
/// not read.
#[cfg(target_os = "macos")]
#[test]
fn an_index_that_leads_somewhere_protected_is_not_followed() {
    in_world(
        "an_index_that_leads_somewhere_protected_is_not_followed",
        "macos",
        |world| {
            let secret = world.home.join(".ssh/id");
            put(&world.home, ".ssh/id", "SECRET\n");
            let index = world.project.join(".git/index");
            std::fs::remove_file(&index).expect("rm");
            std::os::unix::fs::symlink(&secret, &index).expect("link");
            let refused = world
                .prepare(&spec("parser"), &world.project)
                .expect_err("refused")
                .to_string();
            assert!(!refused.contains("SECRET"), "{refused}");
            assert_eq!(world.branches(), "");
        },
    );
}

/// Commands can write below the refs and logs of a repository, so they can put a link
/// there. Everything Servo writes there for an agent has to stop at one.
#[cfg(target_os = "macos")]
#[test]
fn a_link_planted_in_the_repository_is_not_written_through() {
    in_world(
        "a_link_planted_in_the_repository_is_not_written_through",
        "macos",
        |world| {
            put(&world.home, ".zshrc", "theirs\n");
            let theirs = world.home.join(".zshrc");
            let logs = world.project.join(".git/logs/refs/heads/agents");
            std::fs::create_dir_all(&logs).expect("mkdir");
            for name in ["parser", "lexer"] {
                std::os::unix::fs::symlink(&theirs, logs.join(name)).expect("link");
            }
            world.write("draft", "d\n");
            world
                .prepare(&spec("parser"), &world.project)
                .expect_err("refused");
            assert_eq!(world.branches(), "");
            assert_eq!(git_in(&world.project, &["for-each-ref", "refs/servo"]), "");

            // Nothing goes through one that is planted once the agent works, and its
            // worktree stays.
            std::fs::remove_file(logs.join("parser")).expect("rm");
            let (recorded, _) = world.start("parser");
            let (_, cwd, _) = world.open(&recorded, None).expect("opened");
            put(Path::new(&cwd), "work.txt", "work\n");
            std::fs::remove_file(logs.join("parser")).expect("its reflog");
            std::os::unix::fs::symlink(&theirs, logs.join("parser")).expect("link");
            let left = world.close(&recorded);
            assert!(
                left.facts
                    .iter()
                    .any(|fact| fact.contains("1 file that is not committed")),
                "{left:?}"
            );
            assert_eq!(read(Path::new(&cwd), "work.txt"), "work\n");
            assert_eq!(read(&world.home, ".zshrc"), "theirs\n");
        },
    );
}

/// An agent works in a worktree so that the files of the checkout stay as they are.
#[cfg(target_os = "macos")]
#[test]
fn a_link_planted_for_a_branch_does_not_reach_the_checkouts_own_files() {
    in_world(
        "a_link_planted_for_a_branch_does_not_reach_the_checkouts_own_files",
        "macos",
        |world| {
            let before = read(&world.project, "README");
            let logs = world.project.join(".git/logs/refs/heads/agents");
            std::fs::create_dir_all(&logs).expect("mkdir");
            std::os::unix::fs::symlink(world.project.join("README"), logs.join("parser"))
                .expect("link");
            world
                .prepare(&spec("parser"), &world.project)
                .expect_err("refused");
            assert_eq!(read(&world.project, "README"), before);
            assert_eq!(world.branches(), "");
        },
    );
}

/// What is granted for the recording is a folder a command can swap for a link.
#[cfg(target_os = "macos")]
#[test]
fn objects_that_lead_elsewhere_are_not_written() {
    in_world(
        "objects_that_lead_elsewhere_are_not_written",
        "macos",
        |world| {
            let objects = world.project.join(".git/objects");
            let theirs = world.home.join("theirs");
            std::fs::rename(&objects, &theirs).expect("moved");
            std::os::unix::fs::symlink(&theirs, &objects).expect("link");
            let count = || walk(&theirs);
            let before = count();
            world.write("sub/draft", "d\n");
            world
                .prepare(&spec("parser"), &world.project.join("sub"))
                .expect_err("refused");
            assert_eq!(count(), before);
        },
    );
}

/// How many files are below `folder`.
#[cfg(target_os = "macos")]
fn walk(folder: &Path) -> usize {
    std::fs::read_dir(folder)
        .expect("a folder")
        .map(|entry| entry.expect("an entry").path())
        .map(|path| if path.is_dir() { walk(&path) } else { 1 })
        .sum()
}

#[test]
fn an_agent_is_opened_in_the_folder_its_parent_works_in_and_no_higher() {
    in_world(
        "an_agent_is_opened_in_the_folder_its_parent_works_in_and_no_higher",
        "none",
        |world| {
            world.write("sub/kept", "k\n");
            let below = world.project.join("sub");
            let setup = world.prepare(&spec("parser"), &below).expect("can start");
            let mut recorded = ChildSpawnSpec::new("go");
            recorded.worktree = setup.worktree;
            let (id, cwd, _) = world.open_below(&below, &recorded, None).expect("opened");
            let tree = world.place("parser");
            assert_eq!(Path::new(&cwd), tree.join("sub"));

            // A link there leads somewhere the parent does not work.
            std::fs::remove_dir_all(tree.join("sub")).expect("removed");
            std::os::unix::fs::symlink(".", tree.join("sub")).expect("link");
            let refused = world
                .open_below(&below, &recorded, Some(&id))
                .expect_err("refused")
                .to_string();
            assert!(refused.contains("cannot be used"), "{refused}");
        },
    );
}

#[test]
fn looking_at_what_an_agent_left_does_not_wait_for_as_long_as_a_command_may_take() {
    in_world(
        "looking_at_what_an_agent_left_does_not_wait_for_as_long_as_a_command_may_take",
        "none",
        |world| {
            git_in(
                &world.project,
                &["config", "filter.slow.clean", "sleep 300"],
            );
            commit(&world.project, ".gitattributes", "*.slow filter=slow\n");
            let (recorded, _) = world.start("parser");
            world.open(&recorded, None).expect("opened");
            let tree = world.place("parser");
            put(&tree, "work.slow", "w\n");
            let begun = std::time::Instant::now();
            let work = world.close(&recorded);
            assert!(begun.elapsed() < std::time::Duration::from_secs(60));
            assert!(tree.join("work.slow").exists(), "{:?}", work.facts);
        },
    );
}

/// A command can put a link where git keeps something, and what is allowed there must
/// not be allowed wherever that leads.
#[test]
fn a_link_among_the_git_files_lifts_no_entry() {
    let temp = tempfile::tempdir().expect("a directory");
    let repo = temp.path().canonicalize().expect("canonical");
    git_in(&repo, &["init", "--quiet"]);
    let git = repo.join(".git");
    let lifted = |path: &Path| super::git_files(&repo, "agents/parser").contains(&path.into());
    let (objects, branch) = (git.join("objects"), git.join("refs/heads/agents/parser"));
    assert!(lifted(&objects) && lifted(&branch) && lifted(&git));

    for (name, to) in [("objects", ".."), ("refs", "../moved-refs")] {
        std::fs::rename(git.join(name), repo.join(format!("moved-{name}"))).expect("moved");
        std::os::unix::fs::symlink(to, git.join(name)).expect("a link");
    }
    assert!(!lifted(&objects), "it leads to the whole checkout");
    assert!(!lifted(&branch), "it leads out of the git folder");
}

#[test]
fn a_worktree_of_a_run_is_shared_and_ends_when_the_run_says_so() {
    in_world(
        "a_worktree_of_a_run_is_shared_and_ends_when_the_run_says_so",
        "none",
        |world| {
            let id = world.parent.meta().id;
            let wait = |cwd: &Path| {
                let made = world.host.start_shared(&id, cwd, "convert Work");
                world.runtime.block_on(made)
            };
            let made = wait(&world.project).expect("a worktree");
            assert!(made.worktree.shared);
            let path = made.dir.clone();
            assert!(path.join(".git").exists() && made.notes.is_empty());

            // An agent works in it, and does not end it.
            let mut recorded = ChildSpawnSpec::new("go");
            recorded.worktree = Some(made.worktree.clone());
            let (_, cwd, _) = world.open(&recorded, None).expect("opened");
            assert_eq!(Path::new(&cwd), path);
            put(&path, "work", "w\n");
            assert_eq!(world.close(&recorded).facts, Vec::<String>::new());
            world.runtime.block_on(world.host.forget_agent(&recorded));
            assert!(path.join("work").exists());

            let place = world.host.line_place(&made.worktree, &world.project, None);
            let place = world.runtime.block_on(place).expect("a line runs there");
            assert_eq!(place.dir, path);

            let end = || {
                world
                    .runtime
                    .block_on(world.host.end_shared(&made.worktree))
            };
            let left = end();
            assert_eq!(
                (left.committed, left.uncommitted),
                (false, vec!["work".to_owned()])
            );
            assert!(left.facts[0].contains("stays at"), "{:?}", left.facts);
            commit(&path, "work", "w\n");
            let left = end();
            assert!(left.committed && left.uncommitted.is_empty(), "{left:?}");
            assert_eq!(end(), left, "asking again changes nothing");

            let folder = world.home.join("no-repository");
            std::fs::create_dir_all(&folder).expect("a folder");
            assert!(wait(&folder).is_err());
        },
    );
}

const PROGRAM: &str = "#!/bin/sh\n\
    case $1 in\n\
    --version) echo '2.1.358 (Claude Code)' ;;\n\
    auth) echo '{\"loggedIn\": true, \"authMethod\": \"claude.ai\"}' ;;\n\
    esac\n";

#[test]
fn a_program_works_where_the_user_said_and_by_no_settings_of_the_project() {
    in_world(
        "a_program_works_where_the_user_said_and_by_no_settings_of_the_project",
        "none",
        |world| {
            use std::os::unix::fs::PermissionsExt as _;
            put(&world.home, "claude", PROGRAM);
            let program = world.home.join("claude");
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
                .expect("a program");
            let mut config: serde_json::Value = serde_json::from_str(CONFIG).expect("JSON");
            config["experimental"] = serde_json::json!({
                "agents": { "programs": { "claude-code": { "path": program } } }
            });
            put(&world.home, ".servo/config.json", &config.to_string());
            world.write("AGENTS.md", "Use tabs.\n");

            let claude = AgentProgram::ClaudeCode;
            let spec = spec("Claude").with_program(Some(claude));
            let redaction = RedactionBoundary::new(None, None);
            let find = |dir: &Path| {
                let request = world.request(&spec, dir, &redaction);
                world.runtime.block_on(world.host.find_program(&request))
            };
            let refused = find(&world.project).expect_err("no trust").to_string();
            assert!(refused.contains("not trusted"), "{refused}");
            let gone = find(&world.home.join("gone")).expect_err("no folder");
            assert!(gone.to_string().contains("does not exist"), "{gone}");

            world.grant();
            let found = find(&world.project).expect("found");
            assert_eq!(found.version.version, "2.1.358");
            assert_eq!((found.allowed, found.in_git), (None, true));
            let allow = |place| {
                let allowed = world.host.allow_program(&world.project, claude, place);
                world.runtime.block_on(allowed).expect("kept");
            };
            allow(ProgramPlace::Folder);
            allow(ProgramPlace::Worktree);
            let found = find(&world.project).expect("found");
            assert_eq!(found.allowed, Some(ProgramPlace::Worktree));

            let setup = world.prepare(&spec, &world.project).expect("prepared");
            let mut recorded = ChildSpawnSpec::new("go");
            recorded.worktree = setup.worktree;
            recorded.program = Some(found.version);
            let open = |session: Option<&str>| {
                let open = world.host.clone().open_program(ProgramOpen {
                    child: world.request(&spec, &world.project, &redaction),
                    recorded: &recorded,
                    session,
                    side: world.home.join("side.sock"),
                });
                world.runtime.block_on(open).expect("opened")
            };
            let launch = open(None);
            assert_eq!(launch.program, program);
            assert_eq!(launch.cwd, world.place("claude"));
            assert!(launch.about.contains("were not loaded"), "{}", launch.about);
            assert_eq!(launch.notes, Vec::<String>::new());
            let env = |name: &str| launch.env.iter().any(|(given, _)| given == name);
            assert!(env("HOME") && !env("WORKTREE_TEST_KEY"));

            world.retire(&recorded);
            let launch = open(Some("abc"));
            assert!(launch.notes[0].contains("made again"), "{:?}", launch.notes);
            let resumes = ["--resume", "abc"].map(str::to_owned);
            assert!(launch.args.ends_with(&resumes), "{:?}", launch.args);

            let log = world.host.program_log(&world.parent.meta().id, 3);
            assert!(log.expect("a path").ends_with("agents/3.jsonl"));
        },
    );
}
