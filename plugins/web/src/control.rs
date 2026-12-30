//! How a second `servo web` reaches the one that runs: a socket in its folder, which only the
//! owner can open and no command in the sandbox can reach.

use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};

use crate::browsers::Browsers;
use crate::password::Password;
use crate::server::{Seen, Web, seen};

const SOCKET: &str = "control.sock";
/// How long either side has to say its part.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long what either says can be.
const SAID_MOST: u64 = 256 * 1024;

/// How a browser gets in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    /// Where the page is, such as `http://localhost:5470`.
    pub address: String,
    /// A new code, which works once.
    pub code: String,
}

/// What a terminal wants of the web interface.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    Link,
    Status,
    /// Set the password, or take it away.
    Password(Option<Password>),
    /// Sign out the browsers with these IDs, and those they let in.
    Forget(Vec<String>),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Link(Link),
    Status {
        /// Where the page is, while one runs.
        address: Option<String>,
        has_password: bool,
        browsers: Vec<Seen>,
    },
    /// How many browsers it was about.
    Done(usize),
    Failed(String),
}

impl Reply {
    fn of(done: io::Result<usize>) -> Self {
        done.map_or_else(|error| Self::Failed(error.to_string()), Self::Done)
    }
}

/// Have the web interface that keeps its browsers in `folder` do as `request` says: the server
/// that runs, or this process when there is none.
///
/// # Errors
///
/// When the folder cannot be read, or the one that runs does not answer in a way that is
/// understood. A link without a server is [`io::ErrorKind::NotFound`].
pub async fn tell(folder: &Path, request: Request) -> io::Result<Reply> {
    let browsers = match Browsers::open(folder) {
        Ok(browsers) => browsers,
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
            return ask(folder, &request).await;
        }
        Err(error) => return Err(error),
    };
    let now = SystemTime::now();
    Ok(match request {
        Request::Link => return Err(io::ErrorKind::NotFound.into()),
        Request::Status => Reply::Status {
            address: None,
            has_password: browsers.has_password(),
            browsers: seen(browsers.list(now), "", &|_| false),
        },
        Request::Password(password) => Reply::of(browsers.set_password(password, now)),
        Request::Forget(all) => Reply::of(
            all.iter()
                .map(|it| browsers.forget(it).map(|gone| gone.len()))
                .sum(),
        ),
    })
}

fn answer(web: &Web, address: &str, request: Request) -> Reply {
    match request {
        Request::Link => match web.code() {
            Ok(code) => Reply::Link(Link {
                address: address.to_owned(),
                code,
            }),
            Err(error) => Reply::Failed(error.to_string()),
        },
        Request::Status => Reply::Status {
            address: Some(address.to_owned()),
            has_password: web.has_password(),
            browsers: web.known(""),
        },
        Request::Password(password) => Reply::of(web.set_password(password)),
        Request::Forget(all) => Reply::of(all.iter().map(|it| web.forget(it)).sum()),
    }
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

    /// Do what each that connects asks for, until this is dropped.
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
            let (web, address) = (Arc::clone(&web), address.to_owned());
            // One that says nothing keeps nobody else waiting.
            tokio::spawn(tokio::time::timeout(PATIENCE, async move {
                let request = hear(&mut asks).await?;
                let answers = move || answer(&web, &address, request);
                let reply = tokio::task::spawn_blocking(answers).await?;
                say(&mut asks, &reply).await
            }));
        }
    }
}

/// Send `what` whole, and nothing more after it.
async fn say(to: &mut UnixStream, what: &impl Serialize) -> io::Result<()> {
    to.write_all(&serde_json::to_vec(what)?).await?;
    to.shutdown().await
}

async fn hear<T: DeserializeOwned>(from: &mut UnixStream) -> io::Result<T> {
    let mut said = Vec::new();
    from.take(SAID_MOST).read_to_end(&mut said).await?;
    Ok(serde_json::from_slice(&said)?)
}

impl Drop for Control {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket);
    }
}

async fn ask(folder: &Path, request: &Request) -> io::Result<Reply> {
    let asked = async {
        let mut web = UnixStream::connect(folder.join(SOCKET)).await?;
        say(&mut web, request).await?;
        hear(&mut web).await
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

    /// Tell the one that runs `requests`, and give its replies.
    async fn told(home: &Path, web: &Arc<Web>, requests: Vec<Request>) -> Vec<Reply> {
        let control = Control::listen(home).expect("a socket");
        let mode = fs::metadata(&control.socket).expect("it is there").mode();
        assert_eq!(mode & 0o777, 0o600);
        let serving = control.serve(Arc::clone(web), "http://localhost:1");
        let telling = async {
            let mut replies = Vec::new();
            for it in requests {
                replies.push(tell(home, it).await.expect("a reply"));
            }
            replies
        };
        tokio::select! {
            replies = telling => replies,
            () = serving => unreachable!(),
        }
    }

    #[tokio::test]
    async fn the_one_that_runs_is_told() {
        let home = tempfile::tempdir().expect("a folder");
        let web = web(home.path());
        let first = web.code().expect("a code");
        let password = Password::with("correct horse", 10).expect("random bytes");
        let requests = vec![
            Request::Link,
            Request::Password(Some(password)),
            Request::Forget(vec!["none".into()]),
            Request::Status,
        ];
        let replies = told(home.path(), &web, requests).await;
        let [Reply::Link(link), Reply::Done(0), Reply::Done(0), status] = &replies[..] else {
            panic!("{replies:?}");
        };
        assert_eq!(link.address, "http://localhost:1");
        assert_ne!(link.code, first);
        assert!(web.has_password());
        let Reply::Status {
            address,
            has_password: true,
            browsers,
        } = status
        else {
            panic!("{status:?}");
        };
        assert_eq!(address.as_deref(), Some("http://localhost:1"));
        assert!(browsers.is_empty());
        let hangs = tell(home.path(), Request::Link).await;
        hangs.expect_err("it has the browsers, and does not listen any more");
    }

    #[tokio::test]
    async fn without_one_that_runs_it_is_done_here() {
        let home = tempfile::tempdir().expect("a folder");
        let password = Password::with("correct horse", 10).expect("random bytes");
        let done = tell(home.path(), Request::Password(Some(password))).await;
        assert!(matches!(done, Ok(Reply::Done(0))));
        let status = tell(home.path(), Request::Status).await;
        let Ok(Reply::Status {
            address: None,
            has_password: true,
            ..
        }) = status
        else {
            panic!("{status:?}");
        };
        let link = tell(home.path(), Request::Link).await;
        assert_eq!(
            link.expect_err("nobody is there").kind(),
            io::ErrorKind::NotFound
        );
    }

    #[tokio::test]
    async fn what_a_dead_one_left_is_replaced() {
        let home = tempfile::tempdir().expect("a folder");
        drop(UnixListener::bind(home.path().join(SOCKET)).expect("a socket"));
        assert!(home.path().join(SOCKET).exists());
        Control::listen(home.path()).expect("its own");
    }
}
