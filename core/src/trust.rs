//! Project trust decisions, stored outside config in a versioned user file.
//!
//! A project's identity is its canonical local root: symlink aliases share a
//! decision, while clones and worktrees remain separate. The only trust state
//! is `$SERVO_HOME/trust.json`; config can never grant trust.

use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};

use nix::fcntl::{Flock, FlockArg};
use serde_json::{Map, Value};

/// The trust store filename under Servo's home directory.
pub const TRUST_FILE: &str = "trust.json";

/// The only trust store format this build reads or writes.
pub const TRUST_VERSION: u64 = 1;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A trust store failure with a user-facing problem and hint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustError {
    problem: String,
    hint: String,
}

impl TrustError {
    pub fn new(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            problem: problem.into(),
            hint: hint.into(),
        }
    }

    pub fn problem(&self) -> &str {
        &self.problem
    }

    pub fn hint(&self) -> &str {
        &self.hint
    }
}

impl fmt::Display for TrustError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Error: {}\nHint: {}", self.problem, self.hint)
    }
}

impl std::error::Error for TrustError {}

/// A canonical, UTF-8 project root used as the trust identity.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProjectRoot(PathBuf);

impl ProjectRoot {
    /// Resolve `cwd` through symlinks and return the nearest ancestor that
    /// contains `.git`, or the canonical directory itself outside a repository.
    pub fn resolve(cwd: &Path) -> Result<Self, TrustError> {
        let canonical = fs::canonicalize(cwd).map_err(|error| {
            TrustError::new(
                format!(
                    "could not resolve the project path `{}`: {error}",
                    cwd.display()
                ),
                "run servo from an existing project directory",
            )
        })?;
        Self::from_canonical(&canonical)
    }

    fn from_canonical(canonical: &Path) -> Result<Self, TrustError> {
        let mut root = canonical;
        for ancestor in canonical.ancestors() {
            if ancestor.join(".git").exists() {
                root = ancestor;
                break;
            }
        }
        let root = root
            .to_str()
            .ok_or_else(|| {
                TrustError::new(
                    format!("the project path `{}` is not valid UTF-8", root.display()),
                    "run servo from a project path whose bytes are valid UTF-8",
                )
            })?
            .to_owned();
        Ok(Self(PathBuf::from(root)))
    }

    pub fn as_path(&self) -> &Path {
        &self.0
    }

    fn from_stored(value: &str) -> Result<Self, TrustError> {
        let path = Path::new(value);
        if !path.is_absolute() {
            return Err(TrustError::new(
                format!("the trust store contains a relative project root `{value}`"),
                format!("remove `{value}` from the trust store or run `servo trust grant` again"),
            ));
        }
        Ok(Self(path.to_path_buf()))
    }
}

impl fmt::Display for ProjectRoot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0.to_string_lossy())
    }
}

/// The on-disk trust store. Reads are lock-free because writes replace the file
/// atomically; mutations take an exclusive lock and rewrite it atomically.
#[derive(Clone, Debug)]
pub struct TrustStore {
    path: PathBuf,
}

impl TrustStore {
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Resolve the store under the environment's `SERVO_HOME`, or
    /// `$HOME/.servo`, with the same fallback rules as config.
    pub fn for_env(env: &std::collections::BTreeMap<String, String>) -> Result<Self, TrustError> {
        let home = env
            .get("SERVO_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                env.get("HOME")
                    .filter(|value| !value.is_empty())
                    .map(|home| PathBuf::from(home).join(".servo"))
            })
            .ok_or_else(|| {
                TrustError::new(
                    "could not locate servo's trust store",
                    "set SERVO_HOME or HOME to a directory for servo's state",
                )
            })?;
        Ok(Self::at(home.join(TRUST_FILE)))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether `root` is trusted. A missing store trusts nothing; a malformed
    /// or unreadable store is an error, so callers fail closed.
    pub fn status(&self, root: &ProjectRoot) -> Result<bool, TrustError> {
        Ok(self.roots()?.binary_search(root).is_ok())
    }

    pub fn roots(&self) -> Result<Vec<ProjectRoot>, TrustError> {
        Ok(self.read_roots()?.into_iter().map(ProjectRoot).collect())
    }

