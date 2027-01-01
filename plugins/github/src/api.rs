//! Asking github.com itself, with a token of the owner's sign-in.
//!
//! A token goes to `github.com` and `api.github.com` over TLS and nowhere else, whatever an
//! answer points to. What failed is told by its kind, and no answer is quoted.

use std::sync::OnceLock;
use std::time::Duration;

use reqwest::header::{ACCEPT, LOCATION, USER_AGENT};
use reqwest::{Client, RequestBuilder, Response, StatusCode, Url, redirect};
use serde_json::{Value, json};
use servo_agent_plugin_sdk::{GitHubMethod, GitHubRefusal};

use crate::gh::{ANSWER_MAX, End, Problem};
use crate::repository::{GITHUB, Repository};

const CONNECTING: Duration = Duration::from_secs(10);
/// The version of GitHub's API that the answers are read as.
const VERSION: &str = "2022-11-28";
/// The most redirects of one question, such as those of a repository that was renamed.
const REDIRECTS: usize = 5;
/// How wide the picture of somebody is asked for, in pixels: enough for the largest on a sharp screen.
const FACE: &str = "64";

/// What is asked of the API.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Asked<'a> {
    /// A path after the address of the API.
    Get(&'a str),
    /// A GraphQL query with its variables.
    Query(&'a str, &'a Value),
}

/// Something that is to change on GitHub.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Change<'a> {
    /// A body for a path after the address of the API.
    Send(GitHubMethod, &'a str, &'a Value),
    /// A GraphQL mutation with its variables.
    Mutate(&'a str, &'a Value),
}

/// Where GitHub is.
#[derive(Debug)]
pub(crate) struct Api {
    /// Where one signs in, and where everything else is asked. Both end with a slash.
    web: String,
    rest: String,
    /// Where the pictures of people are, which ends with a slash too.
    faces: String,
    client: OnceLock<Option<Client>>,
}

impl Default for Api {
    fn default() -> Self {
        Self {
            faces: "https://avatars.githubusercontent.com/".to_owned(),
            ..Self::at("https://github.com/", "https://api.github.com/")
        }
    }
}

impl Api {
    pub(crate) fn at(web: &str, rest: &str) -> Self {
        Self {
            web: web.to_owned(),
            rest: rest.to_owned(),
            faces: web.to_owned(),
            client: OnceLock::new(),
        }
    }

    /// The same GitHub with connections of its own, for work on another runtime.
    pub(crate) fn apart(&self) -> Self {
        Self {
            faces: self.faces.clone(),
            ..Self::at(&self.web, &self.rest)
        }
    }

    fn client(&self) -> Result<&Client, Problem> {
        let secure = self.rest.starts_with("https:");
        let build = || {
            let near = redirect::Policy::custom(|attempt| {
                let origin = |url: &Url| url.origin();
                let from = attempt.previous().last().map(origin);
                match from == Some(origin(attempt.url())) && attempt.previous().len() <= REDIRECTS {
                    true => attempt.follow(),
                    false => attempt.stop(),
                }
            });
            let client = Client::builder()
                .connect_timeout(CONNECTING)
                .https_only(secure)
                .redirect(near);
            client.build().ok()
        };
        self.client
            .get_or_init(build)
            .as_ref()
            .ok_or(Problem::Unreachable)
    }

    /// Send `form` to a page of github.com that answers with JSON, whatever its status.
    pub(crate) async fn post(
        &self,
        path: &str,
        form: &[(&str, &str)],
        limit: Duration,
    ) -> Result<Vec<u8>, Problem> {
        let request = self.client()?.post(format!("{}{path}", self.web));
        let request = request.header(ACCEPT, "application/json").form(form);
        within(limit, async { whole(sent(request).await?).await }).await
    }

