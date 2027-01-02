//! `gh` in the sandbox, with the owner's login kept outside of it.
//!
//! No command can read the login. So each session has a socket that the sandbox lets its
//! commands connect to, and a config that has `gh` send everything there. What listens there is
//! here: it looks at each request, adds the login, and hands GitHub's answer back. What a
//! command may ask is in [`allowed`].

use std::collections::VecDeque;
use std::fs;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use reqwest::{Client, Response, StatusCode, Url, redirect};
use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::helpers::git::HostGit;
use servo_agent_plugin_sdk::helpers::program::Limits;
use servo_agent_plugin_sdk::{Denial, Passage, PassageEnd, PassageKeeper, PassagePlace};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{OnceCell, Semaphore, oneshot};

use crate::account::Account;
use crate::gh::Gh;
use crate::repository::{GITHUB, Repository, remote_of};
use allowed::{GRAPHQL, Needs, Ours, Refusal, Way};
use http::Request;

mod allowed;
mod graphql;
mod http;

/// What a refusal is called in a question to the owner.
const CHANGE: &str = "github-change";
/// How long a command may take to send a request.
const SENDING: Duration = Duration::from_secs(60);
const CONNECTING: Duration = Duration::from_secs(10);
/// The longest wait for the next piece of an answer.
const WAITING: Duration = Duration::from_secs(120);
/// How long git may take to read a setting, and `gh` to give its login.
const ASKING: Duration = Duration::from_secs(5);
/// How long a login is used before it is asked for again, since the owner can sign in to
/// another account.
const LOGIN_LASTS: Duration = Duration::from_secs(60);
/// The requests that are looked at together.
const AT_ONCE: usize = 16;
/// The refusals that are remembered.
const REFUSALS_MAX: usize = 64;
/// The largest GraphQL request, in bytes.
const QUERY_MAX: usize = 1024 * 1024;

/// The headers of a request that are handed on. Another one could have GitHub take the request
/// for something else than what was looked at.
const HANDED_ON: [&str; 9] = [
    "accept",
    "content-type",
    "graphql-features",
    "if-modified-since",
    "if-none-match",
    "range",
    "time-zone",
    "user-agent",
    "x-github-api-version",
];

/// The variables with which a command says that it goes to GitHub by itself.
const OWN_WAY: [&str; 6] = [
    "GH_CONFIG_DIR",
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_HOST",
    "GH_ENTERPRISE_TOKEN",
    "GIT_CONFIG_COUNT",
];

/// Opens the way for the commands of a session.
#[derive(Clone, Debug)]
pub(crate) struct Relay {
    pub(crate) gh: Gh,
    pub(crate) account: Account,
    /// The project.
    pub(crate) folder: PathBuf,
    /// The repository that its config names.
    pub(crate) named: Option<Repository>,
}

impl PassageKeeper for Relay {
    fn open(&self, place: PassagePlace) -> Option<Passage> {
        self.open_to(place, None)
    }
}

