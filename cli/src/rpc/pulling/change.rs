//! What the owner changes about a pull request at an app, and what they look up for that: whom
//! it can ask for a review, its labels, and what a check that failed wrote.
//!
//! Each request is fixed here. What comes from the app is a number, a name, or a text.

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use servo_agent_core::RedactionBoundary;
use servo_agent_plugin_sdk::protocol::rpc::{
    ChangePull, CheckLog, NewPullText, NoPulls, PullChoices, PullState, ReadCheckLog, RerunCheck,
};
use servo_agent_plugin_sdk::{
    ErrorCode, GitHubMethod, GitHubProblem, GitHubReader, GitHubRefusal, GitHubRepository,
    GitHubWriter, RpcError, display_safe,
};

use super::faces::Faces;
use super::open::{Label, Named, login, read, text};
use super::{Pulling, Result, lasts, title, why};

/// How long an answer is taken for what GitHub has.
const FRESH: std::time::Duration = std::time::Duration::from_secs(60);
/// How many GitHub gives at a time, and how many times it is asked.
const PAGE: usize = 100;
const PAGES: usize = 5;
/// The most bytes of a log.
const LOG_MOST: usize = 256 * 1024;
/// The most characters of the reason that GitHub gives.
const REASON_MOST: usize = 300;

#[derive(Deserialize)]
struct There {
    node_id: String,
    body: Option<String>,
    state: String,
    draft: Option<bool>,
    #[serde(default)]
    merged: bool,
}

#[derive(Deserialize)]
struct Job {
    steps: Option<Vec<Step>>,
}

#[derive(Deserialize)]
struct Step {
    name: String,
    conclusion: Option<String>,
}

/// GitHub could not be asked.
fn failed(problem: &GitHubProblem) -> RpcError {
    match why(problem) {
        (NoPulls::SignedOut, _) => signed_out(),
        (NoPulls::NotVisible, _) => RpcError::of(
            ErrorCode::NotFound,
            "GitHub has no such thing, or your sign-in may not see it",
            "look at it on GitHub",
        ),
        (_, reason) => {
            let reason = reason.unwrap_or_else(|| "GitHub did not answer".to_owned());
            RpcError::of(ErrorCode::Other, reason, "try it again")
        }
    }
}

fn signed_out() -> RpcError {
    RpcError::of(
        ErrorCode::NotAvailable,
        "This needs a sign-in to GitHub",
        "sign in with github.sign_in, or run gh auth login in a shell",
    )
}

/// GitHub did not do it, for the reason that it gives.
fn refused(refusal: &GitHubRefusal, hide: &RedactionBoundary) -> RpcError {
    let of = |at: &str| refusal.answer.as_ref()?.pointer(at)?.as_str();
    let more = of("/errors/0/message").or_else(|| of("/errors/0"));
    let says = match (of("/message"), more) {
        (Some(says), Some(more)) if !says.contains(more) => format!("{says}: {more}"),
        (Some(says), _) | (None, Some(says)) => says.to_owned(),
        (None, None) => return failed(&refusal.problem),
    };
    if refusal.status == Some(401) {
        return signed_out();
    }
    let says = title(&hide.redact_text(&says));
    let says: String = says.chars().take(REASON_MOST).collect();
    RpcError::of(
        ErrorCode::Other,
        format!("GitHub refused it: {says}"),
        "look at it on GitHub",
    )
}

/// All that `path` lists, up to a few pages.
async fn listed<T: DeserializeOwned>(
    reader: &dyn GitHubReader,
    hide: &RedactionBoundary,
    of: &GitHubRepository,
    faces: &Faces,
    path: &str,
) -> std::result::Result<Vec<T>, GitHubProblem> {
    let mut all = Vec::new();
    for page in 1..=PAGES {
        let path = format!("{path}?per_page={PAGE}&page={page}");
        let some: Vec<T> = read(faces.learned(of, reader.get(&path).await?), hide)?;
        let is_last = some.len() < PAGE;
        all.extend(some);
        if is_last {
            break;
        }
    }
    Ok(all)
}

