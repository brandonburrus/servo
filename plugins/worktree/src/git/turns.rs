//! The files of a checkout as each turn of a session left them, for a fork that starts there.
//!
//! Each is a commit on top of the one that was checked out, made as for a fork of the files
//! as they are now, and kept in a folder of objects beside the session. That folder borrows
//! from the repository, which gets nothing until a fork is made. The model can write the
//! project, so what records a turn runs in a [`Sandbox`], which can write to that folder
//! and nothing else of Servo's. Out here nothing is written to it, only read or removed.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use servo_agent_sdk::changes::git::{self as compare, Problem};
use servo_agent_sdk::{ChangedFile, StorageRoom};

use super::agent::{Copied, Repo, Sandbox, Scratch, as_now, no_worktree_for, quoted};
use super::{Checkout, HEAD_COMMIT, Refusal, checkout_of, reason};

/// The folder that the sandbox can write, in the plugin's own folder of the session.
pub(crate) const STORE: &str = "turns";

/// What each turn left, beside that folder.
const RECORD: &str = "turns.json";

/// How much one turn may add. More than this is a data set and not work on the project.
const MOST_ADDED: u64 = 100 * 1024 * 1024;

/// How many turns are let go before their files are, since that writes the others again.
const LET_GO: usize = 20;

/// Why the files of a turn that were kept no longer are.
const REMOVED: &str = "they were removed to free disk space";

const MESSAGE: &str = "The files at the end of an earlier turn, copied for a fork";

/// What [`record`] needs of the session whose turn it was.
#[derive(Clone, Copy)]
pub(crate) struct Session<'a> {
    pub(crate) sandbox: Sandbox<'a>,
    /// Whether that is one.
    pub(crate) confined: bool,
    /// What the session may still store.
    pub(crate) room: &'a dyn Fn() -> StorageRoom,
}

/// One turn at a time, since they share a folder.
static LOCK: Mutex<()> = Mutex::new(());

/// What is known of the turns of a session.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Record {
    /// The git directory of the repository the files are of.
    repository: PathBuf,
    turns: Vec<Turn>,
    /// How many were let go since the folder was last cleared of what only they had.
    let_go: usize,
    /// Whether turns older than these were dropped from the list.
    dropped: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Turn {
    id: String,
    files: Files,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Files {
    Kept {
        /// The commit that was checked out.
        head: String,
        /// The files on top of it, or the same commit when nothing was uncommitted.
        commit: String,
    },
    /// Why they are not known, as the end of a sentence.
    Unknown(String),
}

/// The files of one turn, which can still be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// The commit that was checked out.
    pub(super) head: String,
    pub(super) commit: String,
    /// The folder with what the repository does not have.
    objects: PathBuf,
}

