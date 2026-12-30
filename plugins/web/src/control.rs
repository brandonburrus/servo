//! How a second `servo web` reaches the one that runs: a socket in its folder, which only the
//! owner can open and no command in the sandbox can reach.

use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};

use crate::server::Web;

const SOCKET: &str = "control.sock";
/// How long either side has to say its part.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long an answer can be.
const SAID_MOST: u64 = 4096;

/// How a browser gets in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    /// Where the page is, such as `http://localhost:5470`.
    pub address: String,
    /// A new code, which works once.
    pub code: String,
}

/// Listens for another `servo web`.
#[derive(Debug)]
pub struct Control {
    socket: PathBuf,
    on: UnixListener,
}

impl Control {
    /// Listen in the folder of the browsers. Whoever does has it for themselves already, since
    /// [`Web::new`] lets nobody else in, so a socket that is there is a dead one's.
    ///
    /// # Errors
    ///
    /// When the socket cannot be made, such as when the path of the folder is too long for one.
    pub fn listen(folder: &Path) -> io::Result<Self> {
        let socket = folder.join(SOCKET);
        match fs::remove_file(&socket) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let on = UnixListener::bind(&socket)?;
        let made = Self { socket, on };
        // The folder is closed to others. This holds by itself.
        fs::set_permissions(&made.socket, Permissions::from_mode(0o600))?;
        Ok(made)
    }

    /// Give a new link to each that asks, until this is dropped.
    pub async fn serve(&self, web: Arc<Web>, address: &str) {
        let Ok(owner) = fs::metadata(&self.socket).map(|it| it.uid()) else {
            return;
        };
        loop {
            let Ok((mut asks, _)) = self.on.accept().await else {
                // Too many files are open, which passes.
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            if asks.peer_cred().map(|it| it.uid()).ok() != Some(owner) {
                continue;
            }
            let Ok(code) = web.code() else {
                continue;
            };
            let address = address.to_owned();
            let Ok(link) = serde_json::to_vec(&Link { address, code }) else {
                continue;
            };
            let _ = tokio::time::timeout(PATIENCE, asks.write_all(&link)).await;
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket);
    }
}

/// Ask the `servo web` that runs for a link.
///
/// # Errors
///
/// When none answers, or not in a way that is understood.
pub async fn ask(folder: &Path) -> io::Result<Link> {
    let asked = async {
        let web = UnixStream::connect(folder.join(SOCKET)).await?;
        let mut said = Vec::new();
        web.take(SAID_MOST).read_to_end(&mut said).await?;
        serde_json::from_slice(&said).map_err(io::Error::from)
    };
    tokio::time::timeout(PATIENCE, asked)
        .await
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn web(folder: &Path) -> Arc<Web> {
        let pipe = Box::new(|| tokio::io::duplex(1).0);
        Arc::new(Web::new(folder, &[], pipe, |_| {}).expect("a server"))
    }

    #[tokio::test]
    async fn a_second_one_gets_a_new_link_and_then_nobody_is_there() {
        let home = tempfile::tempdir().expect("a folder");
        ask(home.path()).await.expect_err("nobody is there");
        let web = web(home.path());
        let control = Control::listen(home.path()).expect("a socket");
        let mode = fs::metadata(&control.socket).expect("it is there").mode();
        assert_eq!(mode & 0o777, 0o600);
        let first = web.code().expect("a code");
        let asked = tokio::select! {
            asked = ask(home.path()) => asked.expect("a link"),
            () = control.serve(Arc::clone(&web), "http://localhost:1") => unreachable!(),
        };
        assert_eq!(asked.address, "http://localhost:1");
        assert_ne!(asked.code, first);
        drop(control);
        ask(home.path()).await.expect_err("it is over");
    }

    #[tokio::test]
    async fn what_a_dead_one_left_is_replaced() {
        let home = tempfile::tempdir().expect("a folder");
        drop(UnixListener::bind(home.path().join(SOCKET)).expect("a socket"));
        assert!(home.path().join(SOCKET).exists());
        Control::listen(home.path()).expect("its own");
    }
}
