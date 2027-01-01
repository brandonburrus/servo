//! The owner's sign-in to GitHub, which Servo keeps itself.
//!
//! It is GitHub's device flow: Servo gets a code, the owner enters it on GitHub, and Servo is
//! given an access token and one to renew it with. Both are one value in the secret store.
//! They go to GitHub alone, and what this module says of a failure holds neither.

use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::{LOCKS_DIR, SecretStore, SecretValue, SecretsHandle};
use tokio::time::Instant;

use crate::api::{Api, Asked, name_of};
use crate::gh::{Gh, Problem};
use crate::renewing::beside;
use crate::repository::GITHUB;

/// The secret that holds the sign-in. `servo secret set` refuses the name.
const SECRET: &str = "github/github.com";
/// Where the owner enters the code. No other address is ever shown.
const ENTERED_AT: &str = "https://github.com/login/device";
/// Where GitHub gives tokens.
const RENEWS_AT: &str = "login/oauth/access_token";
/// How long before its end a token is renewed.
const EARLY: u64 = 60;
/// The longest that a code is waited for, whatever GitHub says.
const CODE_LASTS: Duration = Duration::from_secs(15 * 60);
/// What is added to the wait between two questions when GitHub finds them too many.
const SLOWER: Duration = Duration::from_secs(5);
/// How long one question may take.
const ASKING: Duration = Duration::from_secs(20);
/// How long to wait for another Servo that renews the token, and between two looks.
const PATIENCE: Duration = Duration::from_secs(30);
const LOOK_AGAIN: Duration = Duration::from_millis(20);
/// The waits before each try to keep a renewed token.
const KEEPING: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_millis(200),
    Duration::from_secs(1),
];

/// Servo as GitHub knows it. Nothing of it is a secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Client {
    pub(crate) id: &'static str,
    /// Its name in the address of its page.
    pub(crate) slug: &'static str,
}

/// The app that Servo is registered as. The owner's organization at GitHub has it.
const CLIENT: Client = Client {
    id: "Iv23liApxNydDayxkZag",
    slug: "servo-agent",
};

/// Whose login is used for github.com.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Via {
    /// Servo's own sign-in, with the name of the account.
    Servo(String),
    /// The one of `gh`, with the name when it says it.
    Gh(Option<String>),
    Nobody,
}

/// Why nobody is signed in after all.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SignInProblem {
    /// There is no place to keep the sign-in in, with the reason.
    NoStore(String),
    /// The code was not entered in time.
    Expired,
    /// The owner said no on GitHub.
    Denied,
    Unreachable,
}

impl fmt::Display for SignInProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoStore(why) => write!(f, "the sign-in cannot be kept: {why}"),
            Self::Expired => f.write_str("the code was not entered in time"),
            Self::Denied => f.write_str("the sign-in was refused on GitHub"),
            Self::Unreachable => f.write_str("couldn't reach GitHub"),
        }
    }
}

impl std::error::Error for SignInProblem {}

/// A code that waits to be entered on GitHub. Only [`Account::finish`] can use it.
pub struct Entering {
    /// What the owner enters.
    pub code: String,
    /// Where they do.
    pub url: &'static str,
    /// How long the code is good.
    pub lasts: Duration,
    ends: Instant,
    device: SecretValue,
    every: Duration,
}

impl fmt::Debug for Entering {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entering").finish_non_exhaustive()
    }
}

/// What the secret holds. Not `Debug`, since it is one.
#[derive(Clone, Serialize, Deserialize)]
struct Kept {
    login: String,
    access: String,
    /// When `access` ends, in seconds since 1970. One that does not end has none.
    until: Option<u64>,
    refresh: Option<String>,
}

/// GitHub's answer about tokens, or why there are none.
#[derive(Deserialize)]
struct Granted {
    access_token: Option<String>,
    expires_in: Option<u64>,
    refresh_token: Option<String>,
    error: Option<String>,
    interval: Option<u64>,
}

impl Granted {
    fn kept(self, login: String) -> Option<Kept> {
        Some(Kept {
            login,
            access: self.access_token?,
            until: self.expires_in.map(|lasts| now().saturating_add(lasts)),
            refresh: self.refresh_token,
        })
    }
}

/// The owner's sign-in to github.com.
#[derive(Clone, Debug)]
pub struct Account(Arc<Inner>);

