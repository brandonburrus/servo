//! Project trust decisions, stored outside config in a versioned user file.
//!
//! A project's identity is its canonical local root plus the content of the
//! project-owned files that can change host behavior (`.servo.json` and project
//! `SKILL.md` files). Changing either invalidates trust and asks again. The only
//! trust state is `$SERVO_HOME/trust.json`; config can never grant trust.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};

use nix::fcntl::{Flock, FlockArg};
use serde_json::{Map, Value};
use servo_agent_sdk::Sha256Hex;
use sha2::{Digest as _, Sha256};

/// The trust store filename under Servo's home directory.
pub use servo_agent_sdk::TRUST_FILE;

/// The trust store format this build writes.
pub const TRUST_VERSION: u64 = 2;

/// The maximum number of directories walked while fingerprinting a project.
const MAX_PROJECT_DIRS: usize = 100_000;

/// Approval identities are small, printable names; these bounds keep a malformed
/// store from carrying unbounded labels.
const MAX_APPROVAL_FIELD_LEN: usize = 200;
const MAX_PLUGIN_ID_LEN: usize = 64;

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

/// Permission for one project-scoped plugin entry, bound to its exact definition.
///
/// Trust in the project only admits its config files; a project-scoped capability
/// that can reach the network, run a program, or spend credentials needs its own
/// approval after the person has seen the definition. Approvals live in the same
/// trust store as project grants and are ignored while the project is untrusted.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProjectApproval {
    root: ProjectRoot,
    plugin: String,
    entry: String,
    definition_sha256: Sha256Hex,
}

impl ProjectApproval {
    /// The project root this approval belongs to.
    pub fn root(&self) -> &ProjectRoot {
        &self.root
    }

    /// The plugin whose project-scoped entry is approved.
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// The entry name inside that plugin's settings.
    pub fn entry(&self) -> &str {
        &self.entry
    }

    /// The digest of the exact entry definition that was approved.
    pub fn definition_sha256(&self) -> &Sha256Hex {
        &self.definition_sha256
    }
}

/// A project root and the digest of its trust-relevant content.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProjectContent {
    root: ProjectRoot,
    digest: Sha256Hex,
}

impl ProjectContent {
    /// Resolve the project root containing `cwd` and fingerprint every
    /// `.servo.json` and `SKILL.md` in that project.
    pub fn resolve(cwd: &Path) -> Result<Self, TrustError> {
        let root = ProjectRoot::resolve(cwd)?;
        let digest = project_digest(root.as_path())?;
        Ok(Self { root, digest })
    }

    pub fn root(&self) -> &ProjectRoot {
        &self.root
    }

    pub fn digest(&self) -> &Sha256Hex {
        &self.digest
    }
}

/// Fingerprint the project files whose content can affect host behavior.
///
/// The path and exact bytes of every `.servo.json` and `SKILL.md` below the root
/// are hashed in sorted order, skipping only `.git`. Symlinked files and
/// directories are followed with cycle detection so an out-of-tree target cannot
/// change under a trusted path unnoticed. Unreadable matching content fails
/// closed rather than producing a digest that omits it.
fn project_digest(root: &Path) -> Result<Sha256Hex, TrustError> {
    let mut files = Vec::new();
    let mut ancestors = BTreeSet::new();
    if let Ok(canonical) = fs::canonicalize(root) {
        ancestors.insert(canonical);
    }
    let mut directories = 0;
    collect_project_files(
        root,
        Path::new(""),
        &mut ancestors,
        &mut directories,
        &mut files,
    )?;
    files.sort();
    files.dedup();

    let mut hasher = Sha256::new();
    hasher.update(b"servo-project-content-v1\0");
    for relative in files {
        let path = root.join(&relative);
        let bytes = fs::read(&path).map_err(|error| content_error(&path, error))?;
        let length = u64::try_from(relative.len()).unwrap_or(u64::MAX);
        hasher.update(length.to_be_bytes());
        hasher.update(relative.as_bytes());
        let content_length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        hasher.update(content_length.to_be_bytes());
        hasher.update(&bytes);
    }
    Ok(Sha256Hex::new(hex(&hasher.finalize())))
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{byte:02x}"));
    }
    out
}

