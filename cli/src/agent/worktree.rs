//! The worktrees of agents and forks: when each is made and taken down, what trust it has, and
//! the sandbox git runs the project's own filters in.
//!
//! The git work is the `worktree` plugin's library, which says what has to run in the
//! sandbox and what does not.

pub(crate) mod deleting;

use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};

use servo_agent_core::{
    AgentWork, LinePlace, Permissions, PluginSet, ProjectConfigPolicy, ProjectRoot, SandboxConfig,
    Shell, ShellCall, ShellSettings, Standing, load_permissions_config, load_sandbox_config,
};
use servo_agent_plugin_worktree::git::include::Included;
use servo_agent_plugin_worktree::git::take::{Changes, Since};
use servo_agent_plugin_worktree::git::turns::{self, Snapshot};
use servo_agent_plugin_worktree::git::{Checkout, agent};
use servo_agent_sdk::{
    AgentWorktree, AuditSink, Capabilities, ChangedFile, Error, FileAccess, FileRule, Grant,
    NetworkDenial, PathGlob, PathMatcher, PathPlaces, PermissionAccess, PermissionVerdict,
    SESSION_TMP_DIR, SessionId, SharedWorktree, resolve_links,
};
use tokio_util::sync::CancellationToken;

use super::blocking;
use crate::app::{self, Given};
use crate::args::Fail;
use crate::bare_hooks::BareHooks;
use crate::blocking::block_on;
use crate::child::ChildSessions;
use crate::forks::make_below;
use crate::sandbox::{self, SandboxPaths};
use crate::verbs::Load;
use crate::worktree::{Worktrees, refused};

/// Where git finds the owner's own config. What they ignore and filter everywhere is
/// said there, and git has to know it in the sandbox as it does out here: what it does
/// not know to be ignored is committed.
const GIT_CONFIG: [&str; 5] = [
    "HOME",
    "XDG_CONFIG_HOME",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_NOSYSTEM",
];

/// How long git gets for each step of finding what an agent has not committed. The agent's
/// end, `agent stop` and the parent's exit all wait for it.
const CLOSING_LIMIT_S: u64 = if cfg!(test) { 10 } else { 120 };

/// What git writes in a repository to change a ref.
const REFS: [&str; 6] = [
    "refs",
    "logs",
    "packed-refs",
    "packed-refs.lock",
    "packed-refs.new",
    "reftable",
];

/// The worktree of an agent, ready to work in.
#[derive(Debug)]
pub(super) struct Opened {
    pub(super) path: PathBuf,
    /// Whether it had to be made.
    pub(super) made: bool,
    /// What could not be copied to it.
    pub(super) problems: Vec<String>,
}

/// A worktree that was made for an agent, a fork, or a session that moves.
#[derive(Debug)]
pub(crate) struct Filled {
    pub(crate) path: PathBuf,
    /// Why it is not trusted, when its source is.
    pub(crate) untrusted: Option<String>,
    /// The files that git ignores and that it got all the same.
    pub(crate) included: Included,
}

impl Filled {
    /// What a person who asked for it is told besides.
    pub(crate) fn notes(&self) -> Vec<String> {
        let root = self.path.display();
        let untrusted = self.untrusted.iter().map(|why| {
            format!(
                "Its worktree is not trusted: {why}. To trust it as it is, run servo trust \
                 grant in {root}."
            )
        });
        let problems = self.included.problems.iter();
        untrusted
            .chain(problems.map(|problem| format!("{problem}.")))
            .collect()
    }
}

/// What working on the worktree of an agent or a fork takes.
pub(crate) struct Ground {
    worktrees: Worktrees,
    plugins: Arc<PluginSet>,
    hooks: BareHooks,
    sandbox: SandboxConfig,
    /// What the owner guards from the session these are made for.
    permissions: Arc<Permissions>,
    paths: SandboxPaths,
    /// What a command may inherit, without the keys the config names.
    env: Vec<(String, String)>,
}

/// A shell that is confined as a session working in one directory is.
struct Confined {
    shell: Shell,
    grant: Grant,
    files: FileAccess,
    tmp: PathBuf,
    /// How long each command may take, in seconds.
    limit_s: u64,
    /// Holds `tmp`.
    _scratch: tempfile::TempDir,
}

/// The refusals of a command no session ran, which no session's log can take.
struct Unheard;

impl AuditSink for Unheard {
    fn record(&self, _denial: &NetworkDenial) {}
}

impl Confined {
    fn run(&self, command: &str) -> Result<String, String> {
        let mut call = ShellCall::new("agent-worktree", command);
        call.timeout_s = Some(self.limit_s);
        call.grant = Some(&self.grant);
        call.files = Some(&self.files);
        let outcome = block_on(self.shell.run(call, &CancellationToken::new()))
            .map_err(|error| error.to_string())?;
        if outcome.stopped.is_some() {
            return Err("git did not finish in time".to_owned());
        }
        if outcome.status.success() {
            Ok(outcome.output)
        } else {
            Err(outcome.output)
        }
    }
}