async fn choices(
    reader: &dyn GitHubReader,
    hide: &RedactionBoundary,
    of: &GitHubRepository,
    faces: &Faces,
) -> std::result::Result<PullChoices, GitHubProblem> {
    let (people, labels) = tokio::try_join!(
        listed::<Named>(reader, hide, of, faces, "assignees"),
        listed::<Label>(reader, hide, of, faces, "labels"),
    )?;
    let mut choices = PullChoices::default();
    choices.people = people
        .into_iter()
        .filter_map(|it| login(Some(it)))
        .collect();
    choices.labels = labels.into_iter().map(Label::into_label).collect();
    Ok(choices)
}

pub(super) fn no_choices(why: NoPulls, reason: Option<String>) -> PullChoices {
    let mut none = PullChoices::default();
    none.why = Some(why);
    none.reason = reason;
    none
}

/// `name` as one part of a path.
fn part(name: &str) -> String {
    let mut part = String::with_capacity(name.len());
    for byte in name.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'~' => {
                part.push(char::from(byte));
            }
            _ => part.push_str(&format!("%{byte:02X}")),
        }
    }
    part
}

/// `there` with the line ends of this system, which is how the app has it.
fn plain_ends(there: &str) -> String {
    there.replace("\r\n", "\n")
}

/// The text for `new`, when it is made from the one that is there.
fn new_text(new: NewPullText, there: &str, hide: &RedactionBoundary) -> Result<String> {
    let NewPullText { text: new, was, .. } = new;
    let changed = "look at it again before you change it";
    let there = plain_ends(there);
    let hidden = hide.redact_text(&there);
    let shown = text(&hidden);
    if shown.text != was {
        let says = "Somebody changed the description since you opened it";
        return Err(RpcError::of(ErrorCode::Changed, says, changed));
    }
    // What takes no place on the screen counts too: the new text is without it.
    if shown.cut || hidden != there || display_safe(&hidden) != hidden {
        let says = "The description has something that Servo doesn't show, which would be lost";
        return Err(RpcError::of(
            ErrorCode::Invalid,
            says,
            "change it on GitHub",
        ));
    }
    Ok(new)
}

/// What of a change is done, as the owner reads it when a later part is refused.
#[derive(Default)]
struct Done(Vec<String>);

impl Done {
    fn note(&mut self, what: impl Into<String>) {
        self.0.push(what.into());
    }

    /// `refused`, which says what was done before it. An app would else take it all as undone.
    fn before(self, mut refused: RpcError) -> RpcError {
        if !self.0.is_empty() {
            let done = self.0.join(", ");
            refused.message = format!("{} (already done: {done})", refused.message);
        }
        refused
    }
}

async fn change(
    reader: &dyn GitHubReader,
    writer: &dyn GitHubWriter,
    hide: &RedactionBoundary,
    asked: ChangePull,
) -> Result<()> {
    let mut done = Done::default();
    match change_each(reader, writer, hide, asked, &mut done).await {
        Ok(()) => Ok(()),
        Err(refused) => Err(done.before(refused)),
    }
}