impl Relay {
    /// With GitHub `at` another address, for tests.
    fn open_to(&self, place: PassagePlace, at: Option<Url>) -> Option<Passage> {
        self.gh.is_there(&self.folder).ok()?;
        let PassagePlace {
            listener,
            socket,
            folder,
            read_only,
            ..
        } = place;
        tidy(&folder, &socket);
        let config = folder.join(socket.file_stem()?);
        write_config(&config, &socket, &of_owner()).ok()?;
        let mut env = vec![("GH_CONFIG_DIR".to_owned(), config.to_str()?.to_owned())];
        if std::env::var_os("GIT_CONFIG_COUNT").is_none() {
            env.extend(self.git_login());
        }

        let refused: Arc<Mutex<VecDeque<(Instant, Denial)>>> = Arc::default();
        let (stop, stopped) = oneshot::channel::<()>();
        let end = End {
            refused: Arc::clone(&refused),
            stop: Some(stop),
            config,
            socket: socket.clone(),
        };
        let desk = Desk {
            relay: self.clone(),
            read_only,
            at,
            uid: fs::metadata(&socket).ok()?.uid(),
            client: client()?,
            repositories: OnceCell::new(),
            login: tokio::sync::Mutex::default(),
            refused,
        };
        // The config that says where they are is not writable in the sandbox, and it is read
        // before the first command.
        let serves = async move {
            tokio::select! {
                () = desk.serve(listener) => {}
                _ = stopped => {}
            }
        };
        let does = move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            if let Ok(runtime) = runtime {
                runtime.block_on(serves);
            }
        };
        let thread = std::thread::Builder::new().name("github-relay".to_owned());
        thread.spawn(does).ok()?;
        let unless = OWN_WAY.map(str::to_owned).to_vec();
        Some(
            Passage::new(socket)
                .with_env(env)
                .with_unless(unless)
                .held_open_by(Arc::new(end)),
        )
    }

    /// The variables that leave git its own way to a login, when it asks `gh` for one. The config
    /// of the session has none to give, and nobody would be asked about the one of the owner.
    fn git_login(&self) -> Vec<(String, String)> {
        // Starting git takes a while, and over SSH no helper is asked.
        if matches!(remote_of(&self.folder), Ok(url) if !url.as_deref().is_some_and(is_https)) {
            return Vec::new();
        }
        let address = format!("https://{GITHUB}");
        let args = ["config", "--get-urlmatch", "credential.helper", &address];
        let limits = Limits::new(ASKING).with_stdout(16 * 1024);
        let ran = HostGit::at(&self.folder).run(args, &[], limits).ok();
        let helper = ran.and_then(servo_agent_plugin_sdk::helpers::program::Ran::text);
        let helper = helper.as_deref().map(str::trim);
        let asks_gh = |helper: &&str| helper.ends_with("gh auth git-credential");
        let Some(helper) = helper.and_then(|it| it.strip_prefix('!')).filter(asks_gh) else {
            return Vec::new();
        };
        let key = format!("credential.{address}.helper");
        [
            ("GIT_CONFIG_COUNT", "2".to_owned()),
            // An empty one leaves out those before it.
            ("GIT_CONFIG_KEY_0", key.clone()),
            ("GIT_CONFIG_VALUE_0", String::new()),
            ("GIT_CONFIG_KEY_1", key),
            (
                "GIT_CONFIG_VALUE_1",
                format!("!env -u GH_CONFIG_DIR {}", helper.trim()),
            ),
        ]
        .map(|(name, value)| (name.to_owned(), value))
        .to_vec()
    }
}

fn is_https(url: &str) -> bool {
    url.starts_with("https:")
}

/// What is left here of sessions that ended badly goes.
fn tidy(folder: &Path, socket: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let of = socket
            .with_file_name(entry.file_name())
            .with_extension("sock");
        if !of.exists() {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// How the owner's `gh` has git talk to GitHub, if it says so.
fn of_owner() -> Option<String> {
    let set = |name: &str| std::env::var_os(name).filter(|it| !it.is_empty());
    let folder = set("GH_CONFIG_DIR").map(PathBuf::from).or_else(|| {
        let config = set("XDG_CONFIG_HOME").map(PathBuf::from);
        let config = config.or_else(|| Some(PathBuf::from(set("HOME")?).join(".config")))?;
        Some(config.join("gh"))
    })?;
    ["hosts.yml", "config.yml"].iter().find_map(|file| {
        let text = fs::read_to_string(folder.join(file)).ok()?;
        protocol_in(&text).map(str::to_owned)
    })
}

fn protocol_in(config: &str) -> Option<&str> {
    let values = config.lines().filter_map(|line| {
        let value = line.trim().strip_prefix("git_protocol:")?;
        Some(value.trim().trim_matches('"'))
    });
    values.into_iter().find(|it| ["ssh", "https"].contains(it))
}

/// Write what sends `gh` to `socket`, with something that it takes for a login.
fn write_config(folder: &Path, socket: &Path, protocol: &Option<String>) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true).mode(0o700).create(folder)?;
    // JSON is YAML too, which settles how the path is quoted.
    let mut config = json!({
        "version": "1",
        "http_unix_socket": socket.display().to_string(),
        "prompt": "disabled",
        "telemetry": "disabled",
    });
    let login = "the-owner";
    let none = "kept-by-servo";
    let mut host = json!({
        "user": login,
        "oauth_token": none,
        "users": { login: { "oauth_token": none } },
    });
    if let Some(protocol) = protocol {
        config["git_protocol"] = json!(protocol);
        host["git_protocol"] = json!(protocol);
    }
    fs::write(folder.join("config.yml"), config.to_string())?;
    fs::write(
        folder.join("hosts.yml"),
        json!({ GITHUB: host }).to_string(),
    )
}