/// Runs a line in a sandbox that could be made, and otherwise says why it could not.
fn ran(confined: &Result<Confined, Fail>, line: &str) -> Result<String, String> {
    match confined {
        Ok(confined) => confined.run(line),
        Err(fail) => Err(fail.to_string()),
    }
}

/// What was made for an agent whose start is still going on. A start that is given up
/// while git works drops this once git is done, and that takes it back.
struct Unclaimed {
    ground: Ground,
    worktree: Option<AgentWorktree>,
}

impl Drop for Unclaimed {
    fn drop(&mut self) {
        if let Some(worktree) = &self.worktree {
            self.ground.forget(worktree);
        }
    }
}

impl Ground {
    /// What making the worktree of a fork takes, for a session that works in `source`, under
    /// the rules its config has now.
    pub(crate) fn for_fork(source: &Path, overrides: &Given) -> Result<Self, Fail> {
        let sources = app::sources_at(
            Some(source),
            ProjectConfigPolicy::IgnoreUntrusted,
            overrides,
        )?;
        let sandbox = load_sandbox_config(&sources)
            .map_err(app::fail_from)?
            .sandbox;
        let permissions = load_permissions_config(&sources).map_err(app::fail_from)?;
        let permissions = Arc::new(Permissions::new(&permissions));
        Self::of(source, overrides, Some((sandbox, permissions)))
    }

    /// Whether the `worktree` plugin, which these belong to, is on.
    pub(crate) fn makes_worktrees(&self) -> bool {
        self.worktrees.enabled()
    }

    /// What working on a worktree of the checkout at `source` takes, in the sandbox and
    /// under the permissions of a session, or for work on refs alone, which guards no
    /// files, in the sandbox the config there asks for.
    fn of(
        source: &Path,
        overrides: &Given,
        bounds: Option<(SandboxConfig, Arc<Permissions>)>,
    ) -> Result<Self, Fail> {
        // Read the same way whenever it is, so a project whose files changed since it
        // was trusted does not keep an agent from ending.
        let (sources, setup, plugins) = app::load_at(
            Some(source),
            ProjectConfigPolicy::IgnoreUntrusted,
            Load::Listing,
            overrides,
        )?;
        let paths = SandboxPaths::of(&sources)?;
        let plugins = Arc::new(plugins);
        let enabled = plugins
            .enabled()
            .any(|manifest| manifest.id == servo_agent_plugin_worktree::ID);
        let worktrees = Worktrees::read(
            &setup.plugins,
            enabled,
            &sources.env,
            paths.servo_home.clone(),
        )?
        .trusting(overrides.trust.clone());
        let (sandbox, permissions) = match bounds {
            Some(bounds) => bounds,
            None => {
                let setup = load_sandbox_config(&sources).map_err(app::fail_from)?;
                (setup.sandbox, Arc::default())
            }
        };
        Ok(Self {
            worktrees,
            hooks: BareHooks::of(
                &setup,
                &plugins,
                sandbox.clone(),
                paths.clone(),
                sources.env.clone(),
            ),
            plugins,
            sandbox,
            permissions,
            paths,
            env: sources
                .env
                .into_iter()
                .filter(|(_, value)| !setup.sensitive_values.contains(value))
                .collect(),
        })
    }

    /// A shell whose commands can write what those of a session in `workspace` can, and
    /// what is at or below each of `more`. Without a workspace they can write only that
    /// and temporary files. `files` is what the owner's entries guard from them, and an
    /// entry that would ask is not asked about `own`, which git itself has to write.
    fn confined(
        &self,
        workspace: Option<&Path>,
        more: &[PathBuf],
        files: Vec<FileRule>,
        own: &[PathBuf],
    ) -> Result<Confined, Fail> {
        let failed = |error: std::io::Error| {
            Fail::new(
                format!("no temporary directory could be made for git: {error}"),
                "check that the system's temporary directory is writable",
            )
        };
        let scratch = tempfile::Builder::new()
            .prefix("servo-agent-")
            .tempdir()
            .map_err(failed)?;
        // Laid out as a session's directory, the only place a sandbox lets commands
        // write temporary files.
        let dir = scratch.path().canonicalize().map_err(failed)?;
        let tmp = dir.join(SESSION_TMP_DIR);
        std::fs::create_dir(&tmp).map_err(failed)?;
        let workspace = workspace.unwrap_or(&tmp);
        let paths = SandboxPaths {
            cwd: workspace.to_path_buf(),
            ..self.paths.clone()
        };
        let context = sandbox::context(&self.sandbox, &paths)
            .with_session_dir(Some(dir))
            .with_audit(Some(Arc::new(Unheard)))
            .with_reads_denials(false)
            .with_file_rules(files);
        let executor = app::create_executor(&self.plugins, &self.sandbox.mode, &context)?;
        let mut settings = ShellSettings::new(workspace);
        settings.env_allow.clone_from(&self.sandbox.env_allow);
        settings.env_allow.extend(GIT_CONFIG.map(str::to_owned));
        settings.temp_dir = Some(tmp.clone());
        // A command can replace one of these with a link, and the grant must not follow.
        let write = more
            .iter()
            .filter(|more| !more.is_symlink())
            .map(|more| more.to_string_lossy().into_owned());
        Ok(Confined {
            shell: Shell::with_env(executor, settings, self.env.iter().cloned()),
            // A granted command takes what it left running with it when it ends, which
            // is wanted here even when nothing more is granted.
            grant: Grant::Capabilities(Capabilities::new(write.collect(), None)),
            files: FileAccess::enforced(
                own.iter()
                    .map(|path| {
                        FileRule::new(
                            PathGlob::literal(path),
                            PermissionAccess::Write,
                            PermissionVerdict::Allow,
                        )
                    })
                    .collect(),
            ),
            tmp,
            // As long as a command may take at all.
            limit_s: u64::MAX,
            _scratch: scratch,
        })
    }

