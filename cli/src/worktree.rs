//! The one place Servo creates a git worktree for a session, and removes one.
//!
//! `servo run --worktree`, a session created with `WorktreeChoice::New`, and the
//! lazy move before a session's first prompt all come here, so every worktree
//! Servo makes is left with the same trust decision ([ADR-0072]). The git work
//! itself is the `worktree` plugin's library; this module decides when to call it
//! and what the person is told.
//!
//! [ADR-0072]: https://github.com/brandonburrus/servo/blob/main/spec/adr/0072-linked-worktrees-inherit-trust.md

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use servo_agent_core::{
    PluginSettings, ProjectContent, ProjectRoot, RunTrust, Standing, TRUST_FILE, TrustError,
    TrustStore,
};
use servo_agent_plugin_sdk::{ClosedFiles, PluginConfig, SessionId, Warning, WorktreeRemoved};
use servo_agent_plugin_worktree::git::include::{INCLUDE_FILE, Included};
use servo_agent_plugin_worktree::git::{self, Checkout};
use servo_agent_plugin_worktree::{ID, Settings};

use crate::app;
use crate::args::Fail;

/// How `git::add` says a repository has nothing to branch from yet.
const NO_COMMIT: &str = "has no commit to branch from";

/// What to do about ignored files that a worktree did not get.
pub(crate) const UNCOPIED: &str = "copy what is missing into the worktree yourself";

/// How many changed files a refused removal names.
const NAMED_FILES: usize = 20;

/// The keys of a plugin entry the host owns, which core removes before a plugin
/// reads its settings; the plugin's own type refuses any key it does not know.
const HOST_KEYS: &[&str] = &["disabled", "hook_timeout_s", "command", "args"];

/// Provenance metadata a loaded config attaches to a plugin entry
/// (`core::config::PLUGIN_LAYERS_KEY`, not public outside the core crate), stripped
/// the same way as `HOST_KEYS` before the plugin's `deny_unknown_fields` type reads it.
const LAYERS_KEY: &str = "$layers";

/// The `worktree` plugin's settings as a loaded config left them, with what
/// creating a worktree needs besides.
#[derive(Clone, Debug)]
pub(crate) struct Worktrees {
    /// The plugin's settings, or `None` when the plugin is disabled.
    settings: Option<Settings>,
    /// The person's home, which a `~/` root is under.
    home: Option<PathBuf>,
    /// Servo's home, which the default root is under.
    servo_home: PathBuf,
    /// Where trust decisions are kept.
    trust: TrustStore,
    /// What is trusted for this run alone, which is written nowhere.
    run_trust: Option<RunTrust>,
    /// The files of the main checkout that the model may not read, where that is known.
    /// Without it a new worktree gets no copies.
    closed: Option<ClosedFiles>,
}

/// A worktree [`Worktrees::create`] made.
#[derive(Clone, Debug)]
pub(crate) struct Made {
    pub(crate) created: git::Created,
    /// The files that git ignores and that it got all the same.
    pub(crate) included: Included,
    /// Why the worktree of a trusted checkout did not come out trusted, and what could not
    /// be copied to it.
    pub(crate) warnings: Vec<Warning>,
    /// Whether its branch starts at a commit that was asked for.
    pub(crate) based: bool,
}

impl Made {
    /// The worktree as the store spells a session's directory.
    pub(crate) fn workspace(&self) -> Result<&str, Fail> {
        let path = &self.created.path;
        // The store keys a session by its directory's text, so a worktree whose
        // path is not UTF-8 has no spelling to record.
        path.to_str().ok_or_else(|| {
            Fail::new(
                format!("the worktree {} is not a UTF-8 path", path.display()),
                "set worktree.root to a path whose name is valid UTF-8",
            )
        })
    }

    /// What the person is told: where the worktree is, on which branch, and what
    /// it was branched from.
    pub(crate) fn lines(&self) -> Vec<String> {
        let created = &self.created;
        let mut lines = vec![format!(
            "Working in worktree {} on branch {}, from {} at {}",
            created.path.display(),
            created.branch,
            created.from,
            created.base
        )];
        if created.left_changes {
            let start = match self.based {
                true => created.from.as_str(),
                false => "the last commit",
            };
            lines.push(format!(
                "Uncommitted changes stayed in the source checkout; the worktree starts from \
                 {start}"
            ));
        }
        lines.extend(self.included.line());
        lines
    }
}

/// Where a new session works.
#[derive(Debug)]
pub(crate) enum Placement {
    /// In the directory it was asked for, with a note when the person should
    /// hear why no worktree was made.
    Kept(Option<String>),
    /// In a worktree made for it.
    Made(Made),
}