    /// Record trust for `root`. Returns whether the store changed.
    pub fn grant(&self, root: &ProjectRoot) -> Result<bool, TrustError> {
        self.mutate(|roots| roots.insert(root.0.clone()))
    }

    /// Remove trust for `root`. Returns whether the store changed.
    pub fn revoke(&self, root: &ProjectRoot) -> Result<bool, TrustError> {
        self.mutate(|roots| roots.remove(&root.0))
    }

    fn read_roots(&self) -> Result<BTreeSet<PathBuf>, TrustError> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(BTreeSet::new());
            }
            Err(error) => {
                return Err(TrustError::new(
                    format!(
                        "could not read the trust store `{}`: {error}",
                        self.path.display()
                    ),
                    "check that the trust store is a readable file owned by you",
                ));
            }
        };
        parse_store(&text, &self.path)
    }

    fn mutate(
        &self,
        change: impl FnOnce(&mut BTreeSet<PathBuf>) -> bool,
    ) -> Result<bool, TrustError> {
        let parent = self.path.parent().unwrap_or_else(|| Path::new("."));
        create_private_dir(parent).map_err(|error| {
            TrustError::new(
                format!(
                    "could not create the trust store directory `{}`: {error}",
                    parent.display()
                ),
                "check that servo's home directory is writable by you",
            )
        })?;

        let lock_path = parent.join(format!("{TRUST_FILE}.lock"));
        let lock_file = open_private(
            &lock_path,
            OpenOptions::new().read(true).write(true).create(true),
        )
        .map_err(|error| {
            TrustError::new(
                format!(
                    "could not open the trust store lock `{}`: {error}",
                    lock_path.display()
                ),
                "check that servo's home directory is writable by you",
            )
        })?;
        let _lock = Flock::lock(lock_file, FlockArg::LockExclusive).map_err(|(_, error)| {
            TrustError::new(
                format!(
                    "could not lock the trust store `{}`: {error}",
                    self.path.display()
                ),
                "check that servo's home directory is writable by you",
            )
        })?;

        let mut roots = self.read_roots()?;
        if !change(&mut roots) {
            return Ok(false);
        }
        self.write_roots(&roots)?;
        Ok(true)
    }

    fn write_roots(&self, roots: &BTreeSet<PathBuf>) -> Result<(), TrustError> {
        let parent = self.path.parent().unwrap_or_else(|| Path::new("."));
        let display_roots: Vec<&str> = roots
            .iter()
            .map(|path| path.to_str())
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| {
                TrustError::new(
                    "could not serialize the trust store",
                    "remove non-UTF-8 paths from the trust store",
                )
            })?;
        let mut object = Map::new();
        object.insert("version".to_owned(), Value::from(TRUST_VERSION));
        object.insert(
            "trusted_roots".to_owned(),
            Value::Array(
                display_roots
                    .into_iter()
                    .map(|root| Value::String(root.to_owned()))
                    .collect(),
            ),
        );
        let mut text = serde_json::to_string_pretty(&Value::Object(object)).map_err(|error| {
            TrustError::new(
                format!("could not serialize the trust store: {error}"),
                "this is a bug in servo",
            )
        })?;
        text.push('\n');

        let temp_path = parent.join(format!(
            ".{TRUST_FILE}.{}.{}.tmp",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let write_result = (|| -> std::io::Result<()> {
            let mut file = open_new_private(&temp_path)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp_path, &self.path)?;
            Ok(())
        })();
        if let Err(error) = write_result {
            let _ = fs::remove_file(&temp_path);
            return Err(TrustError::new(
                format!(
                    "could not write the trust store `{}`: {error}",
                    self.path.display()
                ),
                "check that servo's home directory is writable by you",
            ));
        }
        Ok(())
    }
}