    /// A shell whose commands can write the refs of the repository `checkout` is in, and
    /// not its files: an agent can put a link to one of them where git keeps a ref's log.
    fn refs(&self, checkout: &Path) -> Result<Confined, Fail> {
        let shared = Checkout::detect(checkout).map(|checkout| checkout.common_dir);
        let refs: Vec<PathBuf> = shared
            .iter()
            .flat_map(|shared| REFS.map(|name| shared.join(name)))
            .collect();
        // None of what git runs for a ref is the project's.
        self.confined(None, &refs, Vec::new(), &[])
    }

    /// Take back what a start made.
    fn forget(&self, worktree: &AgentWorktree) {
        if let Ok(Some(tree)) = agent::Tree::find(worktree, None) {
            let refs = self.refs(Path::new(&worktree.source));
            tree.forget(&|line| ran(&refs, line));
        }
    }

    /// Make what `owner` starts from, out of the checkout `source` is in, with the sandbox
    /// of a session that works in `cwd`. `session` is the fork, or the session of an agent.
    fn begin(
        &self,
        source: &Path,
        cwd: &Path,
        owner: agent::Owner<'_>,
        session: &SessionId,
    ) -> Result<agent::Start, Fail> {
        let root = self.worktrees.root()?;
        // A session below the top of its checkout cannot write there, and what is
        // recorded has to go somewhere. An agent in a worktree can write it as well.
        let objects: Vec<PathBuf> = Checkout::detect(source)
            .iter()
            .map(|checkout| checkout.common_dir.join("objects"))
            .filter(|objects| unlinked(objects))
            .collect();
        // Recording a file the model may not read would put it in a commit, where it can.
        let files = self.permissions.agent_file_rules(cwd).map_err(unguarded)?;
        let confined = self.confined(Some(cwd), &objects, files, &objects)?;
        let refs = self.refs(source)?;
        let unread = self.unread(cwd)?;
        let unread = |file: &Path| unread.iter().any(|files| files.is_match(file));
        agent::start(
            source,
            &root,
            owner,
            session.as_str(),
            agent::Scratch {
                dir: &confined.tmp,
                unread: &unread,
            },
            agent::Sandboxes {
                files: &|line| confined.run(line),
                refs: &|line| refs.run(line),
            },
        )
        .map_err(refused)
    }

    /// Make what an agent of `session` starts from, out of the checkout `source` is in,
    /// with the sandbox of a session that works in `parent_cwd`.
    fn start(
        &self,
        source: &Path,
        parent_cwd: &Path,
        label: Option<&str>,
        session: &SessionId,
    ) -> Result<(AgentWorktree, Vec<String>), Fail> {
        let root = self.worktrees.root()?;
        let (content, standing) = self.worktrees.source_standing(source)?;
        let started = self.begin(source, parent_cwd, agent::Owner::Agent(label), session)?;
        let mut notes = Vec::new();
        if let Some(untracked) = started.untracked {
            notes.push(format!(
                "Branch {} starts from a copy of the uncommitted changes in {}, with {}.",
                started.worktree.branch,
                started.worktree.source,
                match untracked {
                    1 => "1 untracked file".to_owned(),
                    count => format!("{count} untracked files"),
                }
            ));
        }
        if !matches!(standing, Standing::Untrusted(_)) {
            let missing = agent::Tree::find(&started.worktree, Some(&root))
                .ok()
                .flatten()
                .and_then(|tree| {
                    let missing = tree.left_out(&content.files()).ok()?;
                    let first = missing.first()?;
                    Some(match missing.len() {
                        1 => format!("{first:?}, which is"),
                        count => format!("{first:?} and {} more, which are", count - 1),
                    })
                });
            if let Some(missing) = missing {
                let mut note = format!(
                    "The agent will run without {missing} not in git, so not in its worktree."
                );
                // Its own grant reaches a worktree only for the same files, apart from its
                // skills. What it takes from the main checkout covers fewer of them too.
                if standing == Standing::Granted
                    && Checkout::detect(source).is_some_and(|checkout| checkout.is_linked())
                {
                    note.push_str(" It may also run as if this project were not trusted.");
                }
                notes.push(note);
            }
        }
        Ok((started.worktree, notes))
    }

