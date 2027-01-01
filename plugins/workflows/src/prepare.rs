//! The folder that the `setup` of a workflow makes ready, once for every run of the same files.
//!
//! It is in Servo's home, where no command can write but the `setup` that it is for, and only
//! until that ends. Its name is a digest of the files, so another version has another folder.

use std::collections::BTreeMap;
use std::fs::{self, File, FileTimes, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use servo_agent_plugin_sdk::{
    CACHE_DIR, CancellationToken, LOCKS_DIR, LineOutcome, LineRan, PluginLine, SessionOps,
};
use sha2::{Digest as _, Sha256};

use crate::ID;
use crate::file::Workflow;
use crate::flows::{Prepares, prepares};
use crate::folder::{self, Closed, Place, copy};
use crate::live::script_line;

/// How long a `setup` may take.
const TIME_LIMIT: Duration = Duration::from_secs(30 * 60);

/// How often somebody looks whether another has prepared the same folder.
const LOOK: Duration = Duration::from_millis(200);

/// How long a folder stays that no run uses.
const KEPT_FOR: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// The files of the workflow in its folder. What the command keeps for itself is beside them.
const FILES: &str = "files";

/// Why a workflow is not prepared, as a phrase, with the end of what its `setup` printed.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Failed {
    pub(crate) why: String,
    pub(crate) said: Option<String>,
}

impl Failed {
    fn new(why: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            said: None,
        }
    }
}

/// What a `setup` runs with.
pub(crate) struct Preparing<'a> {
    pub(crate) session: &'a dyn SessionOps,
    /// The servo home.
    pub(crate) home: Option<&'a Path>,
    pub(crate) cancel: &'a CancellationToken,
}

impl Preparing<'_> {
    /// Prepare `workflow`, whose copy is in `folder`, and those that it runs, and get the
    /// prepared folder of each copy that has a `setup`.
    ///
    /// # Errors
    ///
    /// Why one of them is not prepared.
    pub(crate) async fn all(
        &self,
        workflow: &Workflow,
        folder: &Path,
    ) -> Result<BTreeMap<PathBuf, PathBuf>, Failed> {
        let mut prepared = BTreeMap::new();
        for wanted in prepares(workflow, folder) {
            let (ready, _) = self.one(&wanted).await?;
            prepared.insert(wanted.folder, ready);
        }
        Ok(prepared)
    }

    /// The prepared folder of `wanted`, and what its `setup` printed when that had to run.
    ///
    /// # Errors
    ///
    /// Why it is not prepared.
    pub(crate) async fn one(&self, wanted: &Prepares) -> Result<(PathBuf, Option<String>), Failed> {
        let shown = &wanted.shown;
        let refused = |error: io::Error| {
            Failed::new(format!("the folder of {shown} cannot be prepared: {error}"))
        };
        let home = self
            .home
            .ok_or_else(|| Failed::new("this session has no servo home to prepare a folder in"))?;
        let from = wanted.folder.clone();
        let digest = tokio::task::spawn_blocking(move || digest(&from));
        let digest = digest.await.map_err(io::Error::other);
        let digest = digest.and_then(|digest| digest).map_err(refused)?;
        let shelf = Shelf::open(home).map_err(refused)?;
        if let Some(ready) = shelf.ready(&digest) {
            return Ok((ready, None));
        }
        let _lock = self.alone(home, &digest).await?.map_err(refused)?;
        // Somebody else may have done it meanwhile.
        if let Some(ready) = shelf.ready(&digest) {
            return Ok((ready, None));
        }
        shelf.sweep();
        let own = shelf.anew(&digest, &wanted.folder).map_err(refused)?;
        let done = self.run(wanted, &own).await;
        let done = done.and_then(|said| Ok((shelf.finish(&digest).map_err(refused)?, Some(said))));
        if done.is_err() {
            let _ = fs::remove_dir_all(own);
        }
        done
    }

    /// Hold off everybody else who prepares the folder `digest`.
    async fn alone(&self, home: &Path, digest: &str) -> Result<io::Result<File>, Failed> {
        // A few files for all folders, since one that somebody waits for cannot be removed.
        let locks = home.join(LOCKS_DIR);
        let name = format!("{ID}-{}.lock", digest.get(..2).unwrap_or(digest));
        let opened = fs::create_dir_all(&locks).and_then(|()| {
            let mut options = File::options();
            options.create(true).truncate(false).write(true);
            options.open(locks.join(name))
        });
        let file = match opened {
            Ok(file) => file,
            Err(error) => return Ok(Err(error)),
        };
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Ok(file)),
                Err(TryLockError::Error(error)) => return Ok(Err(error)),
                Err(TryLockError::WouldBlock) => {}
            }
            tokio::select! {
                () = self.cancel.cancelled() => return Err(Failed::new("it was called off")),
                () = tokio::time::sleep(LOOK) => {}
            }
        }
    }

    async fn run(&self, wanted: &Prepares, own: &Path) -> Result<String, Failed> {
        let shown = &wanted.shown;
        let files = own.join(FILES);
        let line = PluginLine::new(
            ID,
            script_line(&wanted.line, &files),
            format!("The setup of the workflow {shown}"),
            own,
            TIME_LIMIT,
        );
        let ran = self
            .session
            .run_line(line.with_dir(Some(files)), self.cancel)
            .await;
        let failed = |why: &str, said: Option<String>| Failed {
            why: format!("the setup of {shown} {why}"),
            said: said.filter(|said| !said.is_empty()),
        };
        let ran = match ran {
            Ok(LineOutcome::Ran(ran)) => ran,
            Ok(LineOutcome::Refused(why)) => {
                return Err(failed("was not allowed to run", Some(why)));
            }
            Ok(_) => return Err(failed("was called off", None)),
            Err(error) => return Err(failed("did not run", Some(error.message().to_owned()))),
        };
        let said = output(&ran);
        if let Some(why) = &ran.stopped {
            return Err(failed(&format!("was stopped: {why}"), Some(said)));
        }
        match (ran.status.success(), ran.status.code, ran.status.signal) {
            (true, ..) => Ok(said),
            (_, Some(code), _) => Err(failed(&format!("exited with code {code}"), Some(said))),
            (_, _, Some(signal)) => {
                Err(failed(&format!("was ended by signal {signal}"), Some(said)))
            }
            _ => Err(failed("did not end by itself", Some(said))),
        }
    }
}