fn content_error(path: &Path, error: std::io::Error) -> TrustError {
    TrustError::new(
        format!(
            "could not read the project content at `{}`: {error}",
            path.display()
        ),
        "check that the project's `.servo.json` and `SKILL.md` files and directories are readable",
    )
}

fn collect_project_files(
    root: &Path,
    relative: &Path,
    ancestors: &mut BTreeSet<PathBuf>,
    directories: &mut usize,
    files: &mut Vec<String>,
) -> Result<(), TrustError> {
    let directory = root.join(relative);
    *directories += 1;
    if *directories > MAX_PROJECT_DIRS {
        return Err(TrustError::new(
            format!(
                "the project at `{}` has too many directories to verify its trust content",
                root.display()
            ),
            "remove generated directory trees from the project or keep the repository smaller",
        ));
    }
    let entries = fs::read_dir(&directory).map_err(|error| content_error(&directory, error))?;
    for entry in entries {
        let entry = entry.map_err(|error| content_error(&directory, error))?;
        let name = entry.file_name();
        if name == ".git" {
            continue;
        }
        let child_relative = relative.join(&name);
        let path = entry.path();
        let metadata = match fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(content_error(&path, error)),
        };
        if metadata.is_dir() {
            let canonical = fs::canonicalize(&path).map_err(|error| content_error(&path, error))?;
            if !ancestors.insert(canonical.clone()) {
                continue;
            }
            collect_project_files(root, &child_relative, ancestors, directories, files)?;
            ancestors.remove(&canonical);
        } else if metadata.is_file() && (name == ".servo.json" || name == "SKILL.md") {
            let relative = child_relative.to_str().ok_or_else(|| {
                TrustError::new(
                    format!(
                        "the project file `{}` has a path that is not valid UTF-8",
                        path.display()
                    ),
                    "rename the project path so its bytes are valid UTF-8",
                )
            })?;
            files.push(relative.to_owned());
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Default)]
struct StoreState {
    grants: BTreeMap<PathBuf, String>,
    approvals: BTreeMap<(PathBuf, String, String), String>,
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

    /// Whether this exact project content is trusted. A missing store trusts
    /// nothing; a malformed or unreadable store is an error, so callers fail
    /// closed. A version 1 store is read without error but grants no trust.
    pub fn status(&self, content: &ProjectContent) -> Result<bool, TrustError> {
        Ok(self
            .read_state()?
            .grants
            .get(content.root.as_path())
            .is_some_and(|digest| digest == content.digest.as_str()))
    }

    pub fn roots(&self) -> Result<Vec<ProjectRoot>, TrustError> {
        Ok(self
            .read_state()?
            .grants
            .into_keys()
            .map(ProjectRoot)
            .collect())
    }

    /// Record trust for this root and content digest. Existing server approvals
    /// stay in place: each is bound to its own definition digest, so an unchanged
    /// definition remains approved while a changed one stops matching. Returns
    /// whether the store changed.
    pub fn grant(&self, content: &ProjectContent) -> Result<bool, TrustError> {
        self.mutate(|state| {
            let digest = content.digest.as_str().to_owned();
            Ok(state.grants.insert(content.root.0.clone(), digest)
                != Some(content.digest.as_str().to_owned()))
        })
    }

    /// Remove trust for `root`, whatever content it was granted for, and every
    /// approval scoped to that root. Returns whether the store changed.
    pub fn revoke(&self, root: &ProjectRoot) -> Result<bool, TrustError> {
        self.mutate(|state| {
            let removed_grant = state.grants.remove(&root.0).is_some();
            let before = state.approvals.len();
            state
                .approvals
                .retain(|(stored, _, _), _| stored != &root.0);
            Ok(removed_grant || state.approvals.len() != before)
        })
    }

    /// Approve one project-scoped entry by exact definition digest.
    ///
    /// The project must be trusted for its current content. Approving the same
    /// digest again is idempotent; a changed digest replaces the old approval
    /// only when the person approves the new definition.
    pub fn approve(
        &self,
        content: &ProjectContent,
        plugin: &str,
        entry: &str,
        definition_sha256: &Sha256Hex,
    ) -> Result<bool, TrustError> {
        validate_plugin(plugin)?;
        validate_entry(entry)?;
        validate_sha256(definition_sha256.as_str(), "the approved definition hash")?;
        let root = content.root.clone();
        self.mutate(|state| {
            if state.grants.get(root.as_path()).map(String::as_str) != Some(content.digest.as_str())
            {
                return Err(TrustError::new(
                    format!(
                        "the project `{}` is not trusted for its current content",
                        root
                    ),
                    format!("run `servo trust grant` in `{root}`, then approve the entry again"),
                ));
            }
            let key = (root.0.clone(), plugin.to_owned(), entry.to_owned());
            let digest = definition_sha256.as_str().to_owned();
            Ok(state.approvals.insert(key, digest) != Some(definition_sha256.as_str().to_owned()))
        })
    }