impl Worktrees {
    /// The settings a prepared session was loaded with.
    pub(crate) fn of(prepared: &app::Prepared) -> Result<Self, Fail> {
        let enabled = prepared.plugins.enabled().any(|manifest| manifest.id == ID);
        Self::read(
            &prepared.config.plugins,
            enabled,
            &prepared.env,
            prepared.home.clone(),
        )
        .map(|worktrees| {
            let main = Checkout::detect(&prepared.cwd).and_then(|checkout| checkout.main());
            Self {
                closed: main.map(|main| app::closed_by(prepared, &main)),
                ..worktrees.trusting(prepared.overrides.trust.clone())
            }
        })
    }

    /// Copy to the new worktree at `path` what `.worktreeinclude` names in the main checkout
    /// of the repository `source` is in, when that is trusted.
    pub(crate) fn include(
        &self,
        source: &Path,
        path: &Path,
        closed: &dyn Fn(&Path) -> bool,
    ) -> Included {
        let main = Checkout::detect(source).and_then(|checkout| checkout.main());
        let named = main.filter(|main| main.join(INCLUDE_FILE).symlink_metadata().is_ok());
        let trusted = named.filter(|main| {
            let standing = self.source_standing(main);
            standing.is_ok_and(|(_, standing)| !matches!(standing, Standing::Untrusted(_)))
        });
        trusted.map_or_else(Included::default, |main| {
            git::include::copy_included(&main, path, closed)
        })
    }

    /// The settings in `plugins`, for a plugin set that has the `worktree` plugin
    /// `enabled` or not, with the person's home read from `env`.
    pub(crate) fn read(
        plugins: &PluginSettings,
        enabled: bool,
        env: &BTreeMap<String, String>,
        servo_home: Option<PathBuf>,
    ) -> Result<Self, Fail> {
        let settings = match enabled {
            true => {
                let mut entry = plugins.get(ID).cloned().unwrap_or_default();
                entry.remove(LAYERS_KEY);
                for key in HOST_KEYS {
                    entry.remove(*key);
                }
                let settings = Settings::read(&PluginConfig::new(entry))
                    .map_err(|error| Fail::new(plain(error), "fix the worktree entry"))?;
                Some(settings)
            }
            false => None,
        };
        let servo_home = servo_home.ok_or_else(|| {
            Fail::new(
                "there is no home directory to keep worktrees in",
                "set SERVO_HOME to a directory servo may write to",
            )
        })?;
        Ok(Self {
            settings,
            home: app::user_home(env),
            // The home `TrustStore::for_env` resolves too, so `servo trust` reads
            // the decisions written here.
            trust: TrustStore::at(servo_home.join(TRUST_FILE)),
            servo_home,
            run_trust: None,
            closed: None,
        })
    }

    /// The same, in a run that `trust` trusts content for.
    pub(crate) fn trusting(mut self, trust: Option<RunTrust>) -> Self {
        self.run_trust = trust;
        self
    }