impl Record {
    /// The record in `dir`, empty when there is none. One that cannot be read is an
    /// error, so that nothing is deleted on the strength of it.
    fn read(dir: &Path) -> Result<Self, Refusal> {
        let path = dir.join(RECORD);
        let unreadable = |error: &dyn std::fmt::Display| {
            Refusal::new(format!("could not read {}: {error}", path.display()))
        };
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| unreadable(&error)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(unreadable(&error)),
        }
    }

    fn write(&self, dir: &Path) -> Result<(), Refusal> {
        let path = dir.join(RECORD);
        let new = dir.join(format!("{RECORD}.new"));
        let write = || -> std::io::Result<()> {
            let mut options = fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            options.open(&new)?.write_all(&serde_json::to_vec(self)?)?;
            fs::rename(&new, &path)
        };
        write().map_err(|error| unwritable(&path, &error))
    }

    /// Say of every turn whose files are known that they are not, because of `why`.
    fn forget(&mut self, why: &str) {
        for turn in &mut self.turns {
            if matches!(turn.files, Files::Kept { .. }) {
                turn.files = Files::Unknown(why.to_owned());
            }
        }
        self.let_go = 0;
    }

    /// Let go of the oldest turns until the files of `most` are kept.
    fn keep(&mut self, most: usize) {
        let kept = |turn: &&mut Turn| matches!(turn.files, Files::Kept { .. });
        let extra = self
            .turns
            .iter_mut()
            .filter(kept)
            .count()
            .saturating_sub(most);
        for turn in self.turns.iter_mut().filter(kept).take(extra) {
            turn.files = Files::Unknown(match most {
                1 => "only those of the latest turn are kept".to_owned(),
                most => format!("only those of the latest {most} turns are kept"),
            });
        }
        self.let_go += extra;
        // Entries are read at every command, so the list stays within a bound. Some
        // turns without files stay on it, to say why they have none.
        let longest = most.saturating_mul(2).max(most.saturating_add(LET_GO));
        let over = self.turns.len().saturating_sub(longest);
        if over > 0 {
            self.turns.drain(..over);
            self.dropped = true;
        }
    }

    /// The turns whose files take space, the oldest first.
    fn stored(&mut self) -> impl Iterator<Item = &mut Turn> {
        self.turns
            .iter_mut()
            .filter(|turn| matches!(&turn.files, Files::Kept { head, commit } if head != commit))
    }
}

fn unwritable(path: &Path, error: &std::io::Error) -> Refusal {
    Refusal::new(format!("could not write {}: {error}", path.display()))
}

fn private_dir(path: &Path) -> Result<(), Refusal> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .create(path)
        .map_err(|error| unwritable(path, &error))
}

/// The folder in `dir`, the plugin's own folder of a session, that a [`Sandbox`] for
/// [`record`] has to be able to write to. It is made when it is not there.
///
/// # Errors
///
/// It could not be made.
pub(crate) fn store(dir: &Path) -> Result<PathBuf, Refusal> {
    let store = dir.join(STORE);
    private_dir(&store)?;
    store
        .canonicalize()
        .map_err(|error| unwritable(&store, &error))
}

/// Whether the files of a session in `cwd` can be recorded at all.
pub(crate) fn is_recorded(cwd: &Path) -> bool {
    Checkout::detect(cwd).is_some_and(|checkout| checkout.head.is_some())
}

/// Record the files of the checkout `cwd` is in as those that `turn` left, and keep the
/// files of the `most` latest turns. `dir` is the plugin's own folder of the session.
///
/// Files that cannot be recorded, or that there is no room for, are no error: why not is
/// recorded. The oldest turns go when that makes room.
///
/// # Errors
///
/// What is known of the turns could not be written.
pub(crate) fn record(
    dir: &Path,
    cwd: &Path,
    turn: &str,
    most: usize,
    session: Session<'_>,
) -> Result<(), Refusal> {
    let sandbox = session.sandbox;
    let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let checkout = checkout_of(cwd)?;
    let mut record = Record::read(dir)?;
    if record.repository != checkout.common_dir {
        // What was borrowed from another repository is not in this one.
        record.forget("the session worked in another repository then");
        let old = dir.join(STORE);
        if old.exists() {
            fs::remove_dir_all(&old).map_err(|error| unwritable(&old, &error))?;
        }
        record.repository.clone_from(&checkout.common_dir);
    }
    let store = store(dir)?;
    let files = match no_worktree_for(cwd) {
        // Nobody asked for this, so it starts no program that a command can have named.
        Ok(None) if !session.confined && has_filter(&checkout) => Files::Unknown(
            "this repository's git config has a filter, which only runs in a sandbox".to_owned(),
        ),
        Ok(None) => match no_room(dir, &checkout, &mut record, session)? {
            Some(why) => Files::Unknown(why),
            None => capture(&checkout, &store, sandbox)
                .unwrap_or_else(|refusal| Files::Unknown(refusal.problem)),
        },
        Ok(Some(why)) => Files::Unknown(why),
        Err(refusal) => Files::Unknown(refusal.problem),
    };
    record.turns.retain(|known| known.id != turn);
    record.turns.push(Turn {
        id: turn.to_owned(),
        files,
    });
    record.keep(most);
    record.write(dir)?;
    if record.let_go >= LET_GO && clear(&checkout, &store, &record, sandbox).is_ok() {
        record.let_go = 0;
        record.write(dir)?;
    }
    Ok(())
}