    /// The worktree of an agent, made on its branch when it is not there.
    fn open(&self, held: &AgentWorktree) -> Result<Opened, Fail> {
        let root = self.worktrees.root()?;
        let tree = agent::Tree::find(held, Some(&root))
            .map_err(refused)?
            .ok_or_else(|| gone(&held.source))?;
        if let Some(path) = tree.path() {
            return Ok(Opened {
                path: path.to_path_buf(),
                made: false,
                problems: Vec::new(),
            });
        }
        let made = self.make(&tree, held, None)?;
        Ok(Opened {
            path: made.path,
            made: true,
            problems: made.included.problems,
        })
    }

    /// Make the worktree `tree` found no files of. What its source had not committed since
    /// `loose` is not committed there either, when that is given.
    fn make(
        &self,
        tree: &agent::Tree<'_>,
        held: &AgentWorktree,
        loose: Option<&str>,
    ) -> Result<Filled, Fail> {
        let refs = self.refs(Path::new(&held.source))?;
        let path = tree.attach(&|line| refs.run(line)).map_err(refused)?;
        let ready = self
            .permissions
            .file_rules_around_new_checkout(Path::new(&held.source))
            .map_err(unguarded)
            .and_then(|files| {
                let mut own = git_files(&path, &held.branch);
                own.push(path.clone());
                self.confined(Some(&path), &[], files, &own)
            })
            .and_then(|confined| {
                let run = |line: &str| confined.run(line);
                tree.fill(&path, &run).map_err(refused)?;
                if let Some(head) = loose {
                    tree.loosen(&path, head, &run).map_err(refused)?;
                }
                let unread = self.unread(&path)?;
                let unread = |file: &Path| unread.iter().any(|files| files.is_match(file));
                tree.steady(&path, &unread, &run).map_err(refused)
            })
            .and_then(|()| self.include(Path::new(&held.source), &path))
            .and_then(|included| {
                let untrusted = self
                    .worktrees
                    .settle_trust(Path::new(&held.source), &path)?;
                tree.settle(&path).map_err(refused)?;
                Ok((untrusted, included))
            });
        match ready {
            Ok((untrusted, included)) => Ok(Filled {
                path,
                untrusted,
                included,
            }),
            Err(fail) => {
                // One that stays is marked as unfinished, and goes the next time.
                let _ = tree.take_down(&path);
                Err(fail)
            }
        }
    }

    /// Copy to the new worktree at `path` what `.worktreeinclude` names, less what the
    /// session these are made for may not read.
    fn include(&self, source: &Path, path: &Path) -> Result<Included, Fail> {
        let Some(main) = Checkout::detect(source).and_then(|checkout| checkout.main()) else {
            return Ok(Included::default());
        };
        let unread = self.unread(&main)?;
        let denied = app::read_denied(
            &self.env.iter().cloned().collect(),
            self.paths.servo_home.as_deref(),
            self.paths.user_config.as_deref(),
            &self.sandbox.read_deny,
        );
        let denied: Vec<PathBuf> = denied.iter().map(|path| resolve_links(path)).collect();
        Ok(self.worktrees.include(source, path, &|file| {
            unread.iter().any(|files| files.is_match(file))
                || denied.iter().any(|denied| file.starts_with(denied))
        }))
    }

    /// Make the worktree of the fork `session` of a session that works in `cwd`, with its
    /// files as they are now. Nothing of it stays when this fails.
    pub(crate) fn fork(
        &self,
        cwd: &Path,
        session: &SessionId,
        files: Option<&Snapshot>,
    ) -> Result<(AgentWorktree, Filled), Fail> {
        let root = self.worktrees.root()?;
        let owner = agent::Owner::Fork(self.worktrees.prefix(), files);
        let held = self.begin(cwd, cwd, owner, session)?.worktree;
        let made = agent::Tree::of_fork(&held, Some(&root), session.as_str())
            .map_err(refused)
            .and_then(|tree| tree.ok_or_else(|| gone(&held.source)))
            .and_then(|tree| self.make(&tree, &held, None));
        match made {
            Ok(made) => Ok((held, made)),
            Err(fail) => {
                self.unfork(&held, session);
                Err(fail)
            }
        }
    }

    /// Make a worktree that a session which works in `cwd` goes on in, with its files as they
    /// are now. Unlike in a fork, what was not committed there is not committed here. `key`
    /// is what [`unfork`](Self::unfork) takes it back by, and no session's id.
    pub(crate) fn relocate(
        &self,
        cwd: &Path,
        key: &SessionId,
    ) -> Result<(AgentWorktree, Filled), Fail> {
        let root = self.worktrees.root()?;
        let owner = agent::Owner::Fork(self.worktrees.prefix(), None);
        let held = self.begin(cwd, cwd, owner, key)?.worktree;
        let made = agent::Tree::of_fork(&held, Some(&root), key.as_str())
            .map_err(refused)
            .and_then(|tree| tree.ok_or_else(|| gone(&held.source)))
            .and_then(|tree| {
                let made = self.make(&tree, &held, held.base.as_deref())?;
                let refs = self.refs(Path::new(&held.source));
                tree.let_start_go(&|line| ran(&refs, line));
                Ok(made)
            });
        match made {
            Ok(made) => Ok((held, made)),
            Err(fail) => {
                self.unfork(&held, key);
                Err(fail)
            }
        }
    }