    /// Remove a worktree Servo created at `path`, then its branch when Servo
    /// made that too and git agrees it is merged, then its trust.
    ///
    /// `force` deletes uncommitted work with it, which otherwise refuses the
    /// removal. `holder` names a session working in the worktree, which refuses
    /// it either way.
    pub(crate) fn remove(
        &self,
        path: &Path,
        force: bool,
        holder: impl FnOnce(&Path) -> Result<Option<(SessionId, u32)>, Fail>,
    ) -> Result<WorktreeRemoved, Fail> {
        let listed = "run /worktree ls to see the worktrees";
        let path = fs::canonicalize(path).map_err(|error| {
            Fail::new(
                format!("{} cannot be read: {error}", path.display()),
                listed,
            )
        })?;
        let root = self.root()?;
        let root = fs::canonicalize(&root).unwrap_or(root);
        if !path.starts_with(&root) {
            return Err(Fail::new(
                format!(
                    "{} is not under the worktree root {}, so Servo did not create it",
                    path.display(),
                    root.display()
                ),
                "remove it with git worktree remove if it should go",
            ));
        }
        let checkout = git::Checkout::detect(&path)
            .filter(|checkout| checkout.root == path)
            .ok_or_else(|| Fail::new(format!("{} is not a worktree", path.display()), listed))?;
        if !checkout.is_linked() {
            return Err(Fail::new(
                format!(
                    "{} is a repository's main checkout, which is never removed",
                    path.display()
                ),
                listed,
            ));
        }
        let main = checkout.main().ok_or_else(|| {
            Fail::new(
                format!(
                    "{} has no main checkout Servo can find (a bare repository, or an \
                     unusual git directory layout), so it cannot be removed this way",
                    path.display()
                ),
                "remove it with git worktree remove from another worktree of the same repository",
            )
        })?;
        if let Some((id, pid)) = holder(&path)? {
            return Err(Fail::new(
                format!("session {id} (process {pid}) works in {}", path.display()),
                "close that session first",
            ));
        }
        if !force {
            let dirty = git::dirty_files(&path, true).map_err(refused)?;
            if !dirty.is_empty() {
                return Err(Fail::new(
                    format!(
                        "{} has changes git would lose: {}",
                        path.display(),
                        named_files(&dirty)
                    ),
                    "commit or discard them first",
                ));
            }
        }
        // Resolved while the checkout is still there: the trust identity is the
        // canonical directory, and a directory that is gone has none.
        let trust_root = ProjectRoot::resolve(&path).map_err(trust_fail)?;
        // A process standing in the checkout could read no config and resolve no
        // relative path once it is gone, as one started inside it does.
        let standing_in_it = std::env::current_dir()
            .and_then(fs::canonicalize)
            .is_ok_and(|cwd| cwd.starts_with(&path));
        if standing_in_it
            && let Some((name, _)) =
                crate::servo_paths::relative(|name| std::env::var_os(name)).next()
        {
            return Err(Fail::new(
                format!(
                    "{name} is a relative path, which would name somewhere else once {} is gone",
                    path.display()
                ),
                format!("set {name} to an absolute path and start servo again"),
            ));
        }
        git::remove(&main, &path, force).map_err(refused)?;
        if standing_in_it {
            // The main checkout is there: git just ran in it.
            let _ = std::env::set_current_dir(&main);
        }
        let branch = checkout.branch().map(str::to_owned);
        // The worktree is already gone, so a git that will not run now keeps the
        // branch rather than failing a removal that happened.
        let kept_because = branch.as_ref().and_then(|branch| {
            match git::is_servo_branch(&main, branch) {
                Ok(true) => git::delete_branch(&main, branch),
                Ok(false) => Ok(Some(format!("{branch} is not a branch Servo created"))),
                Err(refusal) => Err(refusal),
            }
            .unwrap_or_else(|refusal| Some(refusal.to_string()))
        });
        self.trust.revoke(&trust_root).map_err(|error| {
            Fail::new(
                format!(
                    "{} was removed, but its trust could not be revoked: {}",
                    path.display(),
                    error.problem()
                ),
                error.hint(),
            )
        })?;
        Ok(WorktreeRemoved::new(path)
            .with_branch_deleted(branch.is_some() && kept_because.is_none())
            .with_branch(branch)
            .with_kept_because(kept_because))
    }

    /// Where a session `worktree.auto` applies to works: a new worktree, unless
    /// the setting is off or `source` is somewhere a worktree cannot branch from.
    pub(crate) fn place(&self, source: &Path) -> Result<Placement, Fail> {
        if !self.auto() {
            return Ok(Placement::Kept(None));
        }
        let in_place = "so the session works there without a worktree";
        match git::Checkout::detect(source) {
            None => {
                return Ok(Placement::Kept(Some(format!(
                    "{} is not in a git checkout, {in_place}",
                    source.display()
                ))));
            }
            // A worktree of a worktree would branch from a branch the person may
            // never have meant to share, and nest checkouts they did not ask for.
            Some(checkout) if checkout.is_linked() => {
                return Ok(Placement::Kept(Some(format!(
                    "{} is already a worktree, {in_place}",
                    checkout.root.display()
                ))));
            }
            Some(_) => {}
        }
        match self.create(source, None) {
            Ok(made) => Ok(Placement::Made(made)),
            // A repository with no commit yet is where a person starts a project,
            // and that session is theirs to run rather than one to refuse.
            Err(fail) if fail.to_string().contains(NO_COMMIT) => {
                Ok(Placement::Kept(Some(format!("{fail}, {in_place}"))))
            }
            Err(fail) => Err(fail),
        }
    }

    /// Whether the plugin is on.
    pub(crate) fn enabled(&self) -> bool {
        self.settings.is_some()
    }

    /// The leading path segment of a new worktree's name.
    pub(crate) fn prefix(&self) -> &str {
        self.settings
            .as_ref()
            .map_or("", |settings| settings.default_prefix.as_str())
    }

    /// Whether new sessions get a worktree: the setting is on and the plugin is.
    pub(crate) fn auto(&self) -> bool {
        self.settings.as_ref().is_some_and(|settings| settings.auto)
    }

    /// [`create_from`](Self::create_from) where `source` is.
    pub(crate) fn create(&self, source: &Path, name: Option<&str>) -> Result<Made, Fail> {
        self.create_from(source, name, None)
    }

