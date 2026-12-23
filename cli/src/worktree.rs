//! The one place Servo creates a git worktree for a session, and removes one.
//!
//! `servo run --worktree`, a session created with `WorktreeChoice::New`, and the
//! lazy move before a session's first prompt all come here, so every worktree
//! Servo makes copies its source's trust decision the same way ([ADR-0028]). The
//! git work itself is the `worktree` plugin's library; this module decides when
//! to call it and what the person is told.
//!
//! [ADR-0028]: https://github.com/brandonburrus/servo/blob/main/spec/adr/0028-worktree-plugin.md

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use servo_agent_core::{
    PluginSettings, ProjectContent, ProjectRoot, ProjectTrust, TRUST_FILE, TrustError, TrustStore,
};
use servo_agent_plugin_worktree::git;
use servo_agent_plugin_worktree::{ID, Settings};
use servo_agent_sdk::{PluginConfig, SessionId, WorktreeRemoved};

use crate::app;
use crate::args::Fail;

/// How `git::add` says a repository has nothing to branch from yet.
const NO_COMMIT: &str = "has no commit to branch from";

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
}

/// A worktree [`Worktrees::create`] made.
#[derive(Clone, Debug)]
pub(crate) struct Made {
    pub(crate) created: git::Created,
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
            lines.push(
                "Uncommitted changes stayed in the source checkout; the worktree starts from \
                 the last commit"
                    .to_owned(),
            );
        }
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
        })
    }

    /// Remove a worktree Servo created at `path`, never forced, then its
    /// `servo/` branch when git agrees it is merged, then its trust.
    ///
    /// `holder` names a session working in the worktree, which refuses it.
    pub(crate) fn remove(
        &self,
        path: &Path,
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
                "close that session first; to remove this session's own worktree, \
                 switch away with /new",
            ));
        }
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
        // Resolved while the checkout is still there: the trust identity is the
        // canonical directory, and a directory that is gone has none.
        let trust_root = ProjectRoot::resolve(&path).map_err(trust_fail)?;
        git::remove(&main, &path).map_err(refused)?;
        let branch = checkout.branch().map(str::to_owned);
        let kept_because = match &branch {
            Some(branch) if branch.starts_with(git::BRANCH_PREFIX) => {
                // The worktree is already gone, so a git that will not run now
                // keeps the branch rather than failing a removal that happened.
                git::delete_branch(&main, branch)
                    .unwrap_or_else(|refusal| Some(refusal.to_string()))
            }
            Some(branch) => Some(format!("{branch} is not a branch Servo created")),
            None => None,
        };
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

    /// Whether new sessions get a worktree: the setting is on and the plugin is.
    pub(crate) fn auto(&self) -> bool {
        self.settings.as_ref().is_some_and(|settings| settings.auto)
    }

    /// Create a worktree of `source`'s repository, named `name` or at random, and
    /// give it the source's trust decision.
    ///
    /// A failure to record that decision discards the worktree it would have
    /// applied to rather than leaving an untrusted-or-wrongly-trusted checkout
    /// behind for a retry to find and multiply: `git worktree add` is the one
    /// step this can retry from a clean slate, so nothing of it survives a step
    /// after it failing.
    pub(crate) fn create(&self, source: &Path, name: Option<&str>) -> Result<Made, Fail> {
        let root = self.root()?;
        // Read before anything is created: a trust store that cannot be read
        // fails closed, and it should fail before it leaves a checkout behind.
        let trust = self.source_trust(source)?;
        // The plugin is known enabled here: `self.root()` above already refused
        // a disabled one, so the settings this falls back from are never read.
        let prefix = self
            .settings
            .as_ref()
            .map_or("", |settings| settings.default_prefix.as_str());
        let created = git::add(source, &root, name, prefix).map_err(refused)?;
        if let Err(fail) = self.inherit_trust(&trust, &created.path) {
            self.discard(source, &created);
            return Err(fail);
        }
        Ok(Made { created })
    }

    /// Whether the project `source` is in is trusted, and for which content.
    pub(crate) fn source_trust(&self, source: &Path) -> Result<ProjectTrust, Fail> {
        ProjectTrust::resolve(source, &self.trust).map_err(trust_fail)
    }

    /// Trust the worktree at `path` when its source is trusted for the same content.
    /// A failure is said as if the caller removes the worktree, which it has to.
    pub(crate) fn inherit_trust(&self, source: &ProjectTrust, path: &Path) -> Result<(), Fail> {
        // Written either way, so a grant an earlier worktree at this path left in
        // the store is replaced rather than inherited.
        ProjectContent::resolve(path)
            .and_then(|target| {
                if source.is_trusted() && target.digest() == source.content().digest() {
                    self.trust.grant(&target)
                } else {
                    self.trust.revoke(target.root())
                }
            })
            .map(drop)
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

    /// Forget the trust of a worktree that is gone. A decision that cannot be taken
    /// back covers only the content it was made for.
    pub(crate) fn forget_trust(&self, root: &ProjectRoot) {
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
        if git::remove(source, &created.path).is_ok() {
            let _ = git::delete_branch(source, &created.branch);
            if let Some(root) = trust_root {
                let _ = self.trust.revoke(&root);
            }
        }
    }

    /// The resolved root when the plugin is enabled and its root is known,
    /// for hooks that report it alongside the operation they guard.
    pub(crate) fn resolved_root(&self) -> Option<PathBuf> {
        self.root().ok()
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
fn plain(error: servo_agent_sdk::Error) -> String {
    match error {
        servo_agent_sdk::Error::Invalid(message) | servo_agent_sdk::Error::Other(message) => {
            message
        }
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
