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
    PluginSettings, ProjectContent, ProjectRoot, TRUST_FILE, TrustError, TrustStore,
};
use servo_agent_plugin_worktree::git;
use servo_agent_plugin_worktree::{ID, Settings};
use servo_agent_sdk::{PluginConfig, SessionId, WorktreeChoice, WorktreeRemoved};

use crate::app;
use crate::args::{Access, Fail};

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
                format!("the worktree `{}` is not a UTF-8 path", path.display()),
                "set `worktree.root` to a path whose name is valid UTF-8",
            )
        })
    }

    /// What the person is told: where the worktree is, on which branch, and what
    /// it was branched from.
    pub(crate) fn lines(&self) -> Vec<String> {
        let created = &self.created;
        let mut lines = vec![format!(
            "Working in worktree `{}` on branch `{}`, from `{}` at `{}`",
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
                    .map_err(|error| Fail::new(plain(error), "fix the `worktree` entry"))?;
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
        let listed = "run `/worktree ls` to see the worktrees";
        let path = fs::canonicalize(path).map_err(|error| {
            Fail::new(
                format!("`{}` cannot be read: {error}", path.display()),
                listed,
            )
        })?;
        let root = self.root()?;
        let root = fs::canonicalize(&root).unwrap_or(root);
        if !path.starts_with(&root) {
            return Err(Fail::new(
                format!(
                    "`{}` is not under the worktree root `{}`, so Servo did not create it",
                    path.display(),
                    root.display()
                ),
                "remove it with `git worktree remove` if it should go",
            ));
        }
        let checkout = git::Checkout::detect(&path)
            .filter(|checkout| checkout.root == path)
            .ok_or_else(|| Fail::new(format!("`{}` is not a worktree", path.display()), listed))?;
        if !checkout.is_linked() {
            return Err(Fail::new(
                format!(
                    "`{}` is a repository's main checkout, which is never removed",
                    path.display()
                ),
                listed,
            ));
        }
        let main = checkout.main().ok_or_else(|| {
            Fail::new(
                format!(
                    "`{}` has no main checkout Servo can find (a bare repository, or an \
                     unusual git directory layout), so it cannot be removed this way",
                    path.display()
                ),
                "remove it with `git worktree remove` from another worktree of the same repository",
            )
        })?;
        if let Some((id, pid)) = holder(&path)? {
            return Err(Fail::new(
                format!("session {id} (process {pid}) works in `{}`", path.display()),
                "close that session first; to remove this session's own worktree, \
                 switch away with `/new`",
            ));
        }
        let dirty = git::dirty_files(&path, true).map_err(refused)?;
        if !dirty.is_empty() {
            return Err(Fail::new(
                format!(
                    "`{}` has changes git would lose: {}",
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
            Some(branch) => Some(format!("`{branch}` is not a branch Servo created")),
            None => None,
        };
        self.trust.revoke(&trust_root).map_err(|error| {
            Fail::new(
                format!(
                    "`{}` was removed, but its trust could not be revoked: {}",
                    path.display(),
                    error.problem()
                ),
                error.hint(),
            )
        })?;
        Ok(WorktreeRemoved {
            branch_deleted: branch.is_some() && kept_because.is_none(),
            path,
            branch,
            kept_because,
        })
    }

    /// Where a fresh `servo run` works, given its flags and who started it.
    pub(crate) fn for_run(
        &self,
        choice: &WorktreeChoice,
        access: Access,
        source: &Path,
    ) -> Result<Placement, Fail> {
        match choice {
            WorktreeChoice::Off => Ok(Placement::Kept(None)),
            WorktreeChoice::New(name) => self.create(source, name.as_deref()).map(Placement::Made),
            // A checkout is host-side work the sandbox refuses, so a run a bash
            // tool started ignores the setting, as it is refused the flag.
            WorktreeChoice::Auto if access == Access::AgentBash => Ok(Placement::Kept(None)),
            WorktreeChoice::Auto => self.place(source),
        }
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
                    "`{}` is not in a git checkout, {in_place}",
                    source.display()
                ))));
            }
            // A worktree of a worktree would branch from a branch the person may
            // never have meant to share, and nest checkouts they did not ask for.
            Some(checkout) if checkout.is_linked() => {
                return Ok(Placement::Kept(Some(format!(
                    "`{}` is already a worktree, {in_place}",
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
        let source_content = ProjectContent::resolve(source).map_err(trust_fail)?;
        let trusted = self.trust.status(&source_content).map_err(trust_fail)?;
        // The plugin is known enabled here: `self.root()` above already refused
        // a disabled one, so the settings this falls back from are never read.
        let prefix = self
            .settings
            .as_ref()
            .map_or("", |settings| settings.default_prefix.as_str());
        let created = git::add(source, &root, name, prefix).map_err(refused)?;
        // Written either way, so a grant an earlier worktree at this path left in
        // the store is replaced rather than inherited.
        let set = ProjectContent::resolve(&created.path).and_then(|target| {
            if trusted && target.digest() == source_content.digest() {
                self.trust.grant(&target)
            } else {
                self.trust.revoke(target.root())
            }
        });
        if let Err(error) = set {
            self.discard(source, &created);
            return Err(Fail::new(
                format!(
                    "the worktree at `{}` could not be trusted, so it was removed: {}",
                    created.path.display(),
                    error.problem()
                ),
                error.hint(),
            ));
        }
        Ok(Made { created })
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

    /// The directory worktrees are created under.
    fn root(&self) -> Result<PathBuf, Fail> {
        let settings = self.settings.as_ref().ok_or_else(disabled)?;
        settings
            .root_dir(self.home.as_deref(), &self.servo_home)
            .map_err(|error| Fail::new(plain(error), "fix `worktree.root` in the config"))
    }
}

/// The refusal for asking a disabled plugin for a worktree.
fn disabled() -> Fail {
    Fail::new(
        "the `worktree` plugin is disabled, so no worktree can be created",
        "run `servo plugin enable worktree`",
    )
}

/// The files `git status --porcelain` named, at most [`NAMED_FILES`] of them so a
/// long list does not bury the problem.
fn named_files(lines: &[String]) -> String {
    let mut named: Vec<String> = lines
        .iter()
        .take(NAMED_FILES)
        // A porcelain line is two status columns and a space before the path.
        .map(|line| format!("`{}`", line.get(3..).unwrap_or(line)))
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
fn refused(refusal: git::Refusal) -> Fail {
    let hint = refusal
        .hint
        .unwrap_or_else(|| "check the repository with `git worktree list`".to_owned());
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
mod tests {
    use super::testing::{commit, git_in, repository};
    use super::*;

    /// A temporary directory holding a repository `proj` on `main`, with one
    /// commit unless `empty`, and the places worktrees and trust go.
    struct Fixture {
        _temp: tempfile::TempDir,
        base: PathBuf,
        repo: PathBuf,
        trust: TrustStore,
    }

    impl Fixture {
        fn new(empty: bool) -> Self {
            let temp = tempfile::tempdir().expect("temp");
            let base = fs::canonicalize(temp.path()).expect("canonical");
            let repo = base.join("proj");
            repository(&repo, empty);
            let trust = TrustStore::at(base.join("home/trust.json"));
            Self {
                _temp: temp,
                base,
                repo,
                trust,
            }
        }

        fn root(&self) -> PathBuf {
            self.base.join("trees")
        }

        /// The plugin enabled, worktrees under [`Self::root`], `auto` as given.
        fn worktrees(&self, auto: bool) -> Worktrees {
            Worktrees {
                settings: Some(Settings {
                    root: Some(self.root().to_string_lossy().into_owned()),
                    auto,
                    ..Settings::default()
                }),
                home: Some(self.base.clone()),
                servo_home: self.base.join("home"),
                trust: self.trust.clone(),
            }
        }

        fn trusted(&self, dir: &Path) -> bool {
            self.trust
                .status(&ProjectContent::resolve(dir).expect("content"))
                .expect("status")
        }
    }

    #[test]
    fn a_worktree_is_created_under_the_root_on_a_branch_of_its_own() {
        let fixture = Fixture::new(false);
        let made = fixture
            .worktrees(false)
            .create(&fixture.repo, Some("fix"))
            .expect("created");
        let path = fixture.root().join("proj/fix");
        assert_eq!(made.created.path, path);
        assert_eq!(made.created.branch, "servo/fix");
        assert_eq!(git::branch_at(&path).as_deref(), Some("servo/fix"));
        let lines = made.lines();
        assert_eq!(lines.len(), 1, "{lines:?}");
        for named in [path.to_string_lossy().as_ref(), "servo/fix", "main"] {
            assert!(lines[0].contains(named), "{named}: {lines:?}");
        }
        assert!(lines[0].contains(&made.created.base), "{lines:?}");
    }

    /// The person already decided to trust the project, so a checkout Servo made
    /// of it on their behalf is not asked about again.
    #[test]
    fn a_worktree_of_a_trusted_project_is_trusted() {
        let fixture = Fixture::new(false);
        fixture
            .trust
            .grant(&ProjectContent::resolve(&fixture.repo).expect("content"))
            .expect("grant");
        let made = fixture
            .worktrees(false)
            .create(&fixture.repo, Some("fix"))
            .expect("created");
        assert!(fixture.trusted(&made.created.path));
    }

    /// Only identical project content inherits trust: an untracked config in the
    /// source is absent from the fresh checkout, so the target stays untrusted.
    #[test]
    fn a_worktree_with_different_project_content_does_not_inherit_trust() {
        let fixture = Fixture::new(false);
        fs::write(fixture.repo.join(".servo.json"), r#"{"secrets": {}}"#).expect("config");
        fixture
            .trust
            .grant(&ProjectContent::resolve(&fixture.repo).expect("content"))
            .expect("grant");
        let made = fixture
            .worktrees(false)
            .create(&fixture.repo, Some("fix"))
            .expect("created");
        assert!(fixture.trusted(&fixture.repo));
        assert!(!fixture.trusted(&made.created.path));
    }

    /// A grant an earlier worktree at the same path left behind is not inherited
    /// by a worktree of a project the person never trusted.
    #[test]
    fn a_worktree_of_an_untrusted_project_replaces_a_stale_grant() {
        let fixture = Fixture::new(false);
        let path = fixture.root().join("proj/fix");
        fs::create_dir_all(&path).expect("an earlier checkout");
        fixture
            .trust
            .grant(&ProjectContent::resolve(&path).expect("content"))
            .expect("grant");
        fs::remove_dir_all(&path).expect("removed outside servo");

        let made = fixture
            .worktrees(false)
            .create(&fixture.repo, Some("fix"))
            .expect("created");
        assert!(!fixture.trusted(&made.created.path));
        assert!(!fixture.trusted(&fixture.repo));
    }

    /// A trust write that fails after `git worktree add` succeeded discards the
    /// worktree and its branch rather than leaving an orphaned checkout for the
    /// next attempt to find and multiply beside.
    #[test]
    fn a_trust_failure_after_the_checkout_exists_discards_it() {
        use std::os::unix::fs::PermissionsExt;

        let fixture = Fixture::new(false);
        // The directory exists and has no store yet, so reading it (the status
        // check `create` makes first) succeeds with "untrusted"; read-only
        // permissions only fail the write a grant or revoke makes after.
        let blocked = fixture.base.join("blocked-home");
        fs::create_dir_all(&blocked).expect("a directory");
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o500))
            .expect("read-only");
        let worktrees = Worktrees {
            trust: TrustStore::at(blocked.join("trust.json")),
            ..fixture.worktrees(false)
        };

        let fail = worktrees
            .create(&fixture.repo, Some("fix"))
            .expect_err("the trust write fails");
        assert!(fail.to_string().contains("could not be trusted"), "{fail}");
        let path = fixture.root().join("proj/fix");
        assert!(!path.exists(), "the worktree was discarded: {fail}");
        assert!(
            git_in(&fixture.repo, &["branch", "--list", "servo/fix"]).is_empty(),
            "its branch went with it"
        );

        // A retry with a different trust store succeeds from a clean slate,
        // reusing the name the discarded attempt could not keep.
        let made = fixture
            .worktrees(false)
            .create(&fixture.repo, Some("fix"))
            .expect("a clean retry");
        assert_eq!(made.created.path, path);

        // Writable again, so the temp directory can clean itself up.
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o700))
            .expect("restore permissions");
    }

    /// What [`discard`] is for: cleaning up a worktree and its branch when a
    /// later step fails, so a retry does not find it still there.
    #[test]
    fn discard_removes_a_clean_worktree_and_its_branch() {
        let fixture = Fixture::new(false);
        let worktrees = fixture.worktrees(false);
        let made = worktrees
            .create(&fixture.repo, Some("fix"))
            .expect("created");
        worktrees.discard(&fixture.repo, &made.created);
        assert!(!made.created.path.exists());
        assert!(
            git_in(&fixture.repo, &["branch", "--list", "servo/fix"]).is_empty(),
            "the branch went with the worktree"
        );
    }

    /// `discard` also revokes the trust it copied, so a different checkout made
    /// at the same path later, by hand, does not inherit a grant nobody meant
    /// for it.
    #[test]
    fn discard_revokes_the_trust_create_copied() {
        let fixture = Fixture::new(false);
        fixture
            .trust
            .grant(&ProjectContent::resolve(&fixture.repo).expect("content"))
            .expect("grant");
        let worktrees = fixture.worktrees(false);
        let made = worktrees
            .create(&fixture.repo, Some("fix"))
            .expect("created");
        assert!(fixture.trusted(&made.created.path));
        worktrees.discard(&fixture.repo, &made.created);
        let stored: Vec<PathBuf> = fixture
            .trust
            .roots()
            .expect("roots")
            .iter()
            .map(|root| root.as_path().to_path_buf())
            .collect();
        assert_eq!(
            stored,
            vec![fixture.repo.clone()],
            "only the source stays trusted; the discarded worktree's entry is gone"
        );
    }

    /// `discard` is the cleanup `git::remove` runs underneath, which never forces
    /// a removal: a worktree a later step dirtied is left alone, branch included,
    /// rather than losing whatever is in it.
    #[test]
    fn discard_never_forces_a_dirty_worktree_or_touches_its_branch() {
        let fixture = Fixture::new(false);
        let worktrees = fixture.worktrees(false);
        let made = worktrees
            .create(&fixture.repo, Some("fix"))
            .expect("created");
        fs::write(made.created.path.join("scratch"), "x").expect("a dirty file");
        worktrees.discard(&fixture.repo, &made.created);
        assert!(
            made.created.path.exists(),
            "a dirty worktree is not force-removed"
        );
        assert!(
            !git_in(&fixture.repo, &["branch", "--list", "servo/fix"]).is_empty(),
            "its branch is kept since the worktree was not"
        );
    }

    /// A disabled plugin never creates a checkout, and the refusal says which
    /// plugin and how to turn it back on.
    #[test]
    fn a_disabled_plugin_refuses_to_create_and_names_itself() {
        let fixture = Fixture::new(false);
        let worktrees = Worktrees {
            settings: None,
            ..fixture.worktrees(true)
        };
        let fail = worktrees
            .create(&fixture.repo, Some("fix"))
            .expect_err("disabled");
        assert!(fail.to_string().contains("`worktree` plugin"), "{fail}");
        assert!(
            fail.message().contains("servo plugin enable worktree"),
            "{}",
            fail.message()
        );
        assert!(!fixture.root().exists(), "nothing was created");
    }

    /// git's own reason reaches the person as the problem, with its hint, and no
    /// trust entry is written for a checkout that was never made.
    #[test]
    fn a_directory_outside_any_repository_is_refused_with_the_reason() {
        let fixture = Fixture::new(false);
        let outside = fixture.base.join("plain");
        fs::create_dir_all(&outside).expect("dir");
        let fail = fixture
            .worktrees(false)
            .create(&outside, Some("fix"))
            .expect_err("not a checkout");
        assert!(
            fail.to_string().contains("is not in a git checkout"),
            "{fail}"
        );
        assert!(
            fail.message().contains("without a worktree"),
            "{}",
            fail.message()
        );
        assert!(fixture.trust.roots().expect("roots").is_empty());
    }

    /// A name whose path or branch is already taken is refused rather than
    /// reused: the checkout there belongs to someone else.
    #[test]
    fn a_taken_name_is_refused() {
        let fixture = Fixture::new(false);
        let worktrees = fixture.worktrees(false);
        worktrees.create(&fixture.repo, Some("fix")).expect("first");
        let fail = worktrees
            .create(&fixture.repo, Some("fix"))
            .expect_err("taken");
        assert!(fail.to_string().contains("already exists"), "{fail}");
    }

    /// Changes that were never committed do not travel into the new checkout,
    /// and the person is told they stayed behind.
    #[test]
    fn uncommitted_changes_left_behind_are_a_second_line() {
        let fixture = Fixture::new(false);
        fs::write(fixture.repo.join("README"), "changed\n").expect("edit");
        let made = fixture
            .worktrees(false)
            .create(&fixture.repo, None)
            .expect("created");
        let lines = made.lines();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[1].contains("Uncommitted changes"), "{lines:?}");
        assert_eq!(
            fs::read_to_string(made.created.path.join("README")).expect("read"),
            "hello\n",
            "the worktree starts from the commit"
        );
    }

    fn settings(entry: serde_json::Value) -> PluginSettings {
        let serde_json::Value::Object(entry) = entry else {
            panic!("an entry is an object");
        };
        PluginSettings::from([("worktree".to_owned(), entry)])
    }

    fn env(home: &Path) -> BTreeMap<String, String> {
        BTreeMap::from([("HOME".to_owned(), home.to_string_lossy().into_owned())])
    }

    /// The entry is read the way the plugin reads it: the keys the host owns are
    /// not the plugin's, and an entry that sets none of its own means the
    /// default root under Servo's home with `auto` off.
    #[test]
    fn settings_are_read_from_the_entry_without_the_host_keys() {
        let home = Path::new("/home/me");
        let read = Worktrees::read(
            &settings(serde_json::json!({"disabled": false, "hook_timeout_s": 5, "auto": true})),
            true,
            &env(home),
            Some(PathBuf::from("/state")),
        )
        .expect("read");
        assert!(read.auto());
        assert_eq!(
            read.root().expect("root"),
            PathBuf::from("/state/worktrees")
        );

        let defaults = Worktrees::read(
            &PluginSettings::new(),
            true,
            &env(home),
            Some(PathBuf::from("/state")),
        )
        .expect("read");
        assert!(!defaults.auto());

        let tilde = Worktrees::read(
            &settings(serde_json::json!({"root": "~/trees"})),
            true,
            &env(home),
            Some(PathBuf::from("/state")),
        )
        .expect("read");
        assert_eq!(tilde.root().expect("root"), PathBuf::from("/home/me/trees"));
    }

    /// A relative root is refused naming the key, so the person knows which line
    /// of the config to fix.
    #[test]
    fn a_relative_root_is_refused_naming_the_key() {
        let fail = Worktrees::read(
            &settings(serde_json::json!({"root": "trees"})),
            true,
            &env(Path::new("/home/me")),
            Some(PathBuf::from("/state")),
        )
        .expect_err("relative");
        assert!(fail.to_string().contains("worktree.root"), "{fail}");
    }

    /// A disabled plugin's entry is not read at all, so a setting it would refuse
    /// cannot fail a run that never uses it; the setting has no effect either.
    #[test]
    fn a_disabled_plugin_is_not_read_and_turns_auto_off() {
        let read = Worktrees::read(
            &settings(serde_json::json!({"disabled": true, "auto": true, "root": "trees"})),
            false,
            &env(Path::new("/home/me")),
            Some(PathBuf::from("/state")),
        )
        .expect("a disabled entry is not validated");
        assert!(!read.auto());
        assert!(read.root().is_err());
    }

    /// Without a home there is nowhere to keep sessions either, so this is said
    /// once, the way the store says it.
    #[test]
    fn no_servo_home_is_refused() {
        let fail = Worktrees::read(
            &PluginSettings::new(),
            true,
            &env(Path::new("/home/me")),
            None,
        )
        .expect_err("no home");
        assert!(fail.message().contains("SERVO_HOME"), "{}", fail.message());
    }

    /// A prepared session's config is read for its settings, and its plugin set
    /// says whether the plugin is on.
    #[test]
    fn a_prepared_session_is_read_with_its_plugin_set() {
        let dir = tempfile::tempdir().expect("temp");
        let mut prepared = crate::assemble::tests::prepared(dir.path());
        let read = Worktrees::of(&prepared).expect("read");
        assert!(!read.auto());
        assert_eq!(
            read.root().expect("root"),
            dir.path().join("home/worktrees")
        );

        prepared.plugins = servo_agent_core::PluginSet::load(
            &crate::plugins::builtins(),
            &settings(serde_json::json!({"disabled": true})),
            crate::plugins::REQUIRED,
            "servo",
        )
        .expect("the build loads");
        let off = Worktrees::of(&prepared).expect("read");
        assert!(off.root().is_err(), "a disabled plugin makes no worktree");
    }

    fn kept(placement: Placement) -> Option<String> {
        match placement {
            Placement::Kept(note) => note,
            Placement::Made(made) => panic!("expected the session kept, got {made:?}"),
        }
    }

    fn made(placement: Placement) -> Made {
        match placement {
            Placement::Made(made) => made,
            Placement::Kept(note) => panic!("expected a worktree, got kept: {note:?}"),
        }
    }

    /// `--worktree=NAME` makes that worktree; with no flag, `worktree.auto`
    /// decides for a person's run.
    #[test]
    fn a_run_gets_the_worktree_its_flag_or_the_setting_asks_for() {
        let fixture = Fixture::new(false);
        let named = made(
            fixture
                .worktrees(false)
                .for_run(
                    &WorktreeChoice::New(Some("fix".to_owned())),
                    Access::Human,
                    &fixture.repo,
                )
                .expect("placed"),
        );
        assert_eq!(named.created.path, fixture.root().join("proj/fix"));

        let automatic = made(
            fixture
                .worktrees(true)
                .for_run(&WorktreeChoice::Auto, Access::Human, &fixture.repo)
                .expect("placed"),
        );
        assert_ne!(automatic.created.path, named.created.path);
    }

    /// `--no-worktree` runs in place whatever the setting says, and so does a run
    /// a bash tool started: the checkout would be made outside its sandbox.
    #[test]
    fn a_run_stays_in_place_with_no_worktree_or_from_a_bash_tool() {
        let fixture = Fixture::new(false);
        let worktrees = fixture.worktrees(true);
        assert_eq!(
            kept(
                worktrees
                    .for_run(&WorktreeChoice::Off, Access::Human, &fixture.repo)
                    .expect("placed")
            ),
            None
        );
        assert_eq!(
            kept(
                worktrees
                    .for_run(&WorktreeChoice::Auto, Access::AgentBash, &fixture.repo)
                    .expect("placed")
            ),
            None
        );
        assert!(!fixture.root().exists(), "nothing was created");
    }

    /// A refusal of the flag is the run's failure, not a quiet run in place.
    #[test]
    fn a_run_whose_worktree_is_refused_fails() {
        let fixture = Fixture::new(true);
        let fail = fixture
            .worktrees(false)
            .for_run(&WorktreeChoice::New(None), Access::Human, &fixture.repo)
            .expect_err("no commit");
        assert!(fail.to_string().contains(NO_COMMIT), "{fail}");
    }

    /// Nobody works in the worktree.
    fn unheld(_: &Path) -> Result<Option<(SessionId, u32)>, Fail> {
        Ok(None)
    }

    /// A trusted project's worktree with nothing on its branch: removing it
    /// takes the checkout, the merged branch, and the trust grant with it.
    #[test]
    fn a_clean_worktree_is_removed_with_its_merged_branch_and_its_trust() {
        let fixture = Fixture::new(false);
        fixture
            .trust
            .grant(&ProjectContent::resolve(&fixture.repo).expect("content"))
            .expect("grant");
        let worktrees = fixture.worktrees(false);
        let path = worktrees
            .create(&fixture.repo, Some("fix"))
            .expect("created")
            .created
            .path;
        assert!(fixture.trusted(&path));

        let removed = worktrees.remove(&path, unheld).expect("removed");
        assert_eq!(
            removed,
            WorktreeRemoved {
                path: path.clone(),
                branch: Some("servo/fix".to_owned()),
                branch_deleted: true,
                kept_because: None,
            }
        );
        assert!(!path.exists());
        assert!(
            !git_in(&fixture.repo, &["branch", "--list", "servo/fix"]).contains("servo/fix"),
            "the merged branch is gone"
        );
        let stored: Vec<PathBuf> = fixture
            .trust
            .roots()
            .expect("roots")
            .iter()
            .map(|root| root.as_path().to_path_buf())
            .collect();
        assert_eq!(
            stored,
            vec![fixture.repo.clone()],
            "only the source stays trusted"
        );
    }

    /// `git branch -d` refuses a branch with commits nothing else reaches, so the
    /// branch is kept and git's reason is handed back.
    #[test]
    fn an_unmerged_branch_is_kept_and_the_reason_named() {
        let fixture = Fixture::new(false);
        let worktrees = fixture.worktrees(false);
        let path = worktrees
            .create(&fixture.repo, Some("fix"))
            .expect("created")
            .created
            .path;
        commit(&path, "WORK", "work\n");

        let removed = worktrees.remove(&path, unheld).expect("removed");
        assert!(!path.exists());
        assert!(!removed.branch_deleted);
        let why = removed.kept_because.expect("a reason");
        assert!(why.contains("servo/fix"), "{why}");
        assert!(
            git_in(&fixture.repo, &["branch", "--list", "servo/fix"]).contains("servo/fix"),
            "the commit is still reachable"
        );
    }

    /// A branch the person switched the worktree to is theirs, not Servo's.
    #[test]
    fn a_branch_servo_did_not_create_is_kept() {
        let fixture = Fixture::new(false);
        let worktrees = fixture.worktrees(false);
        let path = worktrees
            .create(&fixture.repo, Some("fix"))
            .expect("created")
            .created
            .path;
        git_in(&path, &["switch", "--quiet", "-c", "feature"]);

        let removed = worktrees.remove(&path, unheld).expect("removed");
        assert_eq!(removed.branch.as_deref(), Some("feature"));
        assert!(!removed.branch_deleted);
        assert!(removed.kept_because.is_some());
        assert!(git_in(&fixture.repo, &["branch", "--list", "feature"]).contains("feature"));
    }

    /// Only what Servo created is Servo's to remove: a worktree elsewhere, a
    /// main checkout under the root, and a path that is not there are refused
    /// and left as they are.
    #[test]
    fn a_worktree_servo_did_not_create_is_refused() {
        let fixture = Fixture::new(false);
        let elsewhere = fixture.base.join("elsewhere");
        git_in(
            &fixture.repo,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "other",
                &elsewhere.to_string_lossy(),
            ],
        );
        let fail = fixture
            .worktrees(false)
            .remove(&elsewhere, unheld)
            .expect_err("outside the root");
        assert!(
            fail.to_string().contains("not under the worktree root"),
            "{fail}"
        );
        assert!(elsewhere.exists());

        let everything = Worktrees {
            settings: Some(Settings {
                root: Some(fixture.base.to_string_lossy().into_owned()),
                auto: false,
                ..Settings::default()
            }),
            ..fixture.worktrees(false)
        };
        let fail = everything
            .remove(&fixture.repo, unheld)
            .expect_err("a main checkout");
        assert!(fail.to_string().contains("main checkout"), "{fail}");
        assert!(fixture.repo.join("README").exists());

        let fail = fixture
            .worktrees(false)
            .remove(&fixture.root().join("proj/gone"), unheld)
            .expect_err("not there");
        assert!(fail.to_string().contains("proj/gone"), "{fail}");
    }

    /// A worktree a live session works in is refused, naming the session and
    /// its process so the person knows which one to close.
    #[test]
    fn a_worktree_a_session_holds_is_refused() {
        let fixture = Fixture::new(false);
        let worktrees = fixture.worktrees(false);
        let path = worktrees
            .create(&fixture.repo, Some("fix"))
            .expect("created")
            .created
            .path;
        let asked = std::cell::RefCell::new(None);
        let fail = worktrees
            .remove(&path, |held: &Path| {
                *asked.borrow_mut() = Some(held.to_path_buf());
                Ok(Some((SessionId::from("01JHELD".to_owned()), 4242)))
            })
            .expect_err("held");
        assert!(fail.to_string().contains("01JHELD"), "{fail}");
        assert!(fail.to_string().contains("4242"), "{fail}");
        assert_eq!(
            asked.into_inner(),
            Some(path.clone()),
            "asked about the checkout"
        );
        assert!(path.exists());
    }

    /// git would refuse a dirty worktree anyway; the refusal names the files,
    /// at most twenty, so a long list does not bury the problem.
    #[test]
    fn a_dirty_worktree_is_refused_naming_its_files() {
        let fixture = Fixture::new(false);
        let worktrees = fixture.worktrees(false);
        let path = worktrees
            .create(&fixture.repo, Some("fix"))
            .expect("created")
            .created
            .path;
        for index in 0..25 {
            fs::write(path.join(format!("new-{index:02}")), "x").expect("write");
        }
        let fail = worktrees.remove(&path, unheld).expect_err("dirty");
        let text = fail.to_string();
        assert!(text.contains("new-00"), "{text}");
        assert!(text.contains("new-19"), "{text}");
        assert!(!text.contains("new-20"), "{text}");
        assert!(text.contains("5 more"), "{text}");
        assert!(path.exists());
    }

    /// With `auto` on, a session in a main checkout with a commit gets a worktree
    /// of its own, named at random.
    #[test]
    fn auto_moves_a_session_in_a_main_checkout_into_a_new_worktree() {
        let fixture = Fixture::new(false);
        match fixture
            .worktrees(true)
            .place(&fixture.repo)
            .expect("placed")
        {
            Placement::Made(made) => {
                assert!(made.created.path.starts_with(fixture.root().join("proj")));
                assert!(made.created.branch.starts_with("servo/"));
            }
            Placement::Kept(note) => panic!("kept: {note:?}"),
        }
    }

    /// Nobody asked for checkouts, so nothing is made and nothing is said.
    #[test]
    fn auto_off_or_a_disabled_plugin_keeps_the_session_without_a_word() {
        let fixture = Fixture::new(false);
        assert_eq!(
            kept(
                fixture
                    .worktrees(false)
                    .place(&fixture.repo)
                    .expect("placed")
            ),
            None
        );
        let disabled = Worktrees {
            settings: None,
            ..fixture.worktrees(true)
        };
        assert_eq!(kept(disabled.place(&fixture.repo).expect("placed")), None);
        assert!(!fixture.root().exists(), "nothing was created");
    }

    /// The three places a worktree cannot come from run the session in place and
    /// say why, rather than failing a session the person did not ask to move.
    #[test]
    fn auto_runs_in_place_with_a_note_where_no_worktree_can_branch() {
        let fixture = Fixture::new(false);
        let worktrees = fixture.worktrees(true);

        let plain = fixture.base.join("plain");
        fs::create_dir_all(&plain).expect("dir");
        let note = kept(worktrees.place(&plain).expect("placed")).expect("a note");
        assert!(note.contains("not in a git checkout"), "{note}");

        let linked = worktrees
            .create(&fixture.repo, Some("first"))
            .expect("created")
            .created
            .path;
        let note = kept(worktrees.place(&linked).expect("placed")).expect("a note");
        assert!(note.contains("already a worktree"), "{note}");

        let empty = Fixture::new(true);
        let note = kept(empty.worktrees(true).place(&empty.repo).expect("placed")).expect("a note");
        assert!(note.contains("has no commit to branch from"), "{note}");
        assert!(!empty.root().exists(), "nothing was created");
    }

    /// Anything else that stops git is a failure to report, not a reason to
    /// quietly run in the main checkout the person wanted kept clean.
    #[test]
    fn auto_reports_any_other_failure() {
        let fixture = Fixture::new(false);
        fs::write(fixture.root(), "a file where the root should be").expect("block the root");
        let fail = fixture
            .worktrees(true)
            .place(&fixture.repo)
            .expect_err("the root is a file");
        assert!(fail.to_string().contains("could not create"), "{fail}");
    }
}