    /// Create a worktree of `source`'s repository, named `name` or at random, on a branch
    /// from `base` or else from where `source` is, and settle its trust.
    ///
    /// A failure to record that decision discards the worktree it would have
    /// applied to rather than leaving an untrusted-or-wrongly-trusted checkout
    /// behind for a retry to find and multiply: `git worktree add` is the one
    /// step this can retry from a clean slate, so nothing of it survives a step
    /// after it failing.
    pub(crate) fn create_from(
        &self,
        source: &Path,
        name: Option<&str>,
        base: Option<&str>,
    ) -> Result<Made, Fail> {
        let root = self.root()?;
        // Read before anything is created: a trust store that cannot be read
        // fails closed, and it should fail before it leaves a checkout behind.
        self.trust.roots().map_err(trust_fail)?;
        // The plugin is known enabled here: `self.root()` above already refused
        // a disabled one, so the settings this falls back from are never read.
        let created = git::add_from(source, &root, name, self.prefix(), base).map_err(refused)?;
        // Before its trust is settled, which covers a copied file too.
        let included = match &self.closed {
            Some(closed) => self.include(source, &created.path, &|file| closed.has(file)),
            None => Included::default(),
        };
        match self.settle_trust(source, &created.path) {
            Ok(why) => {
                let untrusted = why.map(|why| {
                    Warning::new(
                        format!(
                            "the worktree {} is not trusted: {why}",
                            created.path.display()
                        ),
                        format!(
                            "run servo trust grant in {} to trust it as it is",
                            created.path.display()
                        ),
                    )
                });
                let problems = included.problems.iter();
                let problems = problems.map(|problem| Warning::new(problem, UNCOPIED));
                Ok(Made {
                    created,
                    warnings: untrusted.into_iter().chain(problems).collect(),
                    included,
                    based: base.is_some(),
                })
            }
            Err(fail) => {
                self.discard(source, &created);
                Err(fail)
            }
        }
    }

    /// Settle the trust of the new worktree of `source`'s repository at `path`, and
    /// say why it is not trusted when the person would expect it to be. A failure is
    /// said as if the caller removes the worktree, which it has to.
    pub(crate) fn settle_trust(&self, source: &Path, path: &Path) -> Result<Option<String>, Fail> {
        ProjectContent::resolve(path)
            .and_then(|target| {
                if let Some(run) = &self.run_trust {
                    // Nothing is written for a run that trusts for itself, also not to
                    // take back what an earlier worktree here was granted.
                    return Ok(match self.standing(&target)? {
                        Standing::Untrusted(why) => Some(why.unwrap_or_else(|| {
                            format!("its trust files are not all those of {}", run.root())
                        })),
                        _ => None,
                    });
                }
                // A grant an earlier worktree at this path left is dropped, not kept.
                self.trust.revoke(target.root())?;
                let standing = self.trust.standing(&target)?;
                let Standing::Untrusted(why) = standing else {
                    return Ok(None);
                };
                // Inheritance covers a worktree of a trusted main checkout without a
                // grant. A source granted for itself does not reach it, and only that
                // grant is copied: read now, since it may have been revoked while git
                // ran, and never an inherited decision, which would outlive a revoke
                // of the checkout it came from.
                let source = ProjectContent::resolve(source)?;
                if target.is_covered_by(&source)
                    && self.trust.standing(&source)? == Standing::Granted
                {
                    self.trust.grant(&target)?;
                    return Ok(None);
                }
                Ok(why)
            })
            .map_err(|error| {
                Fail::new(
                    format!(
                        "the worktree at {} could not be trusted, so it was removed: {}",
                        path.display(),
                        error.problem()
                    ),
                    error.hint(),
                )
            })
    }

    /// The project `source` is in, and where it stands with the trust store.
    pub(crate) fn source_standing(
        &self,
        source: &Path,
    ) -> Result<(ProjectContent, Standing), Fail> {
        let content = ProjectContent::resolve(source).map_err(trust_fail)?;
        let standing = self.standing(&content).map_err(trust_fail)?;
        Ok((content, standing))
    }

    /// Where `content` stands in this run.
    fn standing(&self, content: &ProjectContent) -> Result<Standing, TrustError> {
        Ok(match self.trust.standing(content)? {
            Standing::Untrusted(_)
                if self
                    .run_trust
                    .as_ref()
                    .is_some_and(|run| run.covers(content)) =>
            {
                Standing::ForThisRun
            }
            standing => standing,
        })
    }

