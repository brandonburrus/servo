//! Fetching the files voice input needs, once, and knowing that they are whole.
//!
//! What a file is was fixed when Servo was built: where it comes from, how long it is, and
//! its SHA-256. It is written under another name and takes its own only once all of that
//! holds, so a file under its own name is one that was checked.

use std::fmt::Write as _;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use futures::StreamExt;
use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use reqwest::header::{CONTENT_RANGE, RANGE};
use reqwest::{Client, Response, StatusCode};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt as _;

use crate::helper::{IN_USE, TURN};

/// How often a terminal that waits for another one's download looks again.
const LOOK_AGAIN: Duration = Duration::from_millis(200);

/// How long a server may say nothing before the download is given up.
const SILENCE: Duration = Duration::from_secs(30);

/// A file to fetch, as it was when Servo was built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Artifact {
    /// Its name in the directory the files go to. For an archive it is the folder inside,
    /// which is the only thing in it.
    pub(crate) name: String,
    /// Where it is, at a revision that does not change.
    pub(crate) url: String,
    pub(crate) bytes: u64,
    /// In lower case hex.
    pub(crate) sha256: String,
    /// Whether it is a `.tar.gz` to unpack.
    pub(crate) archive: bool,
}

/// How far a download is, for whoever draws it.
#[derive(Debug, Default)]
pub(crate) struct Progress {
    done: AtomicU64,
}

impl Progress {
    /// How much of `total` bytes is here, in whole percent. It says 100 only at the end.
    pub(crate) fn percent(&self, total: u64) -> u64 {
        let done = self.done.load(Ordering::Relaxed).min(total);
        (done * 100).checked_div(total).unwrap_or(100)
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.done.load(Ordering::Relaxed)
    }

    fn set(&self, bytes: u64) {
        self.done.store(bytes, Ordering::Relaxed);
    }
}

/// Why the files are not here.
#[derive(Debug)]
pub(crate) enum FetchError {
    /// The server was not reached, or stopped answering. What arrived is kept.
    Network(String),
    /// The server answered with something else than the file.
    Refused(StatusCode),
    /// The file is not the one Servo was built for, and was deleted.
    Changed(String),
    /// The file could not be written.
    Disk(io::Error),
}

impl From<io::Error> for FetchError {
    fn from(error: io::Error) -> Self {
        Self::Disk(error)
    }
}

impl From<reqwest::Error> for FetchError {
    fn from(error: reqwest::Error) -> Self {
        // The cause says what went wrong; the outer error only says that something did.
        let error = error.without_url();
        let mut said = error.to_string();
        let mut cause = std::error::Error::source(&error);
        while let Some(inner) = cause {
            let _ = write!(said, ": {inner}");
            cause = inner.source();
        }
        Self::Network(said)
    }
}

/// The directory the files are in.
#[derive(Clone, Debug)]
pub(crate) struct Store {
    dir: PathBuf,
}

impl Store {
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub(crate) fn path(&self, artifact: &Artifact) -> PathBuf {
        self.dir.join(&artifact.name)
    }

    /// Whether every file is here. Only their lengths are looked at: they were checked
    /// before they took their names, and this is asked on a keypress.
    pub(crate) fn has(&self, artifacts: &[Artifact]) -> bool {
        artifacts.iter().all(|artifact| {
            std::fs::metadata(self.path(artifact)).is_ok_and(|found| match artifact.archive {
                true => found.is_dir(),
                false => found.is_file() && found.len() == artifact.bytes,
            })
        })
    }

    /// Fetch what is missing of `artifacts`, going on from where an earlier try stopped.
    ///
    /// One terminal fetches at a time. Another waits here, and then finds the files.
    pub(crate) async fn fetch(
        &self,
        client: &Client,
        artifacts: &[Artifact],
        progress: &Progress,
    ) -> Result<(), FetchError> {
        tokio::fs::create_dir_all(&self.dir).await?;
        let _alone = self.lock(".lock").await?;
        let mut before = 0;
        for artifact in artifacts {
            if !self.has(std::slice::from_ref(artifact)) {
                self.fetch_one(client, artifact, before, progress).await?;
            }
            before += artifact.bytes;
            progress.set(before);
        }
        Ok(())
    }