    /// The answer to `asked`, for the owner of `token`.
    pub(crate) async fn ask(
        &self,
        token: &str,
        asked: Asked<'_>,
        limit: Duration,
    ) -> Result<Vec<u8>, Problem> {
        let request = match asked {
            Asked::Get(path) => self.client()?.get(format!("{}{path}", self.rest)),
            Asked::Query(query, variables) => {
                let body = json!({ "query": query, "variables": variables });
                self.client()?
                    .post(format!("{}graphql", self.rest))
                    .body(body.to_string())
            }
        };
        within(limit, async {
            let said = whole(good(sent(signed(request, token)).await?).await?).await?;
            match asked {
                Asked::Get(_) => Ok(said),
                Asked::Query(..) => answered(said),
            }
        })
        .await
    }

    /// Have GitHub make `change`, for the owner of `token`. What it says to a refusal is given
    /// back, since it has the reason.
    pub(crate) async fn change(
        &self,
        token: &str,
        change: Change<'_>,
        limit: Duration,
    ) -> Result<Value, GitHubRefusal> {
        let failed = |problem| GitHubRefusal::new(problem, None, None);
        let client = self.client().map_err(failed)?;
        let request = match change {
            Change::Send(method, path, body) => {
                let address = format!("{}{path}", self.rest);
                match method {
                    GitHubMethod::Post => client.post(address).body(body.to_string()),
                    GitHubMethod::Put => client.put(address).body(body.to_string()),
                    GitHubMethod::Patch => client.patch(address).body(body.to_string()),
                    GitHubMethod::Delete => client.delete(address).body(body.to_string()),
                    _ => client.get(address),
                }
            }
            Change::Mutate(mutation, variables) => {
                let body = json!({ "query": mutation, "variables": variables });
                let address = format!("{}graphql", self.rest);
                client.post(address).body(body.to_string())
            }
        };
        let (status, said) = within(limit, async {
            let response = sent(signed(request, token)).await?;
            Ok((response.status(), whole(response).await?))
        })
        .await
        .map_err(failed)?;
        let answer = serde_json::from_slice::<Value>(&said).ok();
        let is_wrong = matches!(change, Change::Mutate(..))
            && answer.as_ref().is_some_and(|it| it.get("errors").is_some());
        if status.is_success() && !is_wrong {
            // Some of what is done has no answer.
            return Ok(answer.unwrap_or(Value::Null));
        }
        let problem = match status.as_u16() {
            401 => Problem::NotSignedIn(GITHUB.to_owned()),
            429 => Problem::RateLimit,
            500.. => Problem::Status(status.as_u16()),
            _ => Problem::NoSuch,
        };
        Err(GitHubRefusal::new(problem, Some(status.as_u16()), answer))
    }

    /// The picture of somebody at `address`, as [`face_at`] has it. No token goes there.
    pub(crate) async fn face(
        &self,
        address: &str,
        most: usize,
        limit: Duration,
    ) -> Result<Vec<u8>, Problem> {
        let there = face_at(&self.faces, address).ok_or(Problem::NoSuch)?;
        within(limit, async {
            let said = good(sent(self.client()?.get(there)).await?).await?;
            at_most(said, most).await
        })
        .await
    }

    /// The last `most` bytes of the log of an Actions job, which GitHub keeps elsewhere.
    pub(crate) async fn job_log(
        &self,
        token: &str,
        repository: &Repository,
        job: u64,
        most: usize,
        limit: Duration,
    ) -> Result<Vec<u8>, Problem> {
        let Repository { owner, name, .. } = repository;
        let address = format!("{}repos/{owner}/{name}/actions/jobs/{job}/logs", self.rest);
        let client = self.client()?;
        within(limit, async {
            let first = sent(signed(client.get(address), token)).await?;
            let mut log = if first.status().is_redirection() {
                let there = first
                    .headers()
                    .get(LOCATION)
                    .and_then(|to| to.to_str().ok());
                let there = there.and_then(|to| Url::parse(to).ok());
                // The address is good for a minute by itself, and the token stays here.
                good(sent(client.get(there.ok_or(Problem::Unreadable)?)).await?).await?
            } else {
                good(first).await?
            };
            let mut end = End::of(most);
            while let Some(piece) = log.chunk().await.map_err(|_| Problem::Unreachable)? {
                end.push(&piece);
            }
            Ok(end.into_bytes())
        })
        .await
    }
}