/// Why nothing more may be stored in `dir`, if that is so. The oldest turns go when that is
/// what it takes.
fn no_room(
    dir: &Path,
    checkout: &Checkout,
    record: &mut Record,
    session: Session<'_>,
) -> Result<Option<String>, Refusal> {
    let mut helped = true;
    loop {
        let bytes = match (session.room)() {
            StorageRoom::Free => return Ok(None),
            StorageRoom::Trim(bytes) if helped => bytes,
            // The host has something else to go once there is nothing here, or says stop.
            StorageRoom::Trim(_) => return Ok(Some("there was no more room for them".to_owned())),
            StorageRoom::Stop(why) => return Ok(Some(why)),
            _ => return Ok(None),
        };
        helped = drop_oldest(dir, checkout, record, bytes, session.sandbox)?;
    }
}

/// Let the oldest turns go until `bytes` are free or none is left. Whether that freed any.
fn drop_oldest(
    dir: &Path,
    checkout: &Checkout,
    record: &mut Record,
    bytes: u64,
    sandbox: Sandbox<'_>,
) -> Result<bool, Refusal> {
    let store = dir.join(STORE);
    let objects = store.join("objects");
    let before = size(&objects);
    let enough = before.saturating_sub(bytes);
    let mut now = before;
    while now > enough {
        let stored = record.stored().count();
        // Each round writes what stays again, so a few turns at a time are too few.
        for turn in record.stored().take(stored.div_ceil(4)) {
            turn.files = Files::Unknown(REMOVED.to_owned());
        }
        // Before the files go, so that none is taken for one that is there.
        record.write(dir)?;
        if stored <= 1 {
            // Out here, since a sandbox may not be able to start on a full disk.
            if objects.exists() {
                fs::remove_dir_all(&objects).map_err(|error| unwritable(&objects, &error))?;
            }
            record.let_go = 0;
            return Ok(before > 0);
        }
        if clear(checkout, &store, record, sandbox).is_err() {
            // The next turn that is recorded tries again.
            record.let_go = LET_GO;
            record.write(dir)?;
            break;
        }
        record.let_go = 0;
        now = size(&objects);
    }
    Ok(now < before)
}

/// How many bytes the files in `dir` and below have.
fn size(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| Some((entry.path(), entry.metadata().ok()?)))
        .map(|(path, meta)| {
            if meta.is_dir() {
                size(&path)
            } else {
                meta.len()
            }
        })
        .sum()
}

/// Whether files of a turn in `dir` take space.
pub(crate) fn is_stored(dir: &Path) -> bool {
    Record::read(dir).is_ok_and(|mut record| record.stored().next().is_some())
}

/// Let the oldest turns in `dir` go until the `bytes` that the host asked for are free, for
/// a session that works in the checkout `cwd` is in.
///
/// # Errors
///
/// `cwd` is in no git checkout, or what is known of the turns could not be written.
pub(crate) fn make_room(
    dir: &Path,
    cwd: &Path,
    mut bytes: u64,
    session: Session<'_>,
) -> Result<(), Refusal> {
    let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let checkout = checkout_of(cwd)?;
    let mut record = Record::read(dir)?;
    // What stays is written again with the help of the repository it is of.
    if record.repository != checkout.common_dir {
        return Ok(());
    }
    // With nothing left here, others drop theirs before the host is asked for more.
    while drop_oldest(dir, &checkout, &mut record, bytes, session.sandbox)?
        && record.stored().next().is_some()
        && let StorageRoom::Trim(more) = (session.room)()
    {
        bytes = more;
    }
    Ok(())
}