    /// Remove a single entry approval for `root`. Returns whether the store
    /// changed.
    pub fn unapprove(
        &self,
        root: &ProjectRoot,
        plugin: &str,
        entry: &str,
    ) -> Result<bool, TrustError> {
        validate_plugin(plugin)?;
        validate_entry(entry)?;
        self.mutate(|state| {
            Ok(state
                .approvals
                .remove(&(root.0.clone(), plugin.to_owned(), entry.to_owned()))
                .is_some())
        })
    }

    /// Approved project-scoped entries for this project's current content.
    ///
    /// Returns an empty list when this exact content is not trusted, so a changed
    /// `.servo.json` cannot carry an old approval into new project behavior.
    pub fn approvals(&self, content: &ProjectContent) -> Result<Vec<ProjectApproval>, TrustError> {
        let state = self.read_state()?;
        if state.grants.get(content.root.as_path()).map(String::as_str)
            != Some(content.digest.as_str())
        {
            return Ok(Vec::new());
        }
        Ok(state
            .approvals
            .into_iter()
            .filter(|((root, _, _), _)| root == content.root.as_path())
            .map(|((_, plugin, entry), definition)| ProjectApproval {
                root: content.root.clone(),
                plugin,
                entry,
                definition_sha256: Sha256Hex::new(definition),
            })
            .collect())
    }

    fn read_state(&self) -> Result<StoreState, TrustError> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(StoreState::default());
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
        change: impl FnOnce(&mut StoreState) -> Result<bool, TrustError>,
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