#[derive(Debug)]
struct Inner {
    secrets: SecretsHandle,
    /// Held while the sign-in is changed. GitHub takes a token to renew with only once, so
    /// two processes that renew must not do so at the same time.
    lock: Option<PathBuf>,
    turn: Arc<tokio::sync::Mutex<()>>,
    client: Client,
    api: Api,
    gh: Gh,
}

impl Account {
    /// The sign-in that is kept in `secrets`, for the Servo whose home is `servo_home`.
    #[must_use]
    pub fn new(secrets: SecretsHandle, servo_home: Option<&Path>) -> Self {
        Self::at(secrets, servo_home, CLIENT, Api::default(), Gh::default())
    }

    pub(crate) fn at(
        secrets: SecretsHandle,
        servo_home: Option<&Path>,
        client: Client,
        api: Api,
        gh: Gh,
    ) -> Self {
        Self(Arc::new(Inner {
            secrets,
            lock: servo_home.map(|home| home.join(LOCKS_DIR).join("github.lock")),
            turn: Arc::default(),
            client,
            api,
            gh,
        }))
    }

    pub(crate) fn api(&self) -> &Api {
        &self.0.api
    }

    /// Where the owner picks the private repositories that Servo may read.
    #[must_use]
    pub fn choose_url(&self) -> String {
        let slug = self.0.client.slug;
        format!("https://github.com/apps/{slug}/installations/new")
    }

    /// The account that the owner signed in to with Servo.
    pub(crate) async fn login(&self) -> Option<String> {
        self.0.kept().await.map(|kept| kept.login)
    }

    /// The account of `gh`, which is run in `folder`. One without a plain name is empty.
    pub(crate) async fn gh(&self, folder: &Path) -> Option<String> {
        self.0.gh.login(folder, GITHUB, ASKING).await
    }

    /// Whose login is used. `folder` is where `gh` is run.
    pub async fn via(&self, folder: &Path) -> Via {
        if let Some(login) = self.login().await
            // One that ended is renewed here, or it is over.
            && !matches!(self.token(None).await, Ok(None))
        {
            return Via::Servo(login);
        }
        match self.gh(folder).await {
            Some(login) => Via::Gh(Some(login).filter(|login| !login.is_empty())),
            None => Via::Nobody,
        }
    }

    /// Ask for a code that the owner enters on GitHub.
    ///
    /// # Errors
    ///
    /// When there is nowhere to keep a sign-in, or GitHub gives no code.
    pub async fn begin(&self) -> Result<Entering, SignInProblem> {
        #[derive(Deserialize)]
        struct Given {
            device_code: String,
            user_code: String,
            verification_uri: String,
            expires_in: u64,
            interval: Option<u64>,
        }
        let client = self.0.client;
        // Before the owner enters a code for nothing.
        self.0
            .with_store(|store| store.get(SECRET).map(drop))
            .await?;
        let given: Given = self
            .0
            .post("login/device/code", &[("client_id", client.id)])
            .await?;
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
        let is_code = matches!(given.user_code.len(), 1..=32) && given.user_code.bytes().all(plain);
        if given.verification_uri != ENTERED_AT || !is_code {
            return Err(SignInProblem::Unreachable);
        }
        let lasts = Duration::from_secs(given.expires_in).min(CODE_LASTS);
        Ok(Entering {
            code: given.user_code,
            url: ENTERED_AT,
            lasts,
            ends: Instant::now() + lasts,
            device: SecretValue::new(given.device_code),
            every: Duration::from_secs(given.interval.unwrap_or(5).clamp(1, 60)),
        })
    }