/// `address` for a picture of [`FACE`] pixels, if it is on the server `faces`.
fn face_at(faces: &str, address: &str) -> Option<Url> {
    let mut address = Url::parse(address).ok()?;
    let is_there = Url::parse(faces).ok()?.origin() == address.origin();
    if !is_there || !address.username().is_empty() || address.password().is_some() {
        return None;
    }
    let kept: Vec<(String, String)> = address.query_pairs().into_owned().collect();
    let kept = kept.iter().filter(|(name, _)| name != "s");
    address
        .query_pairs_mut()
        .clear()
        .extend_pairs(kept)
        .append_pair("s", FACE);
    Some(address)
}

fn signed(request: RequestBuilder, token: &str) -> RequestBuilder {
    request
        .header(ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", VERSION)
        .bearer_auth(token)
}

async fn sent(request: RequestBuilder) -> Result<Response, Problem> {
    let request = request.header(USER_AGENT, "servo");
    request.send().await.map_err(|error| not_sent(&error))
}

/// Why there is no answer. The words of the error are only looked at.
fn not_sent(error: &reqwest::Error) -> Problem {
    if error.is_timeout() {
        return Problem::TimedOut;
    }
    let causes = std::iter::successors(std::error::Error::source(error), |it| it.source());
    let mut words = causes.map(|cause| cause.to_string().to_ascii_lowercase());
    match words.any(|it| it.contains("certificate")) {
        true => Problem::NotGitHub,
        false => Problem::Unreachable,
    }
}

async fn within<T>(
    limit: Duration,
    asked: impl Future<Output = Result<T, Problem>>,
) -> Result<T, Problem> {
    let answer = tokio::time::timeout(limit, asked).await;
    answer.unwrap_or(Err(Problem::TimedOut))
}

/// All of an answer, unless it is more than anything that is asked for can be.
async fn whole(response: Response) -> Result<Vec<u8>, Problem> {
    at_most(response, ANSWER_MAX as usize).await
}

async fn at_most(mut response: Response, most: usize) -> Result<Vec<u8>, Problem> {
    let mut read = Vec::new();
    while let Some(piece) = response.chunk().await.map_err(|_| Problem::Unreachable)? {
        if read.len() + piece.len() > most {
            return Err(Problem::Unreadable);
        }
        read.extend_from_slice(&piece);
    }
    Ok(read)
}

/// The answer, if it is one to what was asked.
async fn good(response: Response) -> Result<Response, Problem> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let left = response.headers().get("x-ratelimit-remaining");
    let is_spent = left.is_some_and(|left| left == "0")
        || response.headers().contains_key("retry-after")
        || status == StatusCode::TOO_MANY_REQUESTS;
    Err(match status.as_u16() {
        401 => Problem::NotSignedIn(GITHUB.to_owned()),
        403 | 429 if is_spent => Problem::RateLimit,
        // Issues can be turned off, deleted, or behind a sign-in of an organization.
        403 | 404 | 410 | 451 => Problem::NoSuch,
        status => Problem::Status(status),
    })
}

/// GraphQL says in a good answer what went wrong.
fn answered(said: Vec<u8>) -> Result<Vec<u8>, Problem> {
    let answer: Value = serde_json::from_slice(&said).map_err(|_| Problem::Unreadable)?;
    let Some(error) = answer.pointer("/errors/0") else {
        return Ok(said);
    };
    Err(match error["type"].as_str() {
        Some("NOT_FOUND" | "FORBIDDEN") => Problem::NoSuch,
        Some("RATE_LIMITED" | "RATE_LIMIT") => Problem::RateLimit,
        _ => {
            let kind = error["type"].as_str();
            let kind = kind.or_else(|| error.pointer("/extensions/code")?.as_str());
            Problem::Failed(name_of(kind.unwrap_or_default()))
        }
    })
}

/// The name that GitHub has for an error, such as `RESOURCE_LIMITS_EXCEEDED`. Nothing else that
/// stands there is told.
pub(crate) fn name_of(kind: &str) -> String {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    match (1..=60).contains(&kind.len()) && kind.bytes().all(plain) {
        true => kind.to_owned(),
        false => "without a name".to_owned(),
    }
}

#[cfg(test)]
pub(crate) mod tests;