        let mut state = self.read_state()?;
        if !change(&mut state)? {
            return Ok(false);
        }
        self.write_state(&state)?;
        Ok(true)
    }

    fn write_state(&self, state: &StoreState) -> Result<(), TrustError> {
        let parent = self.path.parent().unwrap_or_else(|| Path::new("."));
        let mut serialized = Vec::new();
        for (root, digest) in &state.grants {
            let root = root.to_str().ok_or_else(|| {
                TrustError::new(
                    "could not serialize the trust store",
                    "remove non-UTF-8 paths from the trust store",
                )
            })?;
            let mut entry = Map::new();
            entry.insert("root".to_owned(), Value::String(root.to_owned()));
            entry.insert("content_sha256".to_owned(), Value::String(digest.clone()));
            serialized.push(Value::Object(entry));
        }
        let mut object = Map::new();
        object.insert("version".to_owned(), Value::from(TRUST_VERSION));
        object.insert("trusted".to_owned(), Value::Array(serialized));
        if !state.approvals.is_empty() {
            let mut approvals = Vec::new();
            for ((root, plugin, entry), definition) in &state.approvals {
                let root = root.to_str().ok_or_else(|| {
                    TrustError::new(
                        "could not serialize the trust store",
                        "remove non-UTF-8 paths from the trust store",
                    )
                })?;
                let mut approval = Map::new();
                approval.insert("root".to_owned(), Value::String(root.to_owned()));
                approval.insert("plugin".to_owned(), Value::String(plugin.clone()));
                approval.insert("entry".to_owned(), Value::String(entry.clone()));
                approval.insert(
                    "definition_sha256".to_owned(),
                    Value::String(definition.clone()),
                );
                approvals.push(Value::Object(approval));
            }
            object.insert("approvals".to_owned(), Value::Array(approvals));
        }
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
            let directory = fs::File::open(parent)?;
            directory.sync_all()?;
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

fn parse_store(text: &str, path: &Path) -> Result<StoreState, TrustError> {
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
    let version = object
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| invalid("`version` is missing or not a whole number".to_owned()))?;
    if version == 1 {
        if let Some(key) = object
            .keys()
            .find(|key| !matches!(key.as_str(), "version" | "trusted_roots"))
        {
            return Err(invalid(format!("unknown field `{key}`")));
        }
        let entries = object
            .get("trusted_roots")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid("`trusted_roots` is missing or not an array".to_owned()))?;
        for entry in entries {
            let value = entry
                .as_str()
                .ok_or_else(|| invalid("a trusted root is not a string".to_owned()))?;
            ProjectRoot::from_stored(value)
                .map_err(|error| invalid(format!("{} ({})", error.problem(), error.hint())))?;
        }
        // Root-only grants from version 1 are not upgraded to content-bound
        // trust: the project must be granted again under the content digest.
        return Ok(StoreState::default());
    }
    if version != TRUST_VERSION {
        return Err(TrustError::new(
            format!(
                "the trust store `{}` uses version {version}, but this build supports version {TRUST_VERSION}",
                path.display()
            ),
            "upgrade servo, or remove the trust store to start over",
        ));
    }
    if let Some(key) = object
        .keys()
        .find(|key| !matches!(key.as_str(), "version" | "trusted" | "approvals"))
    {
        return Err(invalid(format!("unknown field `{key}`")));
    }
    let entries = object
        .get("trusted")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("`trusted` is missing or not an array".to_owned()))?;
    let mut grants = BTreeMap::new();
    for entry in entries {
        let entry = entry
            .as_object()
            .ok_or_else(|| invalid("a trusted entry is not an object".to_owned()))?;
        if let Some(key) = entry
            .keys()
            .find(|key| !matches!(key.as_str(), "root" | "content_sha256"))
        {
            return Err(invalid(format!("unknown field `{key}` in a trusted entry")));
        }
        let root = entry.get("root").and_then(Value::as_str).ok_or_else(|| {
            invalid("a trusted entry's `root` is missing or not a string".to_owned())
        })?;
        let root = ProjectRoot::from_stored(root)
            .map_err(|error| invalid(format!("{} ({})", error.problem(), error.hint())))?;
        let digest = entry
            .get("content_sha256")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                invalid("a trusted entry's `content_sha256` is missing or not a string".to_owned())
            })?;
        if digest.len() != 64
            || !digest
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return Err(invalid(format!(
                "the content hash `{digest}` is not 64 lowercase hex digits"
            )));
        }
        if grants.contains_key(root.as_path()) {
            return Err(invalid(format!(
                "the project root `{root}` appears more than once"
            )));
        }
        grants.insert(root.0, digest.to_owned());
    }
    let mut approvals = BTreeMap::new();
    if let Some(value) = object.get("approvals") {
        let entries = value
            .as_array()
            .ok_or_else(|| invalid("`approvals` is not an array".to_owned()))?;
        for entry in entries {
            let entry = entry
                .as_object()
                .ok_or_else(|| invalid("an approval is not an object".to_owned()))?;
            if let Some(key) = entry.keys().find(|key| {
                !matches!(
                    key.as_str(),
                    "root" | "plugin" | "entry" | "definition_sha256"
                )
            }) {
                return Err(invalid(format!("unknown field `{key}` in an approval")));
            }
            let root = entry.get("root").and_then(Value::as_str).ok_or_else(|| {
                invalid("an approval's `root` is missing or not a string".to_owned())
            })?;
            let root = ProjectRoot::from_stored(root)
                .map_err(|error| invalid(format!("{} ({})", error.problem(), error.hint())))?;
            if !grants.contains_key(root.as_path()) {
                return Err(invalid(format!(
                    "an approval names `{root}`, which is not a trusted project root"
                )));
            }
            let plugin = entry.get("plugin").and_then(Value::as_str).ok_or_else(|| {
                invalid("an approval's `plugin` is missing or not a string".to_owned())
            })?;
            validate_plugin(plugin)
                .map_err(|error| invalid(format!("{} ({})", error.problem(), error.hint())))?;
            let entry_name = entry.get("entry").and_then(Value::as_str).ok_or_else(|| {
                invalid("an approval's `entry` is missing or not a string".to_owned())
            })?;
            validate_entry(entry_name)
                .map_err(|error| invalid(format!("{} ({})", error.problem(), error.hint())))?;
            let definition = entry
                .get("definition_sha256")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    invalid(
                        "an approval's `definition_sha256` is missing or not a string".to_owned(),
                    )
                })?;
            validate_sha256(definition, "the approved definition hash")
                .map_err(|error| invalid(format!("{} ({})", error.problem(), error.hint())))?;
            let key = (root.0.clone(), plugin.to_owned(), entry_name.to_owned());
            if approvals.contains_key(&key) {
                return Err(invalid(format!(
                    "the project entry `{plugin}/{entry_name}` at `{root}` is approved more than once"
                )));
            }
            approvals.insert(key, definition.to_owned());
        }
    }
    Ok(StoreState { grants, approvals })
}