    /// Wait until the owner has entered the code, keep the sign-in, and give the name of the
    /// account. Whoever stops waiting ends it.
    ///
    /// # Errors
    ///
    /// When the owner does not enter it or refuses, or the sign-in cannot be kept.
    pub async fn finish(&self, entering: Entering) -> Result<String, SignInProblem> {
        let client = self.0.client;
        let mut every = entering.every;
        let granted = loop {
            if Instant::now() + every >= entering.ends {
                tokio::time::sleep_until(entering.ends).await;
                return Err(SignInProblem::Expired);
            }
            tokio::time::sleep(every).await;
            let form = [
                ("client_id", client.id),
                ("device_code", entering.device.expose_secret()),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ];
            let asked = self.0.post::<Granted>(RENEWS_AT, &form);
            // A network that is gone for a moment does not make the code useless.
            let Ok(granted) = asked.await else { continue };
            match granted.error.as_deref() {
                None => break granted,
                Some("authorization_pending") => {}
                Some("slow_down") => {
                    let slower = every + SLOWER;
                    let said = granted.interval.map(Duration::from_secs);
                    every = said.unwrap_or(slower).max(slower).min(CODE_LASTS);
                }
                Some("expired_token") => return Err(SignInProblem::Expired),
                Some("access_denied") => return Err(SignInProblem::Denied),
                Some(_) => return Err(SignInProblem::Unreachable),
            }
        };
        let mut kept = granted
            .kept(String::new())
            .ok_or(SignInProblem::Unreachable)?;
        kept.login = self.name_of(&kept.access).await?;
        let login = kept.login.clone();
        let _turn = self.0.turn().await.map_err(SignInProblem::NoStore)?;
        self.0.keep(&kept).await?;
        Ok(login)
    }

    async fn name_of(&self, access: &str) -> Result<String, SignInProblem> {
        #[derive(Deserialize)]
        struct User {
            login: String,
        }
        let said = self.0.api.ask(access, Asked::Get("user"), ASKING).await;
        let said = said.map_err(|_| SignInProblem::Unreachable)?;
        let user: User = serde_json::from_slice(&said).map_err(|_| SignInProblem::Unreachable)?;
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
        match !user.login.is_empty() && user.login.bytes().all(plain) {
            true => Ok(user.login),
            false => Err(SignInProblem::Unreachable),
        }
    }

    /// Forget the sign-in on this computer.
    ///
    /// # Errors
    ///
    /// When the secret store does not let go of it.
    pub async fn sign_out(&self) -> Result<(), SignInProblem> {
        let _turn = self.0.turn().await.map_err(SignInProblem::NoStore)?;
        self.0.forget().await
    }

    /// A token that GitHub takes now, or `None` when nobody is signed in. `refused` is one
    /// that it did not take.
    pub(crate) async fn token(&self, refused: Option<&str>) -> Result<Option<String>, Problem> {
        let is_good = |kept: &Kept| {
            let lasts = kept.until.is_none_or(|until| until > now() + EARLY);
            lasts && refused != Some(kept.access.as_str())
        };
        let Some(kept) = self.0.kept().await else {
            return Ok(None);
        };
        if is_good(&kept) {
            return Ok(Some(kept.access));
        }
        self.0.renew(refused).await
    }
}

/// The right to change the sign-in, in this process and among all of them.
type Turn = (tokio::sync::OwnedMutexGuard<()>, Option<File>);

impl Inner {
    async fn renew(self: &Arc<Self>, refused: Option<&str>) -> Result<Option<String>, Problem> {
        let turn = self.turn().await.map_err(Problem::NotRenewed)?;
        // Another Servo may have done it while this one waited.
        let Some(kept) = self.kept().await else {
            return Ok(None);
        };
        let ended = kept.until.is_some_and(|until| until <= now() + EARLY);
        if !ended && refused != Some(kept.access.as_str()) {
            return Ok(Some(kept.access));
        }
        let Some(refresh) = kept.refresh.clone() else {
            // It cannot be renewed, so it is over.
            let _ = self.forget().await;
            return Ok(None);
        };
        // GitHub takes the old token once, so nothing may come between its answer and the
        // keychain: not whoever stops waiting, and not the end of the runtime.
        let inner = Arc::clone(self);
        beside(async move {
            let _turn = turn;
            inner.renew_with(kept, &refresh).await
        })
        .await
        .unwrap_or_else(|why| Err(Problem::NotRenewed(why)))
    }