/// The folder that has all prepared ones.
struct Shelf(PathBuf);

impl Shelf {
    fn open(home: &Path) -> io::Result<Self> {
        let shelf = home.join(CACHE_DIR).join(ID);
        fs::create_dir_all(&shelf)?;
        // Real, because the sandbox knows a folder by its real path.
        fs::canonicalize(shelf).map(Self)
    }

    /// What says that the folder `digest` is complete. It is beside it, where a `setup` cannot
    /// write.
    fn mark(&self, digest: &str) -> PathBuf {
        self.0.join(format!("{digest}.done"))
    }

    /// The files in the folder `digest`, when they are complete. It counts as used then.
    fn ready(&self, digest: &str) -> Option<PathBuf> {
        let files = self.0.join(digest).join(FILES);
        let mark = File::options().write(true).open(self.mark(digest)).ok()?;
        if !is_folder(&files) {
            return None;
        }
        // Only for when it is removed.
        let _ = mark.set_times(FileTimes::new().set_modified(SystemTime::now()));
        Some(files)
    }

    /// Make the folder `digest` anew, with the files in `from`.
    fn anew(&self, digest: &str, from: &Path) -> io::Result<PathBuf> {
        self.remove(digest)?;
        let own = self.0.join(digest);
        fs::create_dir(&own)?;
        let from = Place::of_run(from)?;
        let files = Place::of_new(&own.join(FILES));
        // What the session may not read was left out when it was copied for the run.
        copy(&from, &files, &Closed::default()).map_err(io::Error::other)?;
        Ok(own)
    }

    fn finish(&self, digest: &str) -> io::Result<PathBuf> {
        let files = self.0.join(digest).join(FILES);
        if !is_folder(&files) {
            return Err(io::Error::other("its files are gone"));
        }
        File::create(self.mark(digest))?;
        Ok(files)
    }

    fn remove(&self, digest: &str) -> io::Result<()> {
        // First, so that half a folder never counts as a whole one.
        for removed in [
            fs::remove_file(self.mark(digest)),
            fs::remove_dir_all(self.0.join(digest)),
        ] {
            if let Err(error) = removed
                && error.kind() != io::ErrorKind::NotFound
            {
                return Err(error);
            }
        }
        Ok(())
    }

    /// Remove the folders that nothing has used for long.
    fn sweep(&self) {
        let Ok(entries) = fs::read_dir(&self.0) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let digest = match name.strip_suffix(".done") {
                Some(digest) => digest,
                // One that was never completed has no mark that says when it was used.
                None if !self.mark(name).exists() => name,
                None => continue,
            };
            let used = entry.metadata().and_then(|about| about.modified()).ok();
            let unused = used.and_then(|used| used.elapsed().ok());
            if unused.is_some_and(|unused| unused > KEPT_FOR) {
                // It is tried again the next time.
                let _ = self.remove(digest);
            }
        }
    }
}

fn is_folder(at: &Path) -> bool {
    at.symlink_metadata().is_ok_and(|about| about.is_dir())
}

/// What stands for the files in `folder` and the version of Servo.
fn digest(folder: &Path) -> io::Result<String> {
    let mut digest = Sha256::new();
    folder::add(&mut digest, env!("CARGO_PKG_VERSION").as_bytes());
    folder::digest(&Place::of_run(folder)?, &mut digest)?;
    Ok(folder::hex(digest))
}

/// Everything that a `setup` printed.
fn output(ran: &LineRan) -> String {
    let parts = [ran.stdout.trim_end(), ran.stderr.trim_end()];
    let parts: Vec<_> = parts.into_iter().filter(|part| !part.is_empty()).collect();
    parts.join("\n")
}

#[cfg(test)]
mod tests;