    /// Forget the trust of a worktree that is gone. A decision that cannot be taken
    /// back covers only the content it was made for.
    pub(crate) fn forget_trust(&self, root: &ProjectRoot) {
        if self.run_trust.is_some() {
            return;
        }
        let _ = self.trust.revoke(root);
    }

    /// Remove a worktree [`git::add`] just created and its branch, on a
    /// best-effort basis: this runs only to undo a step that failed after the
    /// checkout existed, and a second failure here must not hide the first
    /// one, so every error here is dropped.
    ///
    /// Also revokes the trust entry `create` wrote for it: left in place, a
    /// different checkout made at the same path later, by hand, would inherit
    /// a grant nobody meant for it.
    pub(crate) fn discard(&self, source: &Path, created: &git::Created) {
        // Resolved while the checkout is still there, as `remove` does: a
        // directory that is gone has no trust identity to revoke.
        let trust_root = ProjectRoot::resolve(&created.path).ok();
        if git::remove(source, &created.path, false).is_ok() {
            let _ = git::delete_branch(source, &created.branch);
            if let Some(root) = trust_root {
                self.forget_trust(&root);
            }
        }
    }

    /// The resolved root when the plugin is enabled and its root is known,
    /// for hooks that report it alongside the operation they guard.
    pub(crate) fn resolved_root(&self) -> Option<PathBuf> {
        self.root().ok()
    }

    /// Whether `path` is where these settings have Servo create worktrees.
    pub(crate) fn manages(&self, path: &Path) -> bool {
        let canonical = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.root()
            .is_ok_and(|root| canonical(path).starts_with(canonical(&root)))
    }

    /// The directory worktrees are created under.
    pub(crate) fn root(&self) -> Result<PathBuf, Fail> {
        let settings = self.settings.as_ref().ok_or_else(disabled)?;
        settings
            .root_dir(self.home.as_deref(), &self.servo_home)
            .map_err(|error| Fail::new(plain(error), "fix worktree.root in the config"))
    }
}

/// The refusal for asking a disabled plugin for a worktree.
fn disabled() -> Fail {
    Fail::new(
        "the worktree plugin is disabled, so no worktree can be created",
        crate::app::enable_hint(servo_agent_plugin_worktree::ID),
    )
}

/// The files `git status --porcelain` named, at most [`NAMED_FILES`] of them so a
/// long list does not bury the problem.
fn named_files(lines: &[String]) -> String {
    let mut named: Vec<String> = lines
        .iter()
        .take(NAMED_FILES)
        // A porcelain line is two status columns and a space before the path.
        .map(|line| line.get(3..).unwrap_or(line).to_string())
        .collect();
    if lines.len() > NAMED_FILES {
        named.push(format!("and {} more", lines.len() - NAMED_FILES));
    }
    named.join(", ")
}

fn trust_fail(error: TrustError) -> Fail {
    Fail::new(error.problem(), error.hint())
}

/// A git refusal as the command line prints it.
pub(crate) fn refused(refusal: git::Refusal) -> Fail {
    let hint = refusal
        .hint
        .unwrap_or_else(|| "check the repository with git worktree list".to_owned());
    Fail::new(refusal.problem, hint)
}

/// A plugin error's message without the kind the SDK prefixes it with.
fn plain(error: servo_agent_plugin_sdk::Error) -> String {
    match error {
        servo_agent_plugin_sdk::Error::Invalid(message)
        | servo_agent_plugin_sdk::Error::Other(message) => message,
        other => other.to_string(),
    }
}

#[cfg(test)]
pub(crate) mod testing {
    //! Real repositories in temporary directories, with git told to ignore the
    //! machine's own configuration so a test reads the same everywhere.

    use std::fs;
    use std::path::Path;
    use std::process::Command;

    /// Run git in `dir` with a configuration of its own, panicking on failure.
    pub(crate) fn git_in(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            // A commit starts upkeep that goes on by itself, with a lock file among the objects.
            .args(["-c", "maintenance.auto=false"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Servo Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Servo Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .expect("git runs");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// Write `file` in `dir` and commit it.
    pub(crate) fn commit(dir: &Path, file: &str, contents: &str) {
        fs::write(dir.join(file), contents).expect("write");
        git_in(dir, &["add", file]);
        git_in(dir, &["commit", "--quiet", "-m", file]);
    }

    /// A repository at `dir` on `main`, with one commit unless `empty`.
    pub(crate) fn repository(dir: &Path, empty: bool) {
        fs::create_dir_all(dir).expect("repo dir");
        git_in(dir, &["init", "--quiet", "--initial-branch=main"]);
        if !empty {
            commit(dir, "README", "hello\n");
        }
    }
}

#[cfg(test)]
mod tests;