fn parse_store(text: &str, path: &Path) -> Result<BTreeSet<PathBuf>, TrustError> {
    let invalid = |detail: String| {
        TrustError::new(
            format!("the trust store `{}` is invalid: {detail}", path.display()),
            "fix or remove the trust store; `servo trust grant` makes a valid store",
        )
    };
    let value: Value = serde_json::from_str(text)
        .map_err(|error| invalid(format!("could not parse JSON: {error}")))?;
    let object = value
        .as_object()
        .ok_or_else(|| invalid("the top level is not an object".to_owned()))?;
    if let Some(key) = object
        .keys()
        .find(|key| !matches!(key.as_str(), "version" | "trusted_roots"))
    {
        return Err(invalid(format!("unknown field `{key}`")));
    }
    let version = object
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| invalid("`version` is missing or not a whole number".to_owned()))?;
    if version != TRUST_VERSION {
        return Err(TrustError::new(
            format!(
                "the trust store `{}` uses version {version}, but this build supports version {TRUST_VERSION}",
                path.display()
            ),
            "upgrade servo, or remove the trust store to start over",
        ));
    }
    let entries = object
        .get("trusted_roots")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("`trusted_roots` is missing or not an array".to_owned()))?;
    let mut roots = BTreeSet::new();
    for entry in entries {
        let value = entry
            .as_str()
            .ok_or_else(|| invalid("a trusted root is not a string".to_owned()))?;
        let root = ProjectRoot::from_stored(value)
            .map_err(|error| invalid(format!("{} ({})", error.problem(), error.hint())))?;
        roots.insert(root.0);
    }
    Ok(roots)
}