/// Whether the configuration of the repository itself, and not the owner's own, names a
/// program that git runs on files. It counts as one when git cannot say.
fn has_filter(checkout: &Checkout) -> bool {
    let named = Repo::at(&checkout.root).and_then(|repo| {
        // It fails when nothing matches, so this asks for one that always does too.
        repo.git(&[
            "-c",
            "servo.asked=true",
            "config",
            "--show-scope",
            "--name-only",
            "-z",
            "--get-regexp",
            r"^(filter\..*|servo\.asked)$",
        ])
    });
    named.map_or(true, |named| {
        let mut fields = named.split_terminator('\0');
        std::iter::from_fn(|| Some((fields.next()?, fields.next()?))).any(|(scope, name)| {
            name.starts_with("filter.") && matches!(scope, "local" | "worktree")
        })
    })
}

/// Commit the files of `checkout` as they are to the objects in `store`.
fn capture(checkout: &Checkout, store: &Path, sandbox: Sandbox<'_>) -> Result<Files, Refusal> {
    let objects = store.join("objects");
    let repo = Repo::at(&checkout.root)?.with_objects(Some(&objects), &[])?;
    let own = checkout.git_dir.join("index");
    let index = store.join("index");
    // What it says besides is no file, and would be taken for one.
    let list = format!(
        "mkdir -p {objects} && {{ [ ! -e {own} ] || cp -f -p {own} {index}; }} && \
         GIT_INDEX_FILE={index} {list} 2>/dev/null",
        objects = quoted(&objects.to_string_lossy()),
        own = quoted(&own.to_string_lossy()),
        index = quoted(&index.to_string_lossy()),
        list = repo.line(&[
            "ls-files",
            "-z",
            "--modified",
            "--others",
            "--exclude-standard"
        ]),
    );
    let changed = sandbox(&list).map_err(|printed| Refusal::new(reason(&printed)))?;
    let added: u64 = changed
        .split_terminator('\0')
        .filter_map(|file| checkout.root.join(file).symlink_metadata().ok())
        .filter(fs::Metadata::is_file)
        .map(|meta| meta.len())
        .sum();
    if added > MOST_ADDED {
        return Err(Refusal::new(format!(
            "more than {} MiB was uncommitted then",
            MOST_ADDED / (1024 * 1024)
        )));
    }
    let head = repo.git(HEAD_COMMIT)?.trim().to_owned();
    let copied = Copied {
        own: &own,
        copy: &index,
        unread: None,
    };
    let commit = repo.commit(copied, &head, MESSAGE, sandbox)?;
    Ok(Files::Kept {
        commit: commit.unwrap_or_else(|| head.clone()),
        head,
    })
}

/// Clear the objects in `store` of what no turn in `record` has.
fn clear(
    checkout: &Checkout,
    store: &Path,
    record: &Record,
    sandbox: Sandbox<'_>,
) -> Result<(), Refusal> {
    let objects = store.join("objects");
    let repo = Repo::at(&checkout.root)?.with_objects(Some(&objects), &[])?;
    let kept: Vec<(&str, &str)> = record
        .turns
        .iter()
        .filter_map(|turn| match &turn.files {
            Files::Kept { head, commit } if head != commit => Some((&**head, &**commit)),
            _ => None,
        })
        .collect();
    // A commit that is gone from the repository says nothing of what it had.
    let asked: String = kept.iter().map(|(head, _)| format!("{head}\n")).collect();
    let heads = repo.answer(&["cat-file", "--batch-check"], asked.as_bytes())?;
    let heads = String::from_utf8_lossy(&heads);
    let revisions: Vec<String> = kept
        .iter()
        .zip(heads.lines())
        .filter(|(_, said)| said.contains(" commit "))
        .flat_map(|((head, commit), _)| [format!("^{head}"), (*commit).to_owned()])
        .map(|revision| quoted(&revision))
        .collect();
    let folder = quoted(&objects.to_string_lossy());
    let pack = quoted(&objects.join("pack/pack").to_string_lossy());
    let line = format!(
        "mkdir -p {folder}/pack && new=$(printf '%s\\n' {} | {}) && [ -n \"$new\" ] && \
         for old in {folder}/pack/*; do \
         case $old in *\"$new\"*) ;; *) rm -f \"$old\" ;; esac; done && \
         rm -rf {folder}/[0-9a-f][0-9a-f]",
        revisions.join(" "),
        repo.line(&["pack-objects", "--revs", "--local", "--quiet"]) + " " + &pack,
    );
    sandbox(&line)
        .map(drop)
        .map_err(|printed| Refusal::new(reason(&printed)))
}