fn validate_plugin(plugin: &str) -> Result<(), TrustError> {
    if plugin.is_empty()
        || plugin.len() > MAX_PLUGIN_ID_LEN
        || !plugin
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(TrustError::new(
            format!("the plugin id `{plugin}` is not valid for an approval"),
            "use the plugin's short id, such as `mcp`",
        ));
    }
    Ok(())
}

fn validate_entry(entry: &str) -> Result<(), TrustError> {
    if entry.is_empty()
        || entry.len() > MAX_APPROVAL_FIELD_LEN
        || entry.trim() != entry
        || entry.chars().any(char::is_control)
    {
        return Err(TrustError::new(
            format!("the entry name `{entry}` is not valid for an approval"),
            "use the name of one project-scoped entry",
        ));
    }
    Ok(())
}

fn validate_sha256(hash: &str, what: &str) -> Result<(), TrustError> {
    if hash.len() != 64
        || !hash
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, 'a'..='f'))
    {
        return Err(TrustError::new(
            format!("{what} `{hash}` is not 64 lowercase hex digits"),
            "compute the hash from the exact definition",
        ));
    }
    Ok(())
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
    content: ProjectContent,
    trusted: bool,
}

impl ProjectTrust {
    pub fn resolve(cwd: &Path, store: &TrustStore) -> Result<Self, TrustError> {
        let content = ProjectContent::resolve(cwd)?;
        let trusted = store.status(&content)?;
        Ok(Self { content, trusted })
    }

    pub fn new(content: ProjectContent, trusted: bool) -> Self {
        Self { content, trusted }
    }

    pub fn root(&self) -> &ProjectRoot {
        self.content.root()
    }