    /// The files that `turn` left, for a session that works in `cwd` and whose `worktree`
    /// plugin keeps its state in `state`, or why they are not known.
    pub(crate) fn files_of(
        &self,
        state: &Path,
        cwd: &Path,
        turn: &str,
    ) -> Result<Result<Snapshot, String>, Fail> {
        let unread = self.unread(cwd)?;
        let unread = |file: &Path| unread.iter().any(|files| files.is_match(file));
        turns::find(state, cwd, turn, &unread).map_err(refused)
    }

    /// The files that are not as `then` has them, for a session that works in `cwd`.
    pub(crate) fn changed_since(
        &self,
        then: &Snapshot,
        cwd: &Path,
    ) -> Result<Vec<ChangedFile>, Fail> {
        let files = self.permissions.agent_file_rules(cwd).map_err(unguarded)?;
        let confined = self.confined(Some(cwd), &[], files, &[])?;
        let unread = self.unread(cwd)?;
        let unread = |file: &Path| unread.iter().any(|files| files.is_match(file));
        let scratch = agent::Scratch {
            dir: &confined.tmp,
            unread: &unread,
        };
        then.changed(cwd, scratch, &|line| confined.run(line))
            .map_err(refused)
    }

    /// What is new in the worktree of a fork at `fork`, for the checkout at `source`.
    pub(crate) fn new_in_fork(
        &self,
        fork: &Path,
        source: &Path,
        since: Since<'_>,
    ) -> Result<Changes, Fail> {
        let objects: Vec<PathBuf> = Checkout::detect(source)
            .iter()
            .map(|checkout| checkout.common_dir.join("objects"))
            .filter(|objects| unlinked(objects))
            .collect();
        let files = self.permissions.agent_file_rules(fork).map_err(unguarded)?;
        let confined = self.confined(Some(fork), &objects, files, &objects)?;
        let unread = self.unread(fork)?;
        let unread = |file: &Path| unread.iter().any(|files| files.is_match(file));
        let scratch = agent::Scratch {
            dir: &confined.tmp,
            unread: &unread,
        };
        Changes::in_fork(fork, source, since, scratch, &|line| confined.run(line)).map_err(refused)
    }

    /// Write `changes` to the files they are for, or with `only_ask` nothing, and give those
    /// they do not fit. Nothing is written when there are any.
    pub(crate) fn apply(&self, changes: &Changes, only_ask: bool) -> Result<Vec<String>, Fail> {
        let to = changes.to();
        let files = self.permissions.agent_file_rules(to).map_err(unguarded)?;
        let confined = self.confined(Some(to), &[], files, &[])?;
        let scratch = agent::Scratch {
            dir: &confined.tmp,
            unread: &|_| false,
        };
        let run = |line: &str| confined.run(line);
        match only_ask {
            true => changes.misfits(scratch, &run),
            false => changes.apply(scratch, &run),
        }
        .map_err(refused)
    }

    /// Keep what `changes` took for as long as the fork `session` is stored, or let it go
    /// when they are those of a take that is reversed.
    pub(crate) fn note(&self, changes: &Changes, session: &SessionId) -> Result<(), Fail> {
        let refs = self.refs(changes.to())?;
        let kept = changes.note(session.as_str(), &|line| refs.run(line));
        kept.map_err(refused)
    }

    /// Make the worktree of the fork `session` again at `place`, from its branch, or from
    /// what it started from when that is gone.
    pub(crate) fn refork(
        &self,
        held: &AgentWorktree,
        session: &SessionId,
        place: &Path,
    ) -> Result<(), Fail> {
        let root = self.worktrees.root().ok();
        let tree = agent::Tree::of_fork(held, root.as_deref(), session.as_str())
            .map_err(refused)?
            .ok_or_else(|| gone(&held.source))?
            .at(place);
        self.make(&tree, held, None).map(drop)
    }

    /// Remove the worktree of the fork `session` and its branch if nothing was done in it.
    pub(crate) fn end_unused(&self, held: &AgentWorktree, session: &SessionId) -> Result<(), Fail> {
        let root = self.worktrees.root().ok();
        let Some(tree) =
            agent::Tree::of_fork(held, root.as_deref(), session.as_str()).map_err(refused)?
        else {
            return Ok(());
        };
        let Some(path) = tree.path() else {
            return Ok(());
        };
        let trusted = ProjectRoot::resolve(path).ok();
        let files = self.permissions.agent_file_rules(path).map_err(unguarded)?;
        let confined = self.confined(Some(path), &[], files, &[])?;
        let refs = self.refs(Path::new(&held.source));
        let went = tree
            .end_unused(agent::Sandboxes {
                files: &|line| confined.run(line),
                refs: &|line| ran(&refs, line),
            })
            .map_err(refused)?;
        if let Some(trusted) = trusted.filter(|_| went) {
            self.worktrees.forget_trust(&trusted);
        }
        Ok(())
    }