/// The files that `turn` left, for a session that works in the checkout `source` is in now,
/// or why they are not known, as the end of a sentence. `dir` is the plugin's own folder of
/// the session, and `unread` says of a file whether the session's commands may not read it.
///
/// # Errors
///
/// `source` is not in a git checkout, or git refused.
pub fn find(
    dir: &Path,
    source: &Path,
    turn: &str,
    unread: &dyn Fn(&Path) -> bool,
) -> Result<Result<Snapshot, String>, Refusal> {
    let checkout = checkout_of(source)?;
    let record = Record::read(dir)?;
    let Some(known) = record.turns.iter().find(|known| known.id == turn) else {
        return Ok(Err(match record.dropped {
            true => "they are no longer kept".to_owned(),
            false => "none were recorded when it ended".to_owned(),
        }));
    };
    let (head, commit) = match &known.files {
        Files::Unknown(why) => return Ok(Err(why.clone())),
        Files::Kept { head, commit } => (head.clone(), commit.clone()),
    };
    if record.repository != checkout.common_dir {
        return Ok(Err(
            "the session worked in another repository then, or this one was moved".to_owned(),
        ));
    }
    let objects = dir.join(STORE).join("objects");
    let repo = Repo::at(&checkout.root)?.with_objects(None, &[&objects])?;
    if repo
        .git(&["cat-file", "-e", &format!("{head}^{{commit}}")])
        .is_err()
    {
        return Ok(Err(
            "the commit that was checked out then is gone".to_owned()
        ));
    }
    if commit != head {
        if !objects.is_dir() {
            return Ok(Err(REMOVED.to_owned()));
        }
        let without = format!("^{head}");
        // It fails for an object that is not there.
        let whole = ["rev-list", "--objects", "--quiet", &commit, &without];
        if repo.git(&whole).is_err() {
            return Ok(Err("not all of them are there any more".to_owned()));
        }
        // It was recorded where the owner's entries may not be enforced, and in a commit it
        // could be read.
        let changed = repo.git(&["diff-tree", "-r", "-z", "--name-only", &head, &commit])?;
        if let Some(file) = changed
            .split_terminator('\0')
            .find(|file| unread(&checkout.root.join(file)))
        {
            return Ok(Err(format!(
                "{file:?} had changed, which the agent may not read"
            )));
        }
    }
    Ok(Ok(Snapshot {
        head,
        commit,
        objects,
    }))
}

impl Snapshot {
    /// Copy what the repository does not have of these files into it. `files` can write to
    /// its objects and to the folder of `scratch`.
    pub(super) fn bring(
        &self,
        repo: &Repo,
        scratch: Scratch<'_>,
        files: Sandbox<'_>,
    ) -> Result<(), Refusal> {
        if self.commit == self.head {
            return Ok(());
        }
        let failed =
            |why: &str| Refusal::new(format!("the files of that turn could not be copied: {why}"));
        let revisions = format!("{}\n^{}\n", self.commit, self.head);
        let packed = repo
            .clone()
            .with_objects(None, &[&self.objects])?
            .answer(
                &["pack-objects", "--revs", "--stdout", "--quiet"],
                revisions.as_bytes(),
            )
            .map_err(|refusal| failed(&refusal.problem))?;
        // The sandbox cannot read what a session keeps.
        let pack = scratch.dir.join("pack");
        fs::write(&pack, packed).map_err(|error| failed(&error.to_string()))?;
        let line = format!(
            "{} < {}",
            repo.line(&["index-pack", "--stdin"]),
            quoted(&pack.to_string_lossy())
        );
        files(&line)
            .map(drop)
            .map_err(|printed| failed(reason(&printed)))
    }

