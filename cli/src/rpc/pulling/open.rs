//! The open pull requests of a repository, and all that the page of one shows.
//!
//! The queries are fixed, and only read. What is in the answers was written by anyone.

use std::cmp::Reverse;
use std::time::Duration;

use jiff::Timestamp;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use servo_agent_core::RedactionBoundary;
use servo_agent_plugin_sdk::protocol::rpc::{
    CheckState, ClosedIssue, CommentPlace, NoPulls, OpenPull, OpenPulls, Pull, PullAnswer,
    PullArtifact, PullCheck, PullChecks, PullComment, PullCommit, PullFile, PullFileState,
    PullLabel, PullLeftOut, PullReview, PullState, PullText, ReviewState,
};
use servo_agent_plugin_sdk::{GitHubProblem, GitHubReader, GitHubRepository, display_safe};

use super::faces::Faces;
use super::{Pulling, lasts, title, why};

/// How long an answer is taken for what GitHub has.
const FRESH: Duration = Duration::from_secs(60);
/// The most bytes of one text.
const TEXT_MOST: usize = 64 * 1024;
/// The most comments, those on the code and the others together.
const COMMENTS_MOST: usize = 100;
/// How many files GitHub gives at a time, and how many times it is asked for them.
const FILES: u64 = 100;
const FILE_PAGES: u64 = 3;
/// How many lines of code a comment comes with.
const CODE_LINES: usize = 3;

/// What a list shows of each.
macro_rules! summary {
    () => {
        "fragment summary on PullRequest { number title state isDraft isCrossRepository \
         headRefName headRepositoryOwner { login } baseRefName author { login avatarUrl } updatedAt \
         totalCommentsCount \
         reviewRequests(first: 50) { nodes { requestedReviewer { ... on User { login } } } } \
         checked: commits(last: 1) { nodes { commit { statusCheckRollup { \
         contexts(first: 100) { totalCount nodes { __typename \
         ... on CheckRun { name status conclusion databaseId detailsUrl startedAt completedAt } \
         ... on StatusContext { context state targetUrl createdAt } } } } } } } }"
    };
}

pub(super) const LIST: &str = concat!(
    "query($owner: String!, $name: String!) { viewer { login } \
     repository(owner: $owner, name: $name) { \
     pullRequests(first: 100, states: OPEN, orderBy: { field: UPDATED_AT, direction: DESC }) { \
     totalCount nodes { ...summary } } } } ",
    summary!()
);

pub(super) const ONE: &str = concat!(
    "query($owner: String!, $name: String!, $number: Int!) { viewer { login } \
     repository(owner: $owner, name: $name) { pullRequest(number: $number) { ...summary \
     headRefOid body createdAt closedAt mergedBy { login avatarUrl } mergeable reviewDecision \
     additions deletions changedFiles \
     labels(first: 100) { nodes { name color } } \
     closingIssuesReferences(first: 50) { nodes { number title \
     repository { name owner { login } } } } \
     latestReviews(first: 50) { totalCount nodes { ...review } } \
     latestOpinionatedReviews(first: 50) { nodes { ...review } } \
     comments(last: 100) { totalCount nodes { author { login avatarUrl } body createdAt } } \
     reviewThreads(last: 100) { totalCount nodes { id isResolved isOutdated path \
     line startLine originalLine originalStartLine comments(last: 50) { totalCount nodes { \
     author { login avatarUrl } body createdAt diffHunk pullRequestReview { id } } } } } \
     commits(last: 100) { totalCount nodes { commit { oid message committedDate \
     author { name user { login avatarUrl } } statusCheckRollup { state } } } } } } } \
     fragment review on PullRequestReview { id state body submittedAt author { login avatarUrl } } ",
    summary!()
);

/// A part of what GitHub has. One that this login may not see is `null`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Part<T> {
    #[serde(default)]
    total_count: u64,
    nodes: Option<Vec<Option<T>>>,
}