/// Make a pull request a draft, open, or closed. What it is already takes no request, so that
/// the same can be asked again after a part of it was refused.
async fn change_state(
    writer: &dyn GitHubWriter,
    hide: &RedactionBoundary,
    number: u64,
    there: &There,
    to: PullState,
    done: &mut Done,
) -> Result<()> {
    let refused = |refusal: GitHubRefusal| refused(&refusal, hide);
    let invalid = |says: &str, hint: &str| Err(RpcError::of(ErrorCode::Invalid, says, hint));
    if there.merged {
        return invalid("It is merged already", "look at it again");
    }
    let opens = match to {
        PullState::Draft | PullState::Open => true,
        PullState::Closed => false,
        _ => return invalid("No such state", "use draft, open, or closed"),
    };
    if opens != (there.state == "open") {
        let (state, what) = match opens {
            true => ("open", "it is open again"),
            false => ("closed", "it is closed"),
        };
        let path = format!("pulls/{number}");
        let sent = writer.send(GitHubMethod::Patch, &path, json!({ "state": state }));
        sent.await.map_err(refused)?;
        done.note(what);
    }
    let is_draft = to == PullState::Draft;
    if opens && is_draft != (there.draft == Some(true)) {
        let (mutation, what) = match is_draft {
            true => (
                "mutation($id: ID!) { convertPullRequestToDraft(input: \
                 { pullRequestId: $id }) { pullRequest { id } } }",
                "it is a draft",
            ),
            false => (
                "mutation($id: ID!) { markPullRequestReadyForReview(input: \
                 { pullRequestId: $id }) { pullRequest { id } } }",
                "it is ready for review",
            ),
        };
        let sent = writer.mutate(mutation, json!({ "id": there.node_id }));
        sent.await.map_err(refused)?;
        done.note(what);
    }
    Ok(())
}

/// Make each change with a request of its own, and note in `done` those that are made.
async fn change_each(
    reader: &dyn GitHubReader,
    writer: &dyn GitHubWriter,
    hide: &RedactionBoundary,
    asked: ChangePull,
    done: &mut Done,
) -> Result<()> {
    let number = asked.number;
    let refused = |refusal: GitHubRefusal| refused(&refusal, hide);
    if asked.text.is_some() || asked.state.is_some() {
        let there = reader.get(&format!("pulls/{number}")).await;
        let there = there.and_then(|there| {
            serde_json::from_value::<There>(there).map_err(|_| GitHubProblem::Unreadable)
        });
        let there = there.map_err(|problem| failed(&problem))?;
        let body = there.body.as_deref().unwrap_or_default();
        // One that is there already was saved by an earlier try, whose later part was refused.
        let new = asked.text.filter(|new| plain_ends(body) != new.text);
        if let Some(new) = new {
            let text = new_text(new, body, hide)?;
            let path = format!("pulls/{number}");
            let sent = writer.send(GitHubMethod::Patch, &path, json!({ "body": text }));
            sent.await.map_err(refused)?;
            done.note("the description is saved");
        }
        if let Some(state) = asked.state {
            change_state(writer, hide, number, &there, state, done).await?;
        }
    }
    let labels = format!("issues/{number}/labels");
    if !asked.label.is_empty() {
        let body = json!({ "labels": asked.label });
        let sent = writer.send(GitHubMethod::Post, &labels, body);
        sent.await.map_err(refused)?;
        done.note("the labels are added");
    }
    for label in asked.unlabel {
        let path = format!("{labels}/{}", part(&label));
        let sent = writer.send(GitHubMethod::Delete, &path, json!({})).await;
        match sent {
            // Somebody was faster.
            Err(gone) if gone.status == Some(404) => {}
            sent => drop(sent.map_err(refused)?),
        }
        done.note(format!("the label {} is removed", title(&label)));
    }
    let reviewers = format!("pulls/{number}/requested_reviewers");
    for (method, people, what) in [
        (GitHubMethod::Post, asked.ask, "the reviews are asked for"),
        (
            GitHubMethod::Delete,
            asked.unask,
            "the reviews are no longer asked for",
        ),
    ] {
        if !people.is_empty() {
            let body = json!({ "reviewers": people });
            let sent = writer.send(method, &reviewers, body);
            sent.await.map_err(refused)?;
            done.note(what);
        }
    }
    Ok(())
}