    /// Take back what [`fork`](Self::fork) made, for a session that did not come to be.
    pub(crate) fn unfork(&self, held: &AgentWorktree, session: &SessionId) {
        let root = self.worktrees.root().ok();
        let Ok(Some(tree)) = agent::Tree::of_fork(held, root.as_deref(), session.as_str()) else {
            return;
        };
        if let Some(path) = tree.path() {
            let trusted = ProjectRoot::resolve(path).ok();
            if tree.take_down(path).is_ok()
                && let Some(trusted) = trusted
            {
                self.worktrees.forget_trust(&trusted);
            }
        }
        let refs = self.refs(Path::new(&held.source));
        tree.forget(&|line| ran(&refs, line));
    }

    /// The files the owner's entries keep an agent that works at `path` from reading.
    fn unread(&self, path: &Path) -> Result<Vec<PathMatcher>, Fail> {
        let places = PathPlaces::new(path, self.paths.user_home.as_deref(), &[]);
        self.permissions
            .agent_file_rules(path)
            .and_then(|rules| {
                rules
                    .iter()
                    .filter(|rule| {
                        rule.access == PermissionAccess::Read
                            && rule.verdict != PermissionVerdict::Allow
                    })
                    .map(|rule| rule.pattern.resolve(&places))
                    .collect()
            })
            .map_err(unguarded)
    }

    /// Where git finds out what the worktree at `path` has that is not committed. It writes
    /// nothing there.
    fn looking(&self, path: &Path) -> Result<Confined, Fail> {
        let files = self.permissions.agent_file_rules(path).map_err(unguarded)?;
        Ok(Confined {
            limit_s: CLOSING_LIMIT_S,
            ..self.confined(Some(path), &[], files, &[])?
        })
    }

    /// The files that an agent has not committed in its worktree, for the agent to see to.
    /// None when git cannot tell: its end says so.
    fn uncommitted(&self, held: &AgentWorktree) -> Vec<String> {
        let root = self.worktrees.root().ok();
        let Ok(Some(tree)) = agent::Tree::find(held, root.as_deref()) else {
            return Vec::new();
        };
        let Some(path) = tree.path() else {
            return Vec::new();
        };
        let (Ok(confined), Ok(unread)) = (self.looking(path), self.unread(path)) else {
            return Vec::new();
        };
        let unread = |file: &Path| unread.iter().any(|files| files.is_match(file));
        let scratch = agent::Scratch {
            dir: &confined.tmp,
            unread: &unread,
        };
        tree.uncommitted(scratch, &|line| confined.run(line))
            .unwrap_or_default()
    }

    /// Say what an agent left, and remove what is no longer needed. `unmade` is an agent
    /// whose worktree could not be made.
    fn end(&self, held: &AgentWorktree, retire: bool, unmade: bool) -> AgentWork {
        let root = self.worktrees.root().ok();
        let end = || {
            let Some(tree) = agent::Tree::find(held, root.as_deref())? else {
                return Ok(agent::Left::default());
            };
            let path = tree.path().map(Path::to_path_buf);
            // Resolved while the worktree is still there: a directory that is gone has
            // no trust identity.
            let trusted = path
                .as_deref()
                .and_then(|path| ProjectRoot::resolve(path).ok());
            let looking = path
                .as_deref()
                .and_then(|path| Some((self.looking(path).ok()?, self.unread(path).ok()?)));
            let refs = self.refs(Path::new(&held.source));
            let refs = |line: &str| ran(&refs, line);
            let left = match &looking {
                None => tree.end(None, &refs, retire, unmade),
                Some((confined, unread)) => {
                    let unread = |file: &Path| unread.iter().any(|files| files.is_match(file));
                    let scratch = agent::Scratch {
                        dir: &confined.tmp,
                        unread: &unread,
                    };
                    let files = |line: &str| confined.run(line);
                    tree.end(Some((scratch, &files)), &refs, retire, unmade)
                }
            }?;
            if let Some(trusted) = trusted.filter(|root| !root.as_path().exists()) {
                self.worktrees.forget_trust(&trusted);
            }
            Ok::<_, servo_agent_plugin_worktree::git::Refusal>(left)
        };
        match end() {
            Ok(left) => AgentWork {
                facts: left.facts,
                files: left.files,
                uncommitted: left.uncommitted,
            },
            // What git said may hold words a command chose.
            Err(_) => AgentWork {
                facts: vec![format!(
                    "Its work is on branch {}, but git could not say what changed there.",
                    held.branch
                )],
                ..AgentWork::default()
            },
        }
    }
}