    /// The files of the checkout `source` is in that are not as this turn left them. Nothing
    /// is written in the repository. `files` can write to the folder of `scratch`.
    ///
    /// # Errors
    ///
    /// git refused, or a file nobody may read changed.
    pub fn changed(
        &self,
        source: &Path,
        scratch: Scratch<'_>,
        files: Sandbox<'_>,
    ) -> Result<Vec<ChangedFile>, Refusal> {
        let checkout = checkout_of(source)?;
        let repo = Repo::at(&checkout.root)?;
        let head = repo.git(HEAD_COMMIT)?.trim().to_owned();
        let objects = scratch.dir.join("objects");
        private_dir(&objects)?;
        let repo = repo.with_objects(Some(&objects), &[])?;
        let now = as_now(&repo, &checkout, &head, MESSAGE, scratch, files)?.unwrap_or(head);
        let repo = Repo::at(&checkout.root)?.with_objects(Some(&objects), &[&self.objects])?;
        let tree = |commit: &str| {
            repo.git(&["rev-parse", "--verify", &format!("{commit}^{{tree}}")])
                .map(|tree| tree.trim().to_owned())
        };
        let (then, now) = (tree(&self.commit)?, tree(&now)?);
        compare::files(|args, stdin| repo.answer(args, stdin), &then, &now).map_err(|problem| {
            match problem {
                Problem::Git(refusal) => refusal,
                _ => Refusal::new("git could not compare the files"),
            }
        })
    }
}

/// Give a fork what is known of `turns`, the ones it keeps of its source. `from` and `to`
/// are the plugin's own folders of the two sessions.
///
/// # Errors
///
/// The files could not be copied. The fork then knows of none.
pub fn hand_on(from: &Path, to: &Path, turns: &[impl AsRef<str>]) -> std::io::Result<()> {
    let mut record = Record::read(from).map_err(|refusal| std::io::Error::other(refusal.problem))?;
    record
        .turns
        .retain(|known| turns.iter().any(|turn| turn.as_ref() == known.id));
    let kept = |turn: &Turn| matches!(turn.files, Files::Kept { .. });
    if !record.turns.iter().any(kept) {
        return Ok(());
    }
    let (from, store) = (from.join(STORE).join("objects"), to.join(STORE));
    let refused = |refusal: Refusal| std::io::Error::other(refusal.problem);
    private_dir(&store).map_err(refused)?;
    // Some of these are only of turns the fork does not have.
    record.let_go = LET_GO;
    // The sandbox can write there, and a link could lead to what it may not read.
    if !from.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
        // Nothing was uncommitted at the end of any turn.
        return record.write(to).map_err(refused);
    }
    for folder in fs::read_dir(from)? {
        let folder = folder?;
        let name = folder.file_name();
        // One for each pair of digits an object starts with, and one of packs.
        let holds = name == "pack" || (name.len() == 2 && name != "..");
        if !holds || !folder.file_type()?.is_dir() {
            continue;
        }
        let to = store.join("objects").join(folder.file_name());
        private_dir(&to).map_err(refused)?;
        for object in fs::read_dir(folder.path())? {
            let object = object?;
            let to = to.join(object.file_name());
            // Nothing writes to an object again, so both can have the same file.
            if object.file_type()?.is_file() && fs::hard_link(object.path(), &to).is_err() {
                fs::copy(object.path(), &to)?;
            }
        }
    }
    record.write(to).map_err(refused)
}

#[cfg(test)]
mod tests;