fn client() -> Option<Client> {
    Client::builder()
        .connect_timeout(CONNECTING)
        .read_timeout(WAITING)
        .redirect(redirect::Policy::none())
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .build()
        .ok()
}

/// What the session holds of it. The rest ends with this.
struct End {
    refused: Arc<Mutex<VecDeque<(Instant, Denial)>>>,
    stop: Option<oneshot::Sender<()>>,
    config: PathBuf,
    socket: PathBuf,
}

impl PassageEnd for End {
    fn refused_since(&self, since: Instant) -> Vec<Denial> {
        let refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        let mut denials: Vec<Denial> = Vec::new();
        for (at, denial) in refused.iter() {
            if *at >= since && !denials.contains(denial) {
                denials.push(denial.clone());
            }
        }
        denials
    }
}

impl Drop for End {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let _ = fs::remove_file(&self.socket);
        let _ = fs::remove_dir_all(&self.config);
    }
}

/// A login, with who gave it and when.
type Login = Option<(String, Instant)>;

/// Answers the requests of one session.
struct Desk {
    relay: Relay,
    read_only: bool,
    at: Option<Url>,
    /// Whose commands are answered.
    uid: u32,
    client: Client,
    repositories: OnceCell<Vec<Repository>>,
    login: tokio::sync::Mutex<Login>,
    refused: Arc<Mutex<VecDeque<(Instant, Denial)>>>,
}

/// What a command is told in place of GitHub's answer.
enum Stop {
    Refused(Refusal),
    NoLogin,
    Unreachable,
}

impl From<Refusal> for Stop {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

impl Desk {
    async fn serve(self, listener: std::os::unix::net::UnixListener) {
        let listener = listener
            .set_nonblocking(true)
            .and_then(|()| UnixListener::from_std(listener));
        let Ok(listener) = listener else {
            return;
        };
        let desk = Arc::new(self);
        desk.repositories().await;
        let turns = Arc::new(Semaphore::new(AT_ONCE));
        while let Ok(turn) = Arc::clone(&turns).acquire_owned().await {
            let Ok((stream, _)) = listener.accept().await else {
                // Such as with no file left to open. It is not asked again at once.
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            let desk = Arc::clone(&desk);
            tokio::spawn(async move {
                // Whoever asked may be gone.
                let _ = desk.meet(stream).await;
                drop(turn);
            });
        }
    }

    /// The repositories that the project has as remotes, and the one that its config names.
    async fn repositories(&self) -> &[Repository] {
        let read = || async {
            let args = ["config", "--get-regexp", r"^remote\..*\.(push)?url$"];
            let limits = Limits::new(ASKING).with_stdout(256 * 1024);
            let git = HostGit::at(&self.relay.folder);
            let ran = git.run_async(args, Vec::new(), limits).await.ok();
            let text = ran.and_then(servo_agent_plugin_sdk::helpers::program::Ran::text);
            let mut all: Vec<Repository> = self.relay.named.iter().cloned().collect();
            for line in text.unwrap_or_default().lines() {
                // A name can hold a space, and an address that counts here cannot.
                let of = line.rsplit_once(' ').map(|(_, url)| url);
                all.extend(of.and_then(Repository::of_remote));
            }
            all.retain(Repository::is_on_github);
            all
        };
        self.repositories.get_or_init(read).await
    }

    async fn meet(&self, mut stream: UnixStream) -> std::io::Result<()> {
        if stream.peer_cred()?.uid() != self.uid {
            return Ok(());
        }
        let request = tokio::time::timeout(SENDING, http::read(&mut stream)).await;
        let Ok(Ok(request)) = request else {
            let (status, body) = self.told(&Stop::Refused(Refusal::Unclear)).await;
            return http::answer(&mut stream, status, &body).await;
        };
        let to_head = request.method == reqwest::Method::HEAD;
        match self.asked(request).await {
            Ok(response) => http::hand_on(&mut stream, response, to_head).await,
            Err(stop) => {
                self.remember(&stop);
                let (status, body) = self.told(&stop).await;
                http::answer(&mut stream, status, &body).await
            }
        }
    }

    async fn ours(&self) -> Ours<'_> {
        Ours {
            repositories: self.repositories().await,
            read_only: self.read_only,
        }
    }