/// Say what git still has of the agents of `sessions`, which are being deleted: the
/// worktrees of `held`, which stay, and the refs in the repositories `sources` are in
/// that could not go.
pub(crate) fn release(
    held: &[AgentWorktree],
    sources: &[PathBuf],
    sessions: &[&str],
    overrides: &Given,
) -> Vec<String> {
    let mut said = Vec::new();
    for held in held {
        let root = Ground::of(Path::new(&held.source), overrides, None)
            .and_then(|ground| ground.worktrees.root())
            .ok();
        let tree = agent::Tree::find(held, root.as_deref()).ok().flatten();
        if let Some(path) = tree.as_ref().and_then(agent::Tree::path) {
            said.push(format!(
                "an agent's worktree stays at {}, for branch {}",
                path.display(),
                held.branch
            ));
        }
    }
    let mut seen = BTreeSet::new();
    for source in sources {
        let Some(checkout) = Checkout::detect(source) else {
            continue;
        };
        if !seen.insert(checkout.common_dir) {
            continue;
        }
        // Only a repository that has something to delete needs a sandbox.
        let refs = OnceCell::new();
        let sandbox = |line: &str| {
            let refs = refs.get_or_init(|| {
                Ground::of(source, overrides, None).and_then(|ground| ground.refs(source))
            });
            ran(refs, line)
        };
        let source = source.display();
        match agent::let_go(&checkout.root, sessions, &sandbox) {
            Ok(kept) => said.extend(kept.into_iter().map(|kept| {
                if kept.only_copy {
                    format!(
                        "{} stays in {source}, because nothing else has the uncommitted \
                         changes an agent or a fork started from; {} deletes it",
                        kept.reference,
                        kept.deletion()
                    )
                } else {
                    format!("{} could not be deleted from {source}", kept.reference)
                }
            })),
            Err(refusal) => said.push(format!(
                "what agents and forks started from stays in {source}: {}",
                refused(refusal)
            )),
        }
    }
    said
}

/// The folder of the worktree at `root` that is where `dir` is in its checkout, so that
/// an agent works in no more of its worktree than its parent does of the project.
pub(super) fn same_folder(dir: &Path, source: &Path, root: &Path) -> Result<PathBuf, Fail> {
    let refused = || {
        Fail::new(
            format!(
                "the folder of the worktree {} that matches {} cannot be used",
                root.display(),
                dir.display()
            ),
            "remove what stands there, or start a new agent",
        )
    };
    // A session that was moved since is in another checkout.
    let below = match dir.strip_prefix(source) {
        Ok(below) => below.to_path_buf(),
        Err(_) => Checkout::detect(dir)
            .and_then(|checkout| dir.strip_prefix(checkout.root).ok().map(Path::to_path_buf))
            .ok_or_else(refused)?,
    };
    if below.as_os_str().is_empty() {
        return Ok(root.to_path_buf());
    }
    let folder = root.join(&below);
    make_below(&folder, root);
    // A link there could lead anywhere, the top of the worktree included.
    let expected = root.canonicalize().map_err(|_| refused())?.join(&below);
    match folder.canonicalize() {
        Ok(real) if real == expected && real.is_dir() => Ok(real),
        _ => Err(refused()),
    }
}

/// Where git keeps what it writes about the checkout of `branch` at `path`. The
/// repository's filters run as it does, so no other branch is among these.
fn git_files(path: &Path, branch: &str) -> Vec<PathBuf> {
    let Some(checkout) = Checkout::detect(path) else {
        return Vec::new();
    };
    [
        "objects".to_owned(),
        format!("refs/heads/{branch}"),
        format!("refs/heads/{branch}.lock"),
        format!("logs/refs/heads/{branch}"),
        // Where a repository keeps its branches in tables, one holds them all.
        "reftable".to_owned(),
    ]
    .into_iter()
    .map(|name| checkout.common_dir.join(name))
    .chain([checkout.git_dir])
    .filter(|file| unlinked(file))
    .collect()
}

/// Whether `path` is where it says it is. A command can put a link in its place, and an
/// entry lifted for it would be lifted for wherever that leads.
fn unlinked(path: &Path) -> bool {
    resolve_links(path) == path
}

fn unguarded(error: Error) -> Fail {
    Fail::new(
        format!("a permissions.files entry could not be kept for the worktree: {error}"),
        "change the entry, or the name of the folder the entry is about",
    )
}

fn gone(source: &str) -> Fail {
    Fail::new(
        format!("{source}, the checkout this worktree is of, is gone"),
        "start again in a checkout that exists",
    )
}

impl ChildSessions {
    /// What working on a worktree of the checkout at `source` takes.
    fn ground(&self, source: &Path) -> Result<Ground, Fail> {
        let bounds = (self.run_sandbox(), Arc::clone(&self.permissions));
        Ground::of(source, &self.overrides, Some(bounds))
    }