    /// Held until it is dropped, or this process ends however it ends.
    pub(crate) async fn lock(&self, name: &str) -> Result<Flock<std::fs::File>, FetchError> {
        let mut file = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join(name))?;
        loop {
            match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
                Ok(lock) => return Ok(lock),
                Err((back, Errno::EWOULDBLOCK | Errno::EINTR)) => file = back,
                Err((_, errno)) => return Err(io::Error::from(errno).into()),
            }
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    }

    /// Whether somebody holds the lock `name` now.
    pub(crate) fn is_held(&self, name: &str) -> bool {
        std::fs::File::open(self.dir.join(name)).is_ok_and(|file| {
            matches!(
                Flock::lock(file, FlockArg::LockSharedNonblock),
                Err((_, Errno::EWOULDBLOCK))
            )
        })
    }

    /// Delete all of it, and say how many bytes that was. A download that runs is
    /// [`WouldBlock`](io::ErrorKind::WouldBlock), and a helper that stays is
    /// [`ResourceBusy`](io::ErrorKind::ResourceBusy).
    pub(crate) fn remove(&self) -> io::Result<u64> {
        let lock = match std::fs::File::options()
            .write(true)
            .open(self.dir.join(".lock"))
        {
            Ok(lock) => lock,
            // Nothing was ever fetched.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        };
        let _alone = Flock::lock(lock, FlockArg::LockExclusiveNonblock)
            .map_err(|(_, errno)| io::Error::from(errno))?;
        let _quiet = self.take_in_use()?;
        let bytes = size(&self.dir)?;
        std::fs::remove_dir_all(&self.dir)?;
        Ok(bytes)
    }

    /// Take the lock a helper holds, waiting for one that is about to end.
    fn take_in_use(&self) -> io::Result<Flock<std::fs::File>> {
        let mut file = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join(IN_USE))?;
        let since = Instant::now();
        loop {
            match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
                Ok(lock) => return Ok(lock),
                Err((back, Errno::EWOULDBLOCK | Errno::EINTR)) if since.elapsed() < TURN => {
                    file = back;
                }
                Err((_, Errno::EWOULDBLOCK)) => return Err(io::ErrorKind::ResourceBusy.into()),
                Err((_, errno)) => return Err(errno.into()),
            }
            std::thread::sleep(LOOK_AGAIN);
        }
    }

    async fn fetch_one(
        &self,
        client: &Client,
        artifact: &Artifact,
        before: u64,
        progress: &Progress,
    ) -> Result<(), FetchError> {
        let part = self.dir.join(format!("{}.part", artifact.name));
        let (mut hash, mut have) = hashed(&part).await?;
        if have > artifact.bytes {
            (hash, have) = (Sha256::new(), 0);
        }
        progress.set(before + have);
        if have < artifact.bytes {
            let mut asked = client.get(&artifact.url);
            if have > 0 {
                asked = asked.header(RANGE, format!("bytes={have}-"));
            }
            let answer = quiet(asked.send()).await??;
            match answer.status() {
                StatusCode::PARTIAL_CONTENT if have > 0 && continues(&answer, have) => {}
                // The server sends the whole of it, whatever it was asked for.
                StatusCode::OK => (hash, have) = (Sha256::new(), 0),
                status => return Err(FetchError::Refused(status)),
            }
            let mut file = tokio::fs::File::options()
                .create(true)
                .write(true)
                .truncate(have == 0)
                .append(false)
                .open(&part)
                .await?;
            file.set_len(have).await?;
            tokio::io::AsyncSeekExt::seek(&mut file, io::SeekFrom::Start(have)).await?;
            let mut body = answer.bytes_stream();
            while let Some(chunk) = quiet(body.next()).await? {
                let chunk = chunk?;
                have += chunk.len() as u64;
                if have > artifact.bytes {
                    drop(file);
                    return Err(self.changed(artifact, &part).await);
                }
                file.write_all(&chunk).await?;
                hash.update(&chunk);
                progress.set(before + have);
            }
            file.flush().await?;
            file.sync_all().await?;
            if have < artifact.bytes {
                return Err(FetchError::Network(
                    "the server closed the connection early".to_owned(),
                ));
            }
        }
        if hex(&hash.finalize()) != artifact.sha256 {
            return Err(self.changed(artifact, &part).await);
        }
        let there = self.path(artifact);
        if artifact.archive {
            let name = artifact.name.clone();
            tokio::task::spawn_blocking(move || unpack(&part, &name, &there))
                .await
                .map_err(io::Error::other)??;
        } else {
            tokio::fs::rename(&part, there).await?;
        }
        Ok(())
    }

    async fn changed(&self, artifact: &Artifact, part: &Path) -> FetchError {
        match tokio::fs::remove_file(part).await {
            Ok(()) => FetchError::Changed(artifact.name.clone()),
            Err(error) => FetchError::Disk(error),
        }
    }
}

/// `waited`, unless the server says nothing for too long.
async fn quiet<T>(waited: impl Future<Output = T>) -> Result<T, FetchError> {
    tokio::time::timeout(SILENCE, waited)
        .await
        .map_err(|_| FetchError::Network("the server stopped answering".to_owned()))
}

/// Whether the server goes on from byte `have`, rather than from one it chose.
fn continues(answer: &Response, have: u64) -> bool {
    answer
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|range| range.to_str().ok())
        .is_some_and(|range| range.starts_with(&format!("bytes {have}-")))
}

/// The hash of what an earlier try left at `path`, and how much that is.
async fn hashed(path: &Path) -> io::Result<(Sha256, u64)> {
    let path = path.to_owned();
    let read = move || {
        let mut hash = Sha256::new();
        let mut file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((hash, 0)),
            Err(error) => return Err(error),
        };
        let mut buffer = vec![0; 1 << 20];
        let mut have = 0;
        loop {
            match file.read(&mut buffer)? {
                0 => return Ok((hash, have)),
                read => {
                    hash.update(&buffer[..read]);
                    have += read as u64;
                }
            }
        }
    };
    tokio::task::spawn_blocking(read)
        .await
        .map_err(io::Error::other)?
}

/// How many bytes the files under `dir` hold.
fn size(dir: &Path) -> io::Result<u64> {
    let mut bytes = 0;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let found = entry.metadata()?;
        bytes += match found.is_dir() {
            true => size(&entry.path())?,
            false => found.len(),
        };
    }
    Ok(bytes)
}

/// Unpack `archive`, and move the folder `name` in it to `there`, whole or not at all.
fn unpack(archive: &Path, name: &str, there: &Path) -> io::Result<()> {
    let aside = there.with_file_name(format!("{name}.unpacked"));
    match std::fs::remove_dir_all(&aside) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let file = io::BufReader::new(std::fs::File::open(archive)?);
    tar::Archive::new(flate2::read::GzDecoder::new(file)).unpack(&aside)?;
    std::fs::rename(aside.join(name), there)?;
    std::fs::remove_dir_all(&aside)?;
    std::fs::remove_file(archive)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

#[cfg(test)]
mod tests;