/// A log as somebody reads it: without the times and the marks of GitHub Actions.
fn cleaned(raw: &str, cut: bool) -> (String, Option<u64>) {
    let mut lines: Vec<String> = Vec::new();
    let mut failed = None;
    // The first line of one that is cut is only a part.
    for line in raw.lines().skip(usize::from(cut)) {
        let line = line.trim_start_matches('\u{feff}');
        let line = match line.split_once(' ') {
            Some((time, rest))
                if time.ends_with('Z') && time.parse::<jiff::Timestamp>().is_ok() =>
            {
                rest
            }
            _ => line,
        };
        let line = display_safe(line);
        let line = if let Some(says) = line.strip_prefix("##[error]") {
            failed = Some(lines.len() as u64);
            format!("Error: {says}")
        } else if line.starts_with("##[endgroup]") {
            continue;
        } else if let Some((_, says)) = line.strip_prefix("##[").and_then(|it| it.split_once(']')) {
            says.to_owned()
        } else {
            line.into_owned()
        };
        lines.push(line);
    }
    (lines.join("\n"), failed)
}

async fn log(
    reader: &dyn GitHubReader,
    hide: &RedactionBoundary,
    job: u64,
) -> std::result::Result<CheckLog, GitHubProblem> {
    let about = format!("actions/jobs/{job}");
    let (about, raw) = tokio::try_join!(
        async { read::<Job>(reader.get(&about).await?, hide) },
        reader.job_log(job, LOG_MOST),
    )?;
    let steps = about.steps.unwrap_or_default();
    let mut log = CheckLog::default();
    let step = steps
        .into_iter()
        .find(|step| matches!(step.conclusion.as_deref(), Some("failure" | "timed_out")));
    log.step = step.map(|step| title(&step.name));
    log.cut = raw.len() >= LOG_MOST;
    (log.text, log.failed_line) = cleaned(&hide.redact_text(&raw), log.cut);
    Ok(log)
}

impl Pulling {
    pub(super) async fn choices(
        &self,
        reader: &dyn GitHubReader,
        hide: &RedactionBoundary,
    ) -> PullChoices {
        let Some(of) = reader.repository().await else {
            return no_choices(NoPulls::NoRepository, None);
        };
        let ask = async {
            let said = choices(reader, hide, &of, &self.faces)
                .await
                .unwrap_or_else(|problem| {
                    let (why, reason) = why(&problem);
                    no_choices(why, reason)
                });
            (lasts(said.why, FRESH), said)
        };
        self.choices.get(of.clone(), false, ask).await
    }

    pub(super) async fn change(
        &self,
        reader: &dyn GitHubReader,
        hide: &RedactionBoundary,
        asked: ChangePull,
    ) -> Result<()> {
        let writer = reader.owners_writer().await;
        let writer = writer.map_err(|problem| failed(&problem))?;
        let changed = change(reader, &*writer, hide, asked).await;
        // Also what was done before something was refused.
        self.changed();
        changed
    }

    pub(super) async fn rerun(
        &self,
        reader: &dyn GitHubReader,
        hide: &RedactionBoundary,
        asked: &RerunCheck,
    ) -> Result<()> {
        let writer = reader.owners_writer().await;
        let writer = writer.map_err(|problem| failed(&problem))?;
        let path = format!("actions/jobs/{}/rerun", asked.job);
        let sent = writer.send(GitHubMethod::Post, &path, Value::Object(Default::default()));
        sent.await.map_err(|refusal| refused(&refusal, hide))?;
        self.changed();
        Ok(())
    }
}

pub(super) async fn read_log(
    reader: &dyn GitHubReader,
    hide: &RedactionBoundary,
    asked: &ReadCheckLog,
) -> Result<CheckLog> {
    let log = log(reader, hide, asked.job).await;
    log.map_err(|problem| match problem {
        GitHubProblem::NoSuch => RpcError::of(
            ErrorCode::NotFound,
            "GitHub has no log of this check",
            "it can be too old, or still run",
        ),
        problem => failed(&problem),
    })
}

#[cfg(test)]
mod tests;