    pub fn content(&self) -> &ProjectContent {
        &self.content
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
                self.root()
            ),
            format!(
                "run `servo trust grant` in `{}` to trust its project config",
                self.root()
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

    fn content(path: &std::path::Path) -> ProjectContent {
        ProjectContent::resolve(path).expect("project content")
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
        assert!(!store.status(&content(dir.path())).expect("status"));
    }

    #[test]
    fn grant_status_and_revoke_round_trip() {
        let dir = tempfile::tempdir().expect("temp dir");
        let project = repo();
        let content = content(project.path());
        let root = content.root().clone();
        let store = store(dir.path());

        assert!(!store.status(&content).expect("before"));
        assert!(store.grant(&content).expect("grant"));
        assert!(store.status(&content).expect("after"));
        assert!(!store.grant(&content).expect("idempotent grant"));
        assert!(store.revoke(&root).expect("revoke"));
        assert!(!store.status(&content).expect("revoked"));
        assert!(!store.revoke(&root).expect("idempotent revoke"));
    }

    #[test]
    fn the_store_keeps_roots_sorted_and_writes_version_two() {
        let dir = tempfile::tempdir().expect("temp dir");
        let one = repo();
        let two = repo();
        let a = content(one.path());
        let b = content(two.path());
        let (low, high) = if a.root() < b.root() {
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
        assert_eq!(value["version"], 2);
        let trusted = value["trusted"].as_array().expect("array");
        assert_eq!(trusted.len(), 2);
        let low_root = low.root().as_path().to_str().expect("utf8");
        let high_root = high.root().as_path().to_str().expect("utf8");
        assert_eq!(trusted[0]["root"], low_root);
        assert_eq!(trusted[0]["content_sha256"], low.digest().as_str());
        assert_eq!(trusted[1]["root"], high_root);
        assert_eq!(trusted[1]["content_sha256"], high.digest().as_str());
    }

    #[test]
    fn changing_project_config_or_a_skill_invalidates_trust() {
        let dir = tempfile::tempdir().expect("temp dir");
        let project = repo();
        let store = store(dir.path());
        fs::write(
            project.path().join(".servo.json"),
            r#"{"ui":{"theme":"a"}}"#,
        )
        .expect("config");
        let before = content(project.path());
        store.grant(&before).expect("grant");
        assert!(store.status(&content(project.path())).expect("status"));

        fs::write(
            project.path().join(".servo.json"),
            r#"{"ui":{"theme":"b"}}"#,
        )
        .expect("config");
        let changed = content(project.path());
        assert_ne!(before.digest(), changed.digest());
        assert!(!store.status(&changed).expect("changed status"));
        assert!(store.grant(&changed).expect("regrant"));
        assert!(store.status(&changed).expect("regranted status"));

        fs::create_dir_all(project.path().join(".servo/skills/demo")).expect("skill dir");
        fs::write(
            project.path().join(".servo/skills/demo/SKILL.md"),
            "---\nname: demo\n---\n",
        )
        .expect("skill");
        let with_skill = content(project.path());
        assert_ne!(changed.digest(), with_skill.digest());
        assert!(!store.status(&with_skill).expect("skill status"));
    }

    #[test]
    fn identical_content_in_a_different_root_hashes_the_same() {
        let one = repo();
        let two = repo();
        fs::write(one.path().join(".servo.json"), r#"{"ui":{}}"#).expect("config");
        fs::write(two.path().join(".servo.json"), r#"{"ui":{}}"#).expect("config");
        assert_eq!(content(one.path()).digest(), content(two.path()).digest());
        fs::write(two.path().join("other.txt"), "ignored").expect("other");
        assert_eq!(content(one.path()).digest(), content(two.path()).digest());
    }

    #[test]
    fn a_version_one_store_grants_nothing_and_is_not_upgraded() {
        let dir = tempfile::tempdir().expect("temp dir");
        let project = repo();
        let store = store(dir.path());
        fs::create_dir_all(store.path().parent().expect("parent")).expect("mkdir");
        let text = format!(
            r#"{{"version":1,"trusted_roots":["{}"]}}"#,
            project.path().display()
        );
        fs::write(store.path(), &text).expect("write");
        assert!(!store.status(&content(project.path())).expect("v1 status"));
        assert!(store.roots().expect("v1 roots").is_empty());
        assert_eq!(fs::read_to_string(store.path()).expect("unchanged"), text);

        store.grant(&content(project.path())).expect("grant");
        assert!(store.status(&content(project.path())).expect("v2 status"));
        let upgraded = fs::read_to_string(store.path()).expect("upgraded");
        assert!(upgraded.contains(r#""version": 2"#), "{upgraded}");
        assert!(!upgraded.contains("trusted_roots"), "{upgraded}");
    }

    #[test]
    fn malformed_version_two_entries_fail_closed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let project = repo();
        let store = store(dir.path());
        fs::create_dir_all(store.path().parent().expect("parent")).expect("mkdir");
        let root = project.path().display().to_string();
        let cases = [
            format!(r#"{{"version":2,"trusted":[{{"root":"{root}","content_sha256":"ABC"}}]}}"#),
            format!(
                r#"{{"version":2,"trusted":[{{"root":"{root}","content_sha256":"{}","extra":1}}]}}"#,
                "0".repeat(64)
            ),
            format!(
                r#"{{"version":2,"trusted":[{{"root":"{root}","content_sha256":"{}"}},{{"root":"{root}","content_sha256":"{}"}}]}}"#,
                "0".repeat(64),
                "1".repeat(64)
            ),
            format!(
                r#"{{"version":2,"trusted":[{{"root":"{root}","content_sha256":"{}"}}]}}"#,
                "A".repeat(64)
            ),
        ];
        for case in cases {
            fs::write(store.path(), &case).expect("write");
            assert!(store.status(&content(project.path())).is_err(), "{case}");
        }
    }

    #[test]
    fn approvals_require_trust_bound_content_and_clean_up_on_revoke() {
        let dir = tempfile::tempdir().expect("temp dir");
        let project = repo();
        let content = content(project.path());
        let root = content.root().clone();
        let store = store(dir.path());
        let definition = Sha256Hex::new("a".repeat(64));

        let error = store
            .approve(&content, "mcp", "github", &definition)
            .expect_err("untrusted project refuses approval");
        assert!(error.hint().contains("servo trust grant"), "{error}");
        assert!(store.approvals(&content).expect("list").is_empty());

        store.grant(&content).expect("grant");
        assert!(
            store
                .approve(&content, "mcp", "github", &definition)
                .expect("approve")
        );
        assert!(
            !store
                .approve(&content, "mcp", "github", &definition)
                .expect("idempotent")
        );
        store
            .approve(&content, "mcp", "docs", &definition)
            .expect("approve second");
        let approvals = store.approvals(&content).expect("list");
        assert_eq!(approvals.len(), 2);
        assert_eq!(approvals[0].root(), &root);
        assert_eq!(approvals[0].plugin(), "mcp");
        assert_eq!(approvals[0].entry(), "docs");
        assert_eq!(approvals[0].definition_sha256(), &definition);
        assert_eq!(approvals[1].entry(), "github");

        let text = fs::read_to_string(store.path()).expect("store");
        let value: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["version"], 2);
        assert_eq!(value["approvals"].as_array().expect("approvals").len(), 2);

        assert!(store.unapprove(&root, "mcp", "docs").expect("unapprove"));
        assert!(!store.unapprove(&root, "mcp", "docs").expect("idempotent"));
        assert_eq!(store.approvals(&content).expect("list").len(), 1);

        assert!(store.revoke(&root).expect("revoke"));
        assert!(store.approvals(&content).expect("list").is_empty());
        let text = fs::read_to_string(store.path()).expect("store");
        assert!(!text.contains("approvals"), "{text}");
    }

    #[test]
    fn an_approval_survives_regrant_only_for_its_exact_definition() {
        let dir = tempfile::tempdir().expect("temp dir");
        let project = repo();
        let store = store(dir.path());
        let first = content(project.path());
        let unchanged = Sha256Hex::new("a".repeat(64));
        store.grant(&first).expect("grant");
        store
            .approve(&first, "mcp", "github", &unchanged)
            .expect("approve");

        fs::write(project.path().join(".servo.json"), "{}").expect("change project config");
        let second = content(project.path());
        assert_ne!(first.digest(), second.digest());
        assert!(!store.status(&second).expect("status"));
        assert!(store.approvals(&second).expect("list").is_empty());
        assert!(store.approve(&second, "mcp", "github", &unchanged).is_err());

        store.grant(&second).expect("regrant");
        assert_eq!(
            store.approvals(&second).expect("list")[0].definition_sha256(),
            &unchanged
        );
    }

    #[test]
    fn malformed_approvals_fail_closed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let project = repo();
        let store = store(dir.path());
        fs::create_dir_all(store.path().parent().expect("parent")).expect("mkdir");
        let root = project.path().display().to_string();
        let digest = "0".repeat(64);
        let hash = "a".repeat(64);
        let valid_root = format!(r#"{{"root":"{root}","content_sha256":"{digest}"}}"#);
        let approval = |fields: &str| {
            format!(r#"{{"version":2,"trusted":[{valid_root}],"approvals":[{fields}]}}"#)
        };
        let cases = [
            approval(&format!(
                r#"{{"root":"{root}","plugin":"mcp","entry":"s","definition_sha256":"{hash}","extra":1}}"#
            )),
            approval(&format!(
                r#"{{"root":"{root}","plugin":"mcp","entry":"s","definition_sha256":"{}"}}"#,
                "A".repeat(64)
            )),
            approval(&format!(
                r#"{{"root":"relative","plugin":"mcp","entry":"s","definition_sha256":"{hash}"}}"#
            )),
            approval(&format!(
                r#"{{"root":"/other/root","plugin":"mcp","entry":"s","definition_sha256":"{hash}"}}"#
            )),
            approval(&format!(
                r#"{{"root":"{root}","plugin":"","entry":"s","definition_sha256":"{hash}"}}"#
            )),
            approval(&format!(
                r#"{{"root":"{root}","plugin":"mcp","entry":" ","definition_sha256":"{hash}"}}"#
            )),
            approval(&format!(
                r#"{{"root":"{root}","plugin":"mcp","entry":"bad\nname","definition_sha256":"{hash}"}}"#
            )),
            {
                let known = format!(
                    r#"{{"root":"{root}","plugin":"mcp","entry":"s","definition_sha256":"{hash}"}}"#
                );
                let stale = format!(
                    r#"{{"root":"{root}","plugin":"mcp","entry":"s","definition_sha256":"{digest}"}}"#
                );
                format!(r#"{{"version":2,"trusted":[{valid_root}],"approvals":[{known},{stale}]}}"#)
            },
            format!(r#"{{"version":2,"trusted":[{valid_root}],"approvals":{{}}}}"#),
        ];
        for case in cases {
            fs::write(store.path(), &case).expect("write");
            assert!(store.approvals(&content(project.path())).is_err(), "{case}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_store_is_user_only() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().expect("temp dir");
        let project = repo();
        let store = store(dir.path());
        store.grant(&content(project.path())).expect("grant");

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
        assert!(store.status(&content(dir.path())).is_err());
        assert!(store.grant(&content(dir.path())).is_err());
    }

    #[test]
    fn a_newer_store_version_fails_closed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = store(dir.path());
        fs::create_dir_all(store.path().parent().expect("parent")).expect("mkdir");
        fs::write(store.path(), r#"{"version":3,"trusted":[]}"#).expect("write");
        let error = store.roots().expect_err("newer version refused");
        assert!(error.problem().contains("version"), "{error}");
    }

    #[test]
    fn unknown_store_fields_are_refused() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = store(dir.path());
        fs::create_dir_all(store.path().parent().expect("parent")).expect("mkdir");
        fs::write(store.path(), r#"{"version":2,"trusted":[],"extra":true}"#).expect("write");
        assert!(store.roots().is_err());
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
        let digest = "0".repeat(64);
        fs::write(
            store.path(),
            format!(
                r#"{{"version":2,"trusted":[{{"root":"relative/path","content_sha256":"{digest}"}}]}}"#
            ),
        )
        .expect("write");
        assert!(store.roots().is_err());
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
        assert!(store.status(&content(dir.path())).is_err());
    }

    #[test]
    fn concurrent_grants_do_not_lose_roots() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = store(dir.path());
        let projects: Vec<tempfile::TempDir> = (0..12).map(|_| repo()).collect();
        let contents: Vec<ProjectContent> = projects
            .iter()
            .map(|project| content(project.path()))
            .collect();
        let mut expected: Vec<ProjectRoot> = contents
            .iter()
            .map(|content| content.root().clone())
            .collect();
        expected.sort();
        let barrier = std::sync::Arc::new(Barrier::new(contents.len()));
        let failures = std::sync::Arc::new(AtomicUsize::new(0));
        let handles: Vec<_> = contents
            .into_iter()
            .map(|content| {
                let store = store.clone();
                let barrier = barrier.clone();
                let failures = failures.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    if store.grant(&content).is_err() {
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

    #[cfg(unix)]
    #[test]
    fn symlinked_project_files_and_cycles_are_fingerprinted_without_looping() {
        use std::os::unix::fs::symlink;

        let project = repo();
        let outside = tempfile::tempdir().expect("outside");
        let secret = outside.path().join("outside.json");
        fs::write(&secret, r#"{"ui":{}}"#).expect("outside config");
        symlink(&secret, project.path().join(".servo.json")).expect("file link");
        symlink(project.path(), project.path().join("loop")).expect("directory loop");
        let before = content(project.path());
        fs::write(&secret, r#"{"ui":{"theme":"changed"}}"#).expect("change");
        let after = content(project.path());
        assert_ne!(before.digest(), after.digest());
    }

    #[test]
    fn git_internal_skill_files_are_ignored() {
        let project = repo();
        let before = content(project.path());
        fs::write(project.path().join(".git/SKILL.md"), "changed").expect("write");
        assert_eq!(content(project.path()).digest(), before.digest());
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
        let store = store(dir.path());
        let content = content(project.path());
        let root = content.root().clone();

        let untrusted = ProjectTrust::resolve(project.path(), &store).expect("untrusted");
        assert!(!untrusted.is_trusted());
        assert_eq!(untrusted.root(), &root);
        assert_eq!(untrusted.content(), &content);
        let error = untrusted
            .authorize_registration("project commands")
            .expect_err("untrusted registration refused");
        assert!(error.problem().contains("project commands"), "{error}");
        assert!(error.hint().contains("servo trust grant"), "{error}");

        store.grant(&content).expect("grant");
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