fn create_private_dir(path: &Path) -> std::io::Result<()> {
    match fs::DirBuilder::new().recursive(true).create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if !fs::metadata(path)?.is_dir() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "the trust store directory path is not a directory",
                ));
            }
        }
        Err(error) => return Err(error),
    }
    #[cfg(unix)]
    {
        let mode = fs::metadata(path)?.permissions().mode();
        if mode & 0o077 != 0 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

fn open_private(path: &Path, options: &mut OpenOptions) -> std::io::Result<fs::File> {
    #[cfg(unix)]
    options.mode(0o600);
    let file = options.open(path)?;
    #[cfg(unix)]
    if fs::metadata(path)?.permissions().mode() & 0o077 != 0 {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

fn open_new_private(path: &Path) -> std::io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    options.open(path)
}

/// Resolved trust for one project root, and the guard future project-scoped
/// registration must pass through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectTrust {
    root: ProjectRoot,
    trusted: bool,
}

impl ProjectTrust {
    pub fn resolve(cwd: &Path, store: &TrustStore) -> Result<Self, TrustError> {
        let root = ProjectRoot::resolve(cwd)?;
        let trusted = store.status(&root)?;
        Ok(Self { root, trusted })
    }

    pub fn new(root: ProjectRoot, trusted: bool) -> Self {
        Self { root, trusted }
    }

    pub fn root(&self) -> &ProjectRoot {
        &self.root
    }

    pub fn is_trusted(&self) -> bool {
        self.trusted
    }

    /// Refuse project-scoped registration unless the project is trusted.
    pub fn authorize_registration(&self, feature: &str) -> Result<(), TrustError> {
        if self.trusted {
            return Ok(());
        }
        Err(TrustError::new(
            format!(
                "{feature} is project-scoped, but `{}` is not trusted",
                self.root
            ),
            format!(
                "run `servo trust grant` in `{}` to trust its project config",
                self.root
            ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        fs::create_dir(dir.path().join(".git")).expect("git dir");
        dir
    }

    fn store(root: &std::path::Path) -> TrustStore {
        TrustStore::at(root.join("home/trust.json"))
    }

    fn canonical(path: &std::path::Path) -> ProjectRoot {
        ProjectRoot::resolve(path).expect("canonical root")
    }

    #[test]
    fn a_subdirectory_resolves_to_the_repository_root() {
        let dir = repo();
        let nested = dir.path().join("a/b");
        fs::create_dir_all(&nested).expect("nested");
        assert_eq!(canonical(&nested), canonical(dir.path()));
    }

    #[test]
    fn a_worktree_git_file_resolves_to_its_root() {
        let dir = tempfile::tempdir().expect("temp dir");
        fs::write(dir.path().join(".git"), "gitdir: elsewhere\n").expect("git file");
        let nested = dir.path().join("src");
        fs::create_dir(&nested).expect("nested");
        assert_eq!(canonical(&nested), canonical(dir.path()));
    }

    #[test]
    fn a_directory_without_git_is_its_own_root() {
        let dir = tempfile::tempdir().expect("temp dir");
        assert_eq!(canonical(dir.path()), canonical(dir.path()));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_alias_shares_the_canonical_root() {
        use std::os::unix::fs::symlink;

        let dir = repo();
        let alias = tempfile::tempdir().expect("alias parent");
        let link = alias.path().join("project");
        symlink(dir.path(), &link).expect("symlink");
        assert_eq!(canonical(&link), canonical(dir.path()));
    }

    #[test]
    fn separate_clones_have_separate_roots() {
        let one = repo();
        let two = repo();
        assert_ne!(canonical(one.path()), canonical(two.path()));
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_path_is_refused() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let bad =
            std::path::PathBuf::from(OsString::from_vec(vec![b'/', b'b', b'a', b'd', b'/', 0xff]));
        let error = ProjectRoot::from_canonical(&bad).expect_err("non-utf8 is refused");
        assert!(error.problem().contains("UTF-8"), "{error}");
    }

    #[test]
    fn a_missing_store_trusts_nothing() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = store(dir.path());
        assert_eq!(store.roots().expect("roots"), Vec::<ProjectRoot>::new());
        assert!(!store.status(&canonical(dir.path())).expect("status"));
    }

    #[test]
    fn grant_status_and_revoke_round_trip() {
        let dir = tempfile::tempdir().expect("temp dir");
        let project = repo();
        let root = canonical(project.path());
        let store = store(dir.path());

        assert!(!store.status(&root).expect("before"));
        assert!(store.grant(&root).expect("grant"));
        assert!(store.status(&root).expect("after"));
        assert!(!store.grant(&root).expect("idempotent grant"));
        assert!(store.revoke(&root).expect("revoke"));
        assert!(!store.status(&root).expect("revoked"));
        assert!(!store.revoke(&root).expect("idempotent revoke"));
    }

    #[test]
    fn the_store_keeps_roots_sorted_and_deduped() {
        let dir = tempfile::tempdir().expect("temp dir");
        let one = repo();
        let two = repo();
        let a = canonical(one.path());
        let b = canonical(two.path());
        let (low, high) = if a < b {
            (a.clone(), b.clone())
        } else {
            (b.clone(), a.clone())
        };
        let store = store(dir.path());
        store.grant(&high).expect("grant high");
        store.grant(&low).expect("grant low");
        store.grant(&high).expect("dedup");

        let text = fs::read_to_string(store.path()).expect("store file");
        let value: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["version"], 1);
        let roots: Vec<&str> = value["trusted_roots"]
            .as_array()
            .expect("array")
            .iter()
            .map(|value| value.as_str().expect("string"))
            .collect();
        let low = low.as_path().to_str().expect("utf8");
        let high = high.as_path().to_str().expect("utf8");
        assert_eq!(roots, vec![low, high]);
    }

    #[cfg(unix)]
    #[test]
    fn the_store_is_user_only() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().expect("temp dir");
        let project = repo();
        let store = store(dir.path());
        store.grant(&canonical(project.path())).expect("grant");

        let file = fs::metadata(store.path())
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(file, 0o600);
        let parent = store.path().parent().expect("parent");
        let dir_mode = fs::metadata(parent).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
    }

    #[test]
    fn malformed_json_fails_closed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = store(dir.path());
        fs::create_dir_all(store.path().parent().expect("parent")).expect("mkdir");
        fs::write(store.path(), "{ not json").expect("write");
        assert!(store.status(&canonical(dir.path())).is_err());
        assert!(store.grant(&canonical(dir.path())).is_err());
    }

    #[test]
    fn a_newer_store_version_fails_closed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = store(dir.path());
        fs::create_dir_all(store.path().parent().expect("parent")).expect("mkdir");
        fs::write(store.path(), r#"{"version":2,"trusted_roots":[]}"#).expect("write");
        let error = store.roots().expect_err("newer version refused");
        assert!(error.problem().contains("version"), "{error}");
    }

    #[test]
    fn unknown_store_fields_are_refused() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = store(dir.path());
        fs::create_dir_all(store.path().parent().expect("parent")).expect("mkdir");
        fs::write(
            store.path(),
            r#"{"version":1,"trusted_roots":[],"extra":true}"#,
        )
        .expect("write");
        assert!(store.roots().is_err());
    }

    #[test]
    fn relative_stored_roots_are_refused() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = store(dir.path());
        fs::create_dir_all(store.path().parent().expect("parent")).expect("mkdir");
        fs::write(
            store.path(),
            r#"{"version":1,"trusted_roots":["relative/path"]}"#,
        )
        .expect("write");
        assert!(store.roots().is_err());
    }

    #[test]
    fn an_unreadable_store_fails_closed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = store(dir.path());
        fs::create_dir_all(store.path()).expect("directory at trust path");
        assert!(store.status(&canonical(dir.path())).is_err());
    }

    #[test]
    fn concurrent_grants_do_not_lose_roots() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = store(dir.path());
        let projects: Vec<tempfile::TempDir> = (0..12).map(|_| repo()).collect();
        let roots: Vec<ProjectRoot> = projects
            .iter()
            .map(|project| canonical(project.path()))
            .collect();
        let barrier = std::sync::Arc::new(Barrier::new(roots.len()));
        let failures = std::sync::Arc::new(AtomicUsize::new(0));
        let mut expected = roots.clone();
        expected.sort();
        let handles: Vec<_> = roots
            .iter()
            .map(|root| {
                let root = root.clone();
                let store = store.clone();
                let barrier = barrier.clone();
                let failures = failures.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    if store.grant(&root).is_err() {
                        failures.fetch_add(1, Ordering::SeqCst);
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().expect("join");
        }
        assert_eq!(failures.load(Ordering::SeqCst), 0);
        assert_eq!(store.roots().expect("roots"), expected);
        let files: Vec<_> = fs::read_dir(store.path().parent().expect("parent"))
            .expect("read dir")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert!(
            files
                .iter()
                .all(|name| name != "trust.json.tmp" && !name.to_string_lossy().contains(".tmp")),
            "temporary files remain: {files:?}"
        );
    }

    #[test]
    fn the_store_path_follows_servo_home_and_home() {
        let mut env = BTreeMap::new();
        env.insert("SERVO_HOME".to_owned(), "/tmp/servo-home".to_owned());
        env.insert("HOME".to_owned(), "/tmp/home".to_owned());
        assert_eq!(
            TrustStore::for_env(&env).expect("store").path(),
            std::path::Path::new("/tmp/servo-home/trust.json")
        );
        env.remove("SERVO_HOME");
        assert_eq!(
            TrustStore::for_env(&env).expect("store").path(),
            std::path::Path::new("/tmp/home/.servo/trust.json")
        );
        env.clear();
        assert!(TrustStore::for_env(&env).is_err());
    }

    #[test]
    fn project_trust_reports_and_guards_registration() {
        let dir = tempfile::tempdir().expect("temp dir");
        let project = repo();
        let root = canonical(project.path());
        let store = store(dir.path());

        let untrusted = ProjectTrust::resolve(project.path(), &store).expect("untrusted");
        assert!(!untrusted.is_trusted());
        assert_eq!(untrusted.root(), &root);
        let error = untrusted
            .authorize_registration("project commands")
            .expect_err("untrusted registration refused");
        assert!(error.problem().contains("project commands"), "{error}");
        assert!(error.hint().contains("servo trust grant"), "{error}");

        store.grant(&root).expect("grant");
        let trusted = ProjectTrust::resolve(project.path(), &store).expect("trusted");
        assert!(trusted.is_trusted());
        trusted
            .authorize_registration("project commands")
            .expect("trusted registration allowed");
    }

    #[test]
    fn a_malformed_store_fails_a_trust_decision_closed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let project = repo();
        let store = store(dir.path());
        fs::create_dir_all(store.path().parent().expect("parent")).expect("mkdir");
        fs::write(store.path(), "nonsense").expect("write");
        assert!(ProjectTrust::resolve(project.path(), &store).is_err());
    }
}