    /// GitHub's answer to `request`, if it may be asked that.
    async fn asked(&self, mut request: Request) -> Result<Response, Stop> {
        let ours = self.ours().await;
        let way = allowed::way(&request.method, &request.host, &request.target, ours)?;
        if request.target == GRAPHQL {
            request.body = self.looked_through(&request.body, ours).await?;
            let json = HeaderValue::from_static("application/json");
            request.headers.insert("content-type", json);
        }
        let mut headers = HeaderMap::new();
        for name in HANDED_ON {
            if let Some(value) = request.headers.get(name) {
                headers.insert(name, value.clone());
            }
        }
        request.headers = headers;
        self.sent(&request, &way).await
    }

    /// The GraphQL request in `body` as it is passed on: written anew, so that GitHub reads
    /// what was looked at.
    async fn looked_through(&self, body: &[u8], ours: Ours<'_>) -> Result<Vec<u8>, Stop> {
        if body.len() > QUERY_MAX {
            return Err(Refusal::Unclear.into());
        }
        let body = serde_json::from_slice::<Map<String, Value>>(body);
        let body = body.map_err(|_| Refusal::Unclear)?;
        let query = body.get("query").and_then(Value::as_str);
        let query = query.ok_or(Refusal::Unclear)?;
        let none = Map::new();
        let variables = match body.get("variables") {
            None | Some(Value::Null) => &none,
            Some(Value::Object(variables)) => variables,
            Some(_) => return Err(Refusal::Unclear.into()),
        };
        if let Needs::Ids { change, ids } = allowed::query(query, variables, ours)? {
            self.are_ours(&ids, ours).await.map_err(|stop| match stop {
                // An id says nothing to the owner.
                Stop::Refused(Refusal::Elsewhere(id)) if !id.contains('/') => {
                    Refusal::Kind(change).into()
                }
                stop => stop,
            })?;
        }
        let mut kept = json!({ "query": query, "variables": variables });
        if let Some(name) = body.get("operationName").filter(|it| it.is_string()) {
            kept["operationName"] = name.clone();
        }
        Ok(kept.to_string().into_bytes())
    }

    async fn are_ours(&self, ids: &[String], ours: Ours<'_>) -> Result<(), Stop> {
        let request = Request {
            method: reqwest::Method::POST,
            target: GRAPHQL.to_owned(),
            host: allowed::API.to_owned(),
            headers: [("user-agent", "servo"), ("accept", "application/json")]
                .into_iter()
                .map(|(name, value)| {
                    let name = reqwest::header::HeaderName::from_static(name);
                    (name, HeaderValue::from_static(value))
                })
                .collect(),
            body: allowed::whose(ids, ours).to_string().into_bytes(),
        };
        let way = allowed::way(&request.method, &request.host, &request.target, ours)?;
        let answer = self.sent(&request, &way).await?;
        let answer = answer.bytes().await.map_err(|_| Stop::Unreachable)?;
        let answer = serde_json::from_slice(&answer).map_err(|_| Stop::Unreachable)?;
        Ok(allowed::are_ours(ids, &answer, ours)?)
    }

    async fn sent(&self, request: &Request, way: &Way) -> Result<Response, Stop> {
        if !way.is_signed {
            return self.send(request, way, None).await;
        }
        let login = self.login(None).await.ok_or(Stop::NoLogin)?;
        let answer = self.send(request, way, Some(&login)).await?;
        if answer.status() != StatusCode::UNAUTHORIZED {
            return Ok(answer);
        }
        // It ended before its time.
        match self.login(Some(&login)).await {
            Some(login) => self.send(request, way, Some(&login)).await,
            None => Ok(answer),
        }
    }