impl<T> Part<T> {
    /// Those that are there, and how many GitHub has besides.
    fn split(part: Option<Self>) -> (Vec<T>, u64) {
        let Some(part) = part else {
            return (Vec::new(), 0);
        };
        let nodes: Vec<T> = part.nodes.into_iter().flatten().flatten().collect();
        let left = part.total_count.saturating_sub(nodes.len() as u64);
        (nodes, left)
    }

    fn all(part: Option<Self>) -> Vec<T> {
        Self::split(part).0
    }
}

#[derive(Deserialize)]
pub(super) struct Named {
    login: Option<String>,
}

pub(super) fn login(of: Option<Named>) -> Option<String> {
    of?.login.map(|login| title(&login))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    number: u64,
    title: String,
    state: String,
    is_draft: bool,
    is_cross_repository: bool,
    head_ref_name: String,
    head_repository_owner: Option<Named>,
    base_ref_name: String,
    author: Option<Named>,
    updated_at: Option<String>,
    total_comments_count: Option<u64>,
    review_requests: Option<Part<Asked>>,
    checked: Option<Part<Checked>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Asked {
    requested_reviewer: Option<Named>,
}

#[derive(Deserialize)]
struct Checked {
    commit: CheckedCommit,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckedCommit {
    status_check_rollup: Option<Rollup>,
}

#[derive(Deserialize)]
struct Rollup {
    contexts: Option<Part<Check>>,
}

/// A check run or a commit status, which have different names for the same things.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Check {
    #[serde(alias = "context")]
    name: String,
    /// Of a commit status.
    state: Option<String>,
    /// Of a check run.
    status: Option<String>,
    conclusion: Option<String>,
    database_id: Option<u64>,
    #[serde(alias = "targetUrl")]
    details_url: Option<String>,
    #[serde(alias = "createdAt")]
    started_at: Option<String>,
    completed_at: Option<String>,
}

impl Check {
    fn state(&self) -> CheckState {
        let state = self.state.as_deref().or(match self.status.as_deref() {
            Some("COMPLETED") => self.conclusion.as_deref(),
            _ => Some("PENDING"),
        });
        check_state(state)
    }
}

fn check_state(state: Option<&str>) -> CheckState {
    match state {
        Some("SUCCESS" | "NEUTRAL" | "SKIPPED") => CheckState::Passed,
        Some("PENDING" | "EXPECTED") => CheckState::Running,
        _ => CheckState::Failed,
    }
}

/// The checks as GitHub has them, and how many it has besides.
fn checks(checked: Option<Part<Checked>>) -> (Vec<PullCheck>, u64) {
    let rollup = Part::all(checked).pop();
    let rollup = rollup.and_then(|one| one.commit.status_check_rollup);
    let (found, left) = Part::split(rollup.and_then(|rollup| rollup.contexts));
    // A job that was run again is there twice.
    let mut once: Vec<Check> = Vec::with_capacity(found.len());
    for check in found {
        match once.iter_mut().find(|known| known.name == check.name) {
            Some(known) if known.database_id.is_some() && check.database_id > known.database_id => {
                *known = check;
            }
            // Two that only share a name both count.
            _ => once.push(check),
        }
    }
    let checks = once.into_iter().map(|raw| {
        let mut check = PullCheck::default();
        check.state = raw.state();
        check.name = title(&raw.name);
        check.started_at = time(raw.started_at);
        check.ended_at = time(raw.completed_at);
        check.job = raw
            .database_id
            .filter(|_| raw.details_url.as_deref().is_some_and(is_job));
        check.url = raw.details_url.filter(|url| is_page(url));
        check
    });
    (checks.collect(), left)
}

/// Whether an app can open what somebody gave as an address.
fn is_page(url: &str) -> bool {
    url.starts_with("https://")
        && url.len() <= 2048
        && url.bytes().all(|byte| byte.is_ascii_graphic())
}

/// Whether the page of a check run is the one of a job of GitHub Actions, which has the number
/// of the check run.
fn is_job(url: &str) -> bool {
    url.contains("/actions/runs/") && url.contains("/job/")
}

fn time(said: Option<String>) -> Option<String> {
    said.filter(|said| said.parse::<Timestamp>().is_ok())
}

pub(super) fn text(said: &str) -> PullText {
    let said = display_safe(said);
    let mut text = PullText::default();
    let end = said.floor_char_boundary(TEXT_MOST);
    text.cut = end < said.len();
    text.text = said[..end].to_owned();
    text
}

/// What stands in one line and names something, so that it is not made shorter.
fn name(said: &str) -> String {
    display_safe(said).replace(['\n', '\t'], " ")
}

/// A pull request for a list, all its checks, and how many more of those GitHub has.
fn summary(
    raw: Summary,
    me: Option<&str>,
    of: &GitHubRepository,
) -> (OpenPull, Vec<PullCheck>, u64) {
    let (checks, left) = checks(raw.checked);
    let mut pull = OpenPull::default();
    pull.number = raw.number;
    pull.title = title(&raw.title);
    pull.state = match raw.state.as_str() {
        "MERGED" => PullState::Merged,
        "OPEN" if raw.is_draft => PullState::Draft,
        "OPEN" => PullState::Open,
        _ => PullState::Closed,
    };
    pull.url = of.pull_url(raw.number);
    pull.branch = name(&raw.head_ref_name);
    pull.fork = match raw.is_cross_repository {
        true => login(raw.head_repository_owner),
        false => None,
    };
    pull.base = name(&raw.base_ref_name);
    pull.author = login(raw.author);
    pull.updated_at = time(raw.updated_at);
    pull.comments = raw.total_comments_count.unwrap_or(0);
    pull.checks = counted(&checks);
    pull.asks_me = me.is_some_and(|me| {
        Part::all(raw.review_requests)
            .into_iter()
            .filter_map(|asked| asked.requested_reviewer?.login)
            .any(|login| login == me)
    });
    (pull, checks, left)
}

fn counted(checks: &[PullCheck]) -> PullChecks {
    let of = |state: CheckState| checks.iter().filter(move |check| check.state == state);
    let mut counted = PullChecks::default();
    counted.passed = of(CheckState::Passed).count() as u64;
    counted.failed = of(CheckState::Failed).count() as u64;
    counted.running = of(CheckState::Running).count() as u64;
    let open = of(CheckState::Failed).chain(of(CheckState::Running));
    counted.open = open.cloned().collect();
    counted
}

#[derive(Deserialize)]
struct Data<T> {
    viewer: Option<Named>,
    repository: Option<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct List {
    pull_requests: Part<Summary>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct One {
    pull_request: Option<Whole>,
}

/// What the page of a pull request shows, apart from its files.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Whole {
    #[serde(flatten)]
    summary: Summary,
    head_ref_oid: String,
    body: String,
    created_at: Option<String>,
    closed_at: Option<String>,
    merged_by: Option<Named>,
    mergeable: Option<String>,
    review_decision: Option<String>,
    additions: u64,
    deletions: u64,
    changed_files: u64,
    labels: Option<Part<Label>>,
    closing_issues_references: Option<Part<Issue>>,
    latest_reviews: Option<Part<Review>>,
    latest_opinionated_reviews: Option<Part<Review>>,
    comments: Option<Part<Comment>>,
    review_threads: Option<Part<Thread>>,
    commits: Option<Part<Committed>>,
}

#[derive(Deserialize)]
pub(super) struct Label {
    name: String,
    color: String,
    description: Option<String>,
}

impl Label {
    pub(super) fn into_label(self) -> PullLabel {
        let is_color = self.color.len() == 6 && self.color.bytes().all(|it| it.is_ascii_hexdigit());
        let mut label = PullLabel::default();
        // It is asked for by its name.
        label.name = name(&self.name);
        label.color = is_color.then_some(self.color);
        let about = self.description.map(|about| title(&about));
        label.about = about.filter(|about| !about.is_empty());
        label
    }
}

#[derive(Deserialize)]
struct Issue {
    number: u64,
    title: String,
    repository: Place,
}

#[derive(Deserialize)]
struct Place {
    name: String,
    owner: Named,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Review {
    id: String,
    state: String,
    body: String,
    submitted_at: Option<String>,
    author: Option<Named>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Comment {
    author: Option<Named>,
    body: String,
    created_at: Option<String>,
    /// These two are only of one on the code.
    diff_hunk: Option<String>,
    pull_request_review: Option<Id>,
}

#[derive(Deserialize)]
struct Id {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Thread {
    id: String,
    is_resolved: bool,
    is_outdated: bool,
    path: String,
    line: Option<u64>,
    start_line: Option<u64>,
    original_line: Option<u64>,
    original_start_line: Option<u64>,
    comments: Option<Part<Comment>>,
}

#[derive(Deserialize)]
struct Committed {
    commit: Commit,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Commit {
    oid: String,
    message: String,
    committed_date: Option<String>,
    author: Option<Writer>,
    status_check_rollup: Option<Together>,
}

#[derive(Deserialize)]
struct Writer {
    name: Option<String>,
    user: Option<Named>,
}

#[derive(Deserialize)]
struct Together {
    state: String,
}

/// A file, as REST has it. GraphQL does not give the changes.
#[derive(Deserialize)]
struct File {
    filename: String,
    previous_filename: Option<String>,
    status: String,
    additions: u64,
    deletions: u64,
    patch: Option<String>,
}

/// Who was asked for a review, as REST has it. GraphQL refuses the whole query of a login that
/// may not read an organization's teams.
#[derive(Deserialize)]
struct Reviewers {
    users: Vec<Named>,
    teams: Vec<Team>,
}

#[derive(Deserialize)]
struct Team {
    name: String,
}

/// The last review of each person, where one with an opinion comes before one without.
fn reviews(latest: Option<Part<Review>>, opinions: Option<Part<Review>>) -> (Vec<PullReview>, u64) {
    let (latest, left) = Part::split(latest);
    let opinions = Part::all(opinions);
    let who = |review: &Review| {
        review
            .author
            .as_ref()
            .and_then(|author| author.login.clone())
    };
    let without = latest.into_iter().filter(|review| {
        let by = who(review);
        by.is_none() || !opinions.iter().any(|opinion| who(opinion) == by)
    });
    let without: Vec<Review> = without.collect();
    let mut all: Vec<PullReview> = opinions
        .into_iter()
        .chain(without)
        // The reader's own, which they have not sent yet.
        .filter(|review| review.state != "PENDING")
        .map(|raw| {
            let mut review = PullReview::default();
            review.id = raw.id;
            review.author = login(raw.author);
            review.state = match raw.state.as_str() {
                "APPROVED" => ReviewState::Approved,
                "CHANGES_REQUESTED" => ReviewState::ChangesRequested,
                "COMMENTED" => ReviewState::Commented,
                "DISMISSED" => ReviewState::Dismissed,
                _ => ReviewState::Other,
            };
            review.text = text(&raw.body);
            review.at = time(raw.submitted_at);
            review
        })
        .collect();
    all.sort_by(|one, other| one.at.cmp(&other.at));
    (all, left)
}

/// The newest comments, the oldest of them first, and how many there are besides.
fn comments(
    on_it: Option<Part<Comment>>,
    on_code: Option<Part<Thread>>,
) -> (Vec<PullComment>, u64) {
    let (on_it, mut left) = Part::split(on_it);
    let mut all: Vec<PullComment> = on_it.into_iter().map(comment).collect();
    let (threads, more) = Part::split(on_code);
    // Each has a comment at least.
    left += more;
    for thread in threads {
        let (said, more) = Part::split(thread.comments);
        left += more;
        let mut place = CommentPlace::default();
        place.thread = thread.id;
        place.path = name(&thread.path);
        place.end = thread.line.or(thread.original_line);
        place.start = match thread.line {
            Some(_) => thread.start_line,
            None => thread.original_start_line,
        };
        place.start = place.start.or(place.end);
        place.outdated = thread.is_outdated;
        place.resolved = thread.is_resolved;
        for raw in said {
            let mut place = place.clone();
            place.code = code(raw.diff_hunk.as_deref().unwrap_or_default());
            let mut comment = comment(raw);
            comment.place = Some(place);
            all.push(comment);
        }
    }
    // The comments of one time stay in the order that they were found in.
    all.sort_by_key(|comment| Reverse(comment.at.clone()));
    left += all.len().saturating_sub(COMMENTS_MOST) as u64;
    all.truncate(COMMENTS_MOST);
    all.sort_by(|one, other| one.at.cmp(&other.at));
    (all, left)
}

fn comment(raw: Comment) -> PullComment {
    let mut comment = PullComment::default();
    comment.author = login(raw.author);
    comment.text = text(&raw.body);
    comment.at = time(raw.created_at);
    comment.review = raw.pull_request_review.map(|review| review.id);
    comment
}

/// The end of a hunk, which is where the comment is.
fn code(hunk: &str) -> String {
    let hunk = text(hunk).text;
    let lines: Vec<&str> = hunk
        .lines()
        .filter(|line| !line.starts_with("@@"))
        .collect();
    lines[lines.len().saturating_sub(CODE_LINES)..].join("\n")
}

fn commit(raw: Committed) -> PullCommit {
    let raw = raw.commit;
    let mut commit = PullCommit::default();
    commit.id = raw.oid;
    commit.message = text(&raw.message);
    commit.author = raw
        .author
        .and_then(|author| login(author.user).or_else(|| author.name.map(|name| title(&name))));
    commit.at = time(raw.committed_date);
    let state = raw.status_check_rollup.map(|rollup| rollup.state);
    commit.checks = state.map(|state| check_state(Some(&state)));
    commit
}

fn file(raw: File) -> PullFile {
    let mut file = PullFile::default();
    file.path = name(&raw.filename);
    file.from = raw.previous_filename.map(|from| name(&from));
    file.state = match raw.status.as_str() {
        "added" => PullFileState::Added,
        "removed" => PullFileState::Removed,
        "modified" | "changed" => PullFileState::Modified,
        "renamed" => PullFileState::Renamed,
        "copied" => PullFileState::Copied,
        _ => PullFileState::Other,
    };
    file.added = raw.additions;
    file.removed = raw.deletions;
    file.patch = raw.patch.map(|patch| text(&patch));
    file
}

/// Something that is attached, as REST has it.
#[derive(Deserialize)]
struct Artifact {
    number: u64,
    name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    body: String,
    creator: Option<Named>,
    updated_by_actor: Option<Named>,
    commit_oid: Option<String>,
    updated_at: Option<String>,
}

fn artifact(raw: Artifact) -> PullArtifact {
    let mut artifact = PullArtifact::default();
    artifact.number = raw.number;
    artifact.name = title(&raw.name);
    // One of a kind that is new can't be read as Markdown either.
    artifact.page = raw.kind != "generic";
    if !artifact.page {
        artifact.text = text(&raw.body);
    }
    // REST names an app as a person would type it.
    artifact.author = login(raw.updated_by_actor.or(raw.creator))
        .map(|by| by.strip_suffix("[bot]").unwrap_or(&by).to_owned());
    artifact.at = time(raw.updated_at);
    artifact.commit = raw.commit_oid;
    artifact
}

impl Whole {
    fn into_pull(
        self,
        me: Option<&str>,
        asked: Reviewers,
        files: Vec<File>,
        artifacts: Vec<Artifact>,
        of: &GitHubRepository,
    ) -> Pull {
        let mut left_out = PullLeftOut::default();
        let mut pull = Pull::default();
        (pull.summary, pull.checks, left_out.checks) = summary(self.summary, me, of);
        pull.head = self.head_ref_oid;
        pull.text = text(&self.body);
        pull.created_at = time(self.created_at);
        pull.closed_at = time(self.closed_at);
        pull.merged_by = login(self.merged_by);
        let labels = Part::all(self.labels).into_iter().map(Label::into_label);
        pull.labels = labels.collect();
        let closes = Part::all(self.closing_issues_references).into_iter();
        pull.closes = closes.filter_map(|raw| closed(raw, of)).collect();
        pull.added = self.additions;
        pull.removed = self.deletions;
        pull.conflicts = match self.mergeable.as_deref() {
            Some("CONFLICTING") => Some(true),
            Some("MERGEABLE") => Some(false),
            _ => None,
        };
        pull.review = self
            .review_decision
            .map(|decision| match decision.as_str() {
                "APPROVED" => ReviewState::Approved,
                "CHANGES_REQUESTED" => ReviewState::ChangesRequested,
                "REVIEW_REQUIRED" => ReviewState::Required,
                _ => ReviewState::Other,
            });
        let teams = asked.teams.into_iter().map(|team| title(&team.name));
        let people = asked.users.into_iter().filter_map(|user| login(Some(user)));
        pull.asked = people.chain(teams).collect();
        (pull.reviews, left_out.reviews) =
            reviews(self.latest_reviews, self.latest_opinionated_reviews);
        (pull.comments, left_out.comments) = comments(self.comments, self.review_threads);
        let commits;
        (commits, left_out.commits) = Part::split(self.commits);
        pull.commits = commits.into_iter().map(commit).collect();
        left_out.files = self.changed_files.saturating_sub(files.len() as u64);
        pull.files = files.into_iter().map(file).collect();
        pull.artifacts = artifacts.into_iter().map(artifact).collect();
        pull.artifacts.sort_by_key(|one| Reverse(one.at.clone()));
        pull.left_out = left_out;
        pull
    }
}

fn closed(raw: Issue, of: &GitHubRepository) -> Option<ClosedIssue> {
    let place =
        GitHubRepository::new(&of.host, &raw.repository.owner.login?, &raw.repository.name)?;
    let mut issue = ClosedIssue::default();
    issue.number = raw.number;
    issue.title = title(&raw.title);
    issue.url = format!("{}/issues/{}", place.url(), raw.number);
    issue.repository = (place != *of).then(|| place.to_string());
    Some(issue)
}

/// What `said` holds, without the secrets that somebody left in it.
pub(super) fn read<T: DeserializeOwned>(
    mut said: Value,
    hide: &RedactionBoundary,
) -> Result<T, GitHubProblem> {
    hide.redact_json(&mut said);
    serde_json::from_value(said).map_err(|_| GitHubProblem::Unreadable)
}

/// What the answer to a query holds, and the login that asked.
fn answer<T: DeserializeOwned>(
    hide: &RedactionBoundary,
    mut said: Value,
) -> Result<(Option<String>, T), GitHubProblem> {
    let data: Data<T> = read(said["data"].take(), hide)?;
    let me = data.viewer.and_then(|viewer| viewer.login);
    Ok((me, data.repository.ok_or(GitHubProblem::NoSuch)?))
}

async fn list(
    reader: &dyn GitHubReader,
    hide: &RedactionBoundary,
    of: &GitHubRepository,
) -> Result<OpenPulls, GitHubProblem> {
    let (me, list): (_, List) = answer(hide, reader.query(LIST, None).await?)?;
    let (found, left) = Part::split(Some(list.pull_requests));
    let mut open = OpenPulls::default();
    let pulls = found
        .into_iter()
        .map(|raw| summary(raw, me.as_deref(), of).0);
    open.pulls = pulls.collect();
    open.more = left > 0;
    Ok(open)
}

async fn files(
    reader: &dyn GitHubReader,
    hide: &RedactionBoundary,
    number: u64,
    at: u64,
) -> Result<Vec<File>, GitHubProblem> {
    let path = format!("pulls/{number}/files?per_page={FILES}&page={at}");
    read(reader.get(&path).await?, hide)
}

/// What is attached to one. GitHub has this only for some, so without an answer there are none.
async fn artifacts(
    reader: &dyn GitHubReader,
    hide: &RedactionBoundary,
    of: &GitHubRepository,
    faces: &Faces,
    number: u64,
) -> Vec<Artifact> {
    // The newest of each, whichever commit it is about.
    let path = format!("pulls/{number}/artifacts?commit_oid=all&per_page=100");
    let said = reader.get(&path).await;
    said.and_then(|said| read(faces.learned(of, said), hide))
        .unwrap_or_default()
}

async fn whole(
    reader: &dyn GitHubReader,
    hide: &RedactionBoundary,
    of: &GitHubRepository,
    faces: &Faces,
    number: u64,
) -> Result<Pull, GitHubProblem> {
    let reviewers = format!("pulls/{number}/requested_reviewers");
    let (asked, mut found, (me, one), artifacts) = tokio::try_join!(
        async { read::<Reviewers>(faces.learned(of, reader.get(&reviewers).await?), hide) },
        files(reader, hide, number, 1),
        async {
            let said = reader.query(ONE, Some(number)).await?;
            answer::<One>(hide, faces.learned(of, said))
        },
        async { Ok(artifacts(reader, hide, of, faces, number).await) },
    )?;
    let one = one.pull_request.ok_or(GitHubProblem::NoSuch)?;
    let pages = one.changed_files.div_ceil(FILES).min(FILE_PAGES);
    for at in 2..=pages {
        found.extend(files(reader, hide, number, at).await?);
    }
    Ok(one.into_pull(me.as_deref(), asked, found, artifacts, of))
}

pub(super) fn no_list(why: NoPulls, reason: Option<String>) -> OpenPulls {
    let mut none = OpenPulls::default();
    none.why = Some(why);
    none.reason = reason;
    none
}

pub(super) fn no_pull(why: NoPulls, reason: Option<String>) -> PullAnswer {
    let mut none = PullAnswer::default();
    none.why = Some(why);
    none.reason = reason;
    none
}

impl Pulling {
    pub(super) async fn open(
        &self,
        reader: &dyn GitHubReader,
        hide: &RedactionBoundary,
        refresh: bool,
    ) -> OpenPulls {
        let Some(of) = reader.repository().await else {
            return no_list(NoPulls::NoRepository, None);
        };
        let ask = async {
            let mut said = list(reader, hide, &of).await.unwrap_or_else(|problem| {
                let (why, reason) = why(&problem);
                no_list(why, reason)
            });
            said.repository = Some(of.to_string());
            (lasts(said.why, FRESH), said)
        };
        self.open.get(of.clone(), refresh, ask).await
    }

    pub(super) async fn whole(
        &self,
        reader: &dyn GitHubReader,
        hide: &RedactionBoundary,
        number: u64,
        refresh: bool,
    ) -> PullAnswer {
        let Some(of) = reader.repository().await else {
            return no_pull(NoPulls::NoRepository, None);
        };
        let ask = async {
            let mut said = match whole(reader, hide, &of, &self.faces, number).await {
                Ok(pull) => {
                    let mut said = PullAnswer::default();
                    said.pull = Some(pull);
                    said
                }
                Err(problem) => {
                    let (why, reason) = why(&problem);
                    no_pull(why, reason)
                }
            };
            said.repository = Some(of.to_string());
            (lasts(said.why, FRESH), said)
        };
        self.whole.get((of.clone(), number), refresh, ask).await
    }
}

#[cfg(test)]
mod tests;