    /// Give `refresh` to GitHub for a new sign-in, and keep that one.
    async fn renew_with(&self, kept: Kept, refresh: &str) -> Result<Option<String>, Problem> {
        let not_renewed = |problem: Problem| Problem::NotRenewed(problem.to_string());
        // The keychain can refuse a `servo` that it does not know. Then GitHub is not asked at
        // all, because the new sign-in would be lost and the old one used up.
        self.keep(&kept)
            .await
            .map_err(|problem| Problem::NotRenewed(problem.to_string()))?;
        let form = [
            ("client_id", self.client.id),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
        ];
        // The connections of `self.api` belong to a runtime that may end meanwhile.
        let said = self.api.apart().post(RENEWS_AT, &form, ASKING).await;
        // What serde says would quote the answer.
        let granted: Granted = serde_json::from_slice(&said.map_err(not_renewed)?)
            .map_err(|_| not_renewed(Problem::Unreadable))?;
        match granted.error.as_deref() {
            None => {}
            // It ended, was used before, or the owner withdrew it. For one that was used before,
            // GitHub says that the client is wrong, and Servo's is always the same.
            Some("bad_refresh_token" | "incorrect_client_credentials") => {
                // A Servo with another home has a lock of its own, and can have been first.
                return match self.read().await {
                    Ok(Some(newer)) if newer.refresh != kept.refresh => Ok(Some(newer.access)),
                    Ok(_) => {
                        let _ = self.forget().await;
                        Ok(None)
                    }
                    Err(problem) => Err(Problem::NotRenewed(problem.to_string())),
                };
            }
            Some(kind) => return Err(not_renewed(Problem::Failed(name_of(kind)))),
        }
        let renewed = granted
            .kept(kept.login)
            .ok_or_else(|| not_renewed(Problem::Unreadable))?;
        // It could be kept a moment ago, so this is worth more than one try.
        for wait in KEEPING {
            tokio::time::sleep(wait).await;
            if self.keep(&renewed).await.is_ok() {
                break;
            }
        }
        Ok(Some(renewed.access))
    }

    async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        form: &[(&str, &str)],
    ) -> Result<T, SignInProblem> {
        let said = self.api.post(path, form, ASKING).await;
        let said = said.map_err(|_| SignInProblem::Unreachable)?;
        // What serde says would quote the answer.
        serde_json::from_slice(&said).map_err(|_| SignInProblem::Unreachable)
    }

    /// What is kept, or `None` when it cannot be read: `gh` still works then.
    async fn kept(&self) -> Option<Kept> {
        self.read().await.ok()?
    }

    async fn read(&self) -> Result<Option<Kept>, SignInProblem> {
        let value = self.with_store(|store| store.get(SECRET)).await?;
        Ok(value.and_then(|value| serde_json::from_str(value.expose_secret()).ok()))
    }

    async fn keep(&self, kept: &Kept) -> Result<(), SignInProblem> {
        let value = serde_json::to_string(kept)
            .map_err(|_| SignInProblem::NoStore("it cannot be written down".to_owned()))?;
        let value = SecretValue::new(value);
        self.with_store(move |store| store.set(SECRET, &value))
            .await
    }

    async fn forget(&self) -> Result<(), SignInProblem> {
        self.with_store(|store| store.remove(SECRET).map(drop))
            .await
    }

    /// Ask the secret store, which can wait for the owner, on a thread of its own.
    async fn with_store<T: Send + 'static>(
        &self,
        ask: impl FnOnce(&dyn SecretStore) -> servo_agent_plugin_sdk::Result<T> + Send + 'static,
    ) -> Result<T, SignInProblem> {
        let Some(store) = self.secrets.store() else {
            let why = "the secrets plugin is turned off";
            return Err(SignInProblem::NoStore(why.to_owned()));
        };
        let asked = tokio::task::spawn_blocking(move || ask(&*store)).await;
        match asked {
            Ok(Ok(said)) => Ok(said),
            Ok(Err(error)) => Err(SignInProblem::NoStore(error.to_string())),
            Err(_) => Err(SignInProblem::NoStore(
                "the store did not answer".to_owned(),
            )),
        }
    }

    /// Wait for the turn to change the sign-in, here and among all processes.
    async fn turn(&self) -> Result<Turn, String> {
        let here = Arc::clone(&self.turn).lock_owned().await;
        let Some(path) = &self.lock else {
            return Ok((here, None));
        };
        let problem = |error: std::io::Error| format!("{}: {error}", path.display());
        let file = open(path).map_err(problem)?;
        let until = Instant::now() + PATIENCE;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok((here, Some(file))),
                Err(TryLockError::WouldBlock) if Instant::now() < until => {
                    tokio::time::sleep(LOOK_AGAIN).await;
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(format!("{} is held by another Servo", path.display()));
                }
                Err(TryLockError::Error(error)) => return Err(problem(error)),
            }
        }
    }
}

fn open(path: &Path) -> std::io::Result<File> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_secs()
}

#[cfg(test)]
pub(crate) mod tests;
