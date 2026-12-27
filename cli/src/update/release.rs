//! Where new versions come from: the releases of Servo's repository on GitHub.
//!
//! Every request goes there over HTTPS and nowhere else, whatever a redirect says. It
//! says the program's name and nothing about the owner, the version, or a session.

use std::sync::OnceLock;
use std::time::Duration;

use reqwest::redirect::Policy;
use reqwest::{Client, Method, Response, StatusCode, Url};

use super::version::Version;
use crate::args::Fail;

const REPOSITORY: &str = "https://github.com/brandonburrus/servo";

const CONNECT: Duration = Duration::from_secs(30);
/// How long a question has, which is anything but the archive.
const ANSWER: Duration = Duration::from_secs(60);
const DOWNLOAD: Duration = Duration::from_secs(5 * 60);

const MAX_SUMS: usize = 64 * 1024;
const MAX_ARCHIVE: usize = 100 * 1024 * 1024;
const MAX_REDIRECTS: usize = 10;

const TRY_LATER: &str = "check the network connection, and try again";

static STAND_IN: OnceLock<String> = OnceLock::new();

/// Take releases from `base` in place of the repository. For tests.
pub(super) fn stand_in(base: String) {
    let _ = STAND_IN.set(base);
}

pub(crate) struct Releases {
    base: Url,
    client: Client,
}

/// What a release has for this system.
pub(crate) struct Archive {
    name: String,
    sha256: String,
}

/// Whether servo may ask at `url`, when its releases are at `base`.
fn allowed(url: &Url, base: &Url) -> bool {
    if url.origin() == base.origin() {
        return true;
    }
    let host = url.host_str().unwrap_or_default();
    base.scheme() == "https"
        && url.scheme() == "https"
        && url.port().is_none()
        && (host == "github.com" || host.ends_with(".githubusercontent.com"))
}

/// The version whose page `url` is.
fn tagged(url: &Url) -> Option<Version> {
    let (_, tag) = url.path().split_once("/releases/tag/v")?;
    Version::parse(tag)
}

/// Why a request failed, as the innermost error says it, which leaves out the address.
fn why(error: &reqwest::Error) -> String {
    let mut inner: &dyn std::error::Error = error;
    while let Some(source) = inner.source() {
        inner = source;
    }
    match error.is_timeout() {
        true => "it took too long".to_owned(),
        false => inner.to_string(),
    }
}

fn failed(problem: String) -> Fail {
    Fail::new(problem, TRY_LATER).exiting(1)
}

fn unreachable(error: &reqwest::Error) -> Fail {
    failed(format!("GitHub could not be asked: {}", why(error)))
}

fn answered(status: StatusCode) -> Fail {
    failed(format!("GitHub answered {status}"))
}

/// The hash of `name` in a file as `sha256sum` prints it.
fn listed(sums: &str, name: &str) -> Option<String> {
    let mut lines = sums.lines().filter_map(|line| line.split_once("  "));
    let (hash, _) = lines.find(|(_, listed)| *listed == name)?;
    let is_hash = hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit());
    is_hash.then(|| hash.to_ascii_lowercase())
}