    async fn send(
        &self,
        request: &Request,
        way: &Way,
        login: Option<&str>,
    ) -> Result<Response, Stop> {
        let mut to = way.to.clone();
        if let Some(at) = &self.at {
            let mut there = at.clone();
            there.set_path(to.path());
            there.set_query(to.query());
            to = there;
        }
        let mut headers = request.headers.clone();
        if let Some(login) = login {
            let value = HeaderValue::from_str(&format!("Bearer {login}"));
            let mut value = value.map_err(|_| Stop::NoLogin)?;
            value.set_sensitive(true);
            headers.insert(AUTHORIZATION, value);
        }
        let asks = self.client.request(request.method.clone(), to);
        let mut asks = asks.headers(headers);
        if !request.body.is_empty() || request.method == reqwest::Method::POST {
            asks = asks.body(request.body.clone());
        }
        asks.send().await.map_err(|_| Stop::Unreachable)
    }

    /// The login of `gh`, or else the one of Servo. `refused` is one that GitHub did not take.
    async fn login(&self, refused: Option<&str>) -> Option<String> {
        let mut kept = self.login.lock().await;
        if let Some((login, since)) = kept.as_ref()
            && since.elapsed() < LOGIN_LASTS
            && refused != Some(login)
        {
            return Some(login.clone());
        }
        let of_gh = self.relay.gh.token(&self.relay.folder, GITHUB, ASKING);
        let of_gh = of_gh.await.filter(|login| refused != Some(login));
        let login = match of_gh {
            Some(login) => Some(login),
            None => self.relay.account.token(refused).await.ok().flatten(),
        };
        *kept = login.clone().map(|login| (login, Instant::now()));
        login
    }

    /// Keep what the owner can be asked about.
    fn remember(&self, stop: &Stop) {
        let (Stop::Refused(Refusal::Elsewhere(what)) | Stop::Refused(Refusal::Kind(what))) = stop
        else {
            return;
        };
        let mut refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        if refused.len() == REFUSALS_MAX {
            refused.pop_front();
        }
        refused.push_back((Instant::now(), Denial::new(CHANGE, what.clone())));
    }

    /// What a command is told, in the form that GitHub uses.
    async fn told(&self, stop: &Stop) -> (StatusCode, String) {
        const ALONE: &str = "Run this command by itself to ask the user.";
        let (status, message) = match stop {
            Stop::Refused(Refusal::Elsewhere(_)) => {
                let names = self.repositories().await.iter();
                let names: Vec<String> = names
                    .map(|Repository { owner, name, .. }| format!("{owner}/{name}"))
                    .collect();
                let only = match names.is_empty() {
                    true => {
                        "nothing on GitHub, because this project has no remote there".to_owned()
                    }
                    false => format!("only {} on GitHub", names.join(", ")),
                };
                let message = format!("In the sandbox, gh can change {only}. {ALONE}");
                (StatusCode::FORBIDDEN, message)
            }
            Stop::Refused(Refusal::Kind(_)) => (
                StatusCode::FORBIDDEN,
                format!("In the sandbox, gh cannot make this kind of change. {ALONE}"),
            ),
            Stop::Refused(Refusal::ReadOnly) => (
                StatusCode::FORBIDDEN,
                "gh can change nothing while the project is read-only.".to_owned(),
            ),
            Stop::Refused(Refusal::Nowhere) => (
                StatusCode::FORBIDDEN,
                "In the sandbox, gh cannot ask for this.".to_owned(),
            ),
            Stop::Refused(Refusal::Unclear) => (
                StatusCode::BAD_REQUEST,
                "Servo could not read this request, so it was not sent to GitHub.".to_owned(),
            ),
            Stop::NoLogin => (
                StatusCode::UNAUTHORIZED,
                "Neither gh nor Servo is signed in to GitHub.".to_owned(),
            ),
            Stop::Unreachable => (
                StatusCode::BAD_GATEWAY,
                "Servo could not reach GitHub.".to_owned(),
            ),
        };
        (status, json!({ "message": message }).to_string())
    }
}

#[cfg(test)]
mod tests;