    /// Make what an agent with a worktree of its own starts from.
    pub(super) async fn start_worktree(
        &self,
        source: &Path,
        parent_cwd: &Path,
        label: Option<String>,
        session: &SessionId,
    ) -> Result<(Option<AgentWorktree>, Vec<String>), Fail> {
        let ground = self.ground(source)?;
        let (source, parent_cwd) = (source.to_path_buf(), parent_cwd.to_path_buf());
        let session = session.clone();
        let (mut made, notes) = blocking(move || {
            let (worktree, notes) =
                ground.start(&source, &parent_cwd, label.as_deref(), &session)?;
            let worktree = Some(worktree);
            Ok((Unclaimed { ground, worktree }, notes))
        })
        .await?;
        Ok((made.worktree.take(), notes))
    }

    /// Make a worktree that no agent owns, for `session`, which works in `cwd`.
    pub(crate) async fn shared_worktree(
        &self,
        session: &SessionId,
        cwd: &Path,
        label: &str,
    ) -> Result<SharedWorktree, Fail> {
        let label = Some(label.to_owned());
        let (made, notes) = self.start_worktree(cwd, cwd, label, session).await?;
        let held = made.ok_or_else(|| gone(&cwd.display().to_string()))?;
        let held = held.with_shared(true);
        let opened = self.open_worktree(&held).await.and_then(|opened| {
            let dir = same_folder(cwd, Path::new(&held.source), &opened.path)?;
            Ok(SharedWorktree::new(held.clone(), dir, notes))
        });
        if opened.is_err() {
            self.forget_worktree(&held).await;
        }
        opened
    }

    /// Where a line runs in the worktree `held`, for the session in `session_dir` that works
    /// in `cwd`. It is made again when it is not there.
    pub(crate) async fn place_in(
        &self,
        held: &AgentWorktree,
        cwd: &Path,
        session_dir: Option<PathBuf>,
    ) -> Result<LinePlace, Fail> {
        let root = self.open_worktree(held).await?.path;
        let dir = same_folder(cwd, Path::new(&held.source), &root)?;
        let ground = self.ground(Path::new(&held.source))?;
        let rules = self.permissions.agent_file_rules(&dir).map_err(unguarded)?;
        let paths = SandboxPaths {
            cwd: dir.clone(),
            ..ground.paths.clone()
        };
        let context = sandbox::context(&ground.sandbox, &paths)
            .with_session_dir(session_dir)
            .with_audit(Some(Arc::new(Unheard)))
            .with_file_rules(rules);
        let executor = app::create_executor(&ground.plugins, &ground.sandbox.mode, &context)?;
        Ok(LinePlace { dir, executor })
    }

    /// The directory of an agent's worktree.
    pub(super) async fn open_worktree(&self, held: &AgentWorktree) -> Result<Opened, Fail> {
        let ground = self.ground(Path::new(&held.source))?;
        let worktree = held.clone();
        let opened = blocking(move || ground.open(&worktree)).await;
        let mut unmade = self.unmade.lock().unwrap_or_else(PoisonError::into_inner);
        if opened.is_err() && held.base.is_some() {
            unmade.insert(held.branch.clone());
        } else {
            unmade.remove(&held.branch);
        }
        opened
    }

    /// Settle the worktree of an agent that ended, or of one whose parent's session is
    /// ending when `retire` says so.
    pub(crate) async fn end_worktree(&self, held: &AgentWorktree, retire: bool) -> AgentWork {
        let said = |fact: String| AgentWork {
            facts: vec![fact],
            ..AgentWork::default()
        };
        if !Path::new(&held.source).is_dir() {
            return said(format!(
                "{}, the checkout its branch {} is in, is gone.",
                held.source, held.branch
            ));
        }
        let unmade = self
            .unmade
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&held.branch);
        let worktree = held.clone();
        let ended = match self.ground(Path::new(&held.source)) {
            Ok(ground) => blocking(move || Ok(ground.end(&worktree, retire, unmade))).await,
            Err(fail) => Err(fail),
        };
        ended.unwrap_or_else(|_| {
            said(format!(
                "Its worktree on branch {} was left as it is, because Servo's config could \
                 not be read.",
                held.branch
            ))
        })
    }

    /// The files that an agent has not committed in its worktree.
    pub(crate) async fn uncommitted_files(&self, held: &AgentWorktree) -> Vec<String> {
        let Ok(ground) = self.ground(Path::new(&held.source)) else {
            return Vec::new();
        };
        let worktree = held.clone();
        blocking(move || Ok(ground.uncommitted(&worktree)))
            .await
            .unwrap_or_default()
    }

    /// Take back what [`start_worktree`](Self::start_worktree) made.
    pub(crate) async fn forget_worktree(&self, held: &AgentWorktree) {
        let Ok(ground) = self.ground(Path::new(&held.source)) else {
            return;
        };
        let worktree = held.clone();
        let _ = blocking(move || {
            ground.forget(&worktree);
            Ok(())
        })
        .await;
    }
}

#[cfg(test)]
mod tests;