/// Read `response` as it arrives, so that one without an end is cut off at `limit`.
async fn body(mut response: Response, limit: usize) -> Result<Vec<u8>, Fail> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| failed(format!("the download was cut off: {}", why(&error))))?
    {
        if body.len() + chunk.len() > limit {
            return Err(failed(
                "the download is larger than a release has".to_owned(),
            ));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

impl Releases {
    pub(crate) fn new() -> Result<Self, Fail> {
        let bug = |error: &dyn std::fmt::Display| {
            Fail::new(
                format!("servo cannot ask for releases: {error}"),
                "this is a bug in servo",
            )
        };
        let base = STAND_IN.get().map_or(REPOSITORY, String::as_str);
        let base = Url::parse(base).map_err(|error| bug(&error))?;
        let own = base.clone();
        let client = Client::builder()
            .user_agent("servo")
            .connect_timeout(CONNECT)
            .redirect(Policy::custom(move |attempt| {
                if !allowed(attempt.url(), &own) {
                    return attempt.error("it leads to another site than GitHub");
                }
                if attempt.previous().len() > MAX_REDIRECTS {
                    return attempt.error("it leads to one address after another");
                }
                // The address of a release says all there is to know.
                match tagged(attempt.url()) {
                    Some(_) => attempt.stop(),
                    None => attempt.follow(),
                }
            }))
            .build()
            .map_err(|error| bug(&error))?;
        Ok(Self { base, client })
    }

    fn page(&self, path: &str) -> String {
        let page = format!(
            "{}/releases/{path}",
            self.base.as_str().trim_end_matches('/')
        );
        page.trim_end_matches('/').to_owned()
    }

    async fn ask(&self, method: Method, path: &str, limit: Duration) -> Result<Response, Fail> {
        let address = self.page(path);
        let request = self.client.request(method, address).timeout(limit);
        request.send().await.map_err(|error| unreachable(&error))
    }

    /// The newest stable release, by the address that `releases/latest` leads to. That is
    /// never a draft or a candidate.
    pub(crate) async fn newest(&self) -> Result<Version, Fail> {
        let response = self.ask(Method::HEAD, "latest", ANSWER).await?;
        let status = response.status();
        let location = response.headers().get(reqwest::header::LOCATION);
        let leads_to = location
            .filter(|_| status.is_redirection())
            .and_then(|location| response.url().join(location.to_str().ok()?).ok());
        match leads_to.as_ref().and_then(tagged) {
            Some(version) => Ok(version),
            None if status.is_client_error() || status.is_server_error() => Err(answered(status)),
            None => Err(failed("GitHub did not name the newest release".to_owned())),
        }
    }

    /// What the release `version` has for `target`.
    pub(crate) async fn archive(&self, version: Version, target: &str) -> Result<Archive, Fail> {
        let path = format!("download/v{version}/SHA256SUMS");
        let response = self.ask(Method::GET, &path, ANSWER).await?;
        let no_file = || {
            Fail::new(
                format!("Servo {version} has no file for this system, {target}"),
                format!(
                    "with Rust installed, build it with: cargo install servo-agent --locked \
                     --version {version}"
                ),
            )
            .exiting(1)
        };
        match response.status() {
            StatusCode::OK => {}
            StatusCode::NOT_FOUND => {
                let page = format!("tag/v{version}");
                let page = self.ask(Method::HEAD, &page, ANSWER).await?.status();
                return Err(match page {
                    StatusCode::NOT_FOUND => Fail::new(
                        format!("there is no release of Servo {version}"),
                        format!("{} lists them", self.page("")),
                    ),
                    page if page.is_success() => no_file(),
                    page => answered(page),
                });
            }
            status => return Err(answered(status)),
        }
        let sums = body(response, MAX_SUMS).await?;
        let name = format!("servo-{version}-{target}.tar.gz");
        let sha256 = listed(&String::from_utf8_lossy(&sums), &name).ok_or_else(no_file)?;
        Ok(Archive { name, sha256 })
    }

    /// The bytes of `archive`, which are those the release has.
    pub(crate) async fn download(
        &self,
        version: Version,
        archive: &Archive,
    ) -> Result<Vec<u8>, Fail> {
        let path = format!("download/v{version}/{}", archive.name);
        let response = self.ask(Method::GET, &path, DOWNLOAD).await?;
        if response.status() != StatusCode::OK {
            return Err(answered(response.status()));
        }
        let bytes = body(response, MAX_ARCHIVE).await?;
        if servo_agent_core::sha256_hex(&bytes).as_str() != archive.sha256 {
            return Err(Fail::new(
                format!("{} does not match the release's checksum", archive.name),
                "nothing was changed; try again, and report it if it happens again",
            )
            .exiting(1));
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).expect("a url")
    }

    #[test]
    fn only_github_is_asked() {
        let base = url(REPOSITORY);
        for good in [
            "https://github.com/brandonburrus/servo/releases/tag/v1.0.0",
            "https://release-assets.githubusercontent.com/file?token=1",
        ] {
            assert!(allowed(&url(good), &base), "{good}");
        }
        for bad in [
            "http://github.com/x",
            "https://github.com:8443/x",
            "https://github.com.example.com/x",
            "https://api.github.com/x",
            "https://evilgithubusercontent.com/x",
            "https://example.com/github.com",
        ] {
            assert!(!allowed(&url(bad), &base), "{bad}");
        }
        let test = url("http://127.0.0.1:4000/servo");
        assert!(allowed(&url("http://127.0.0.1:4000/x"), &test));
        assert!(!allowed(&url("http://localhost:4000/x"), &test));
        assert!(!allowed(&url("https://github.com/x"), &test));
    }

    #[test]
    fn a_release_is_read_from_its_address() {
        let at = |path: &str| tagged(&url(&format!("{REPOSITORY}{path}")));
        assert_eq!(at("/releases/tag/v0.20.0"), Version::parse("0.20.0"));
        assert_eq!(at("/releases/tag/0.20.0"), None);
        assert_eq!(at("/releases/tag/v0.20.0/more"), None);
        assert_eq!(at("/releases"), None);
    }

    #[test]
    fn a_hash_is_found_by_the_exact_name() {
        let hash = "A".repeat(64);
        let sums =
            format!("{hash}  servo-1.tar.gz.old\nshort  servo-2.tar.gz\n{hash}  servo-1.tar.gz\n");
        assert_eq!(listed(&sums, "servo-1.tar.gz"), Some("a".repeat(64)));
        assert_eq!(listed(&sums, "servo-2.tar.gz"), None);
        assert_eq!(listed(&sums, "servo-3.tar.gz"), None);
    }
}
