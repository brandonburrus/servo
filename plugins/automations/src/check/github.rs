//! What happens in a repository on GitHub, asked with the login of the owner's `gh`.
//!
//! Anybody can write there. So what is taken from a title, a text, or the name of a check goes
//! by who wrote it, whoever caused the event.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{GitHubProblem, GitHubReader, GitHubRepository, RunItem};

use super::{Branches, Found, Known, Missed, Place, Source, TAKEN, listed, many};
use crate::state::Fix;

const EXAMPLE: &str = "`github: { repo: owner/name, event: ci_failed }`";

/// The host of the repositories that can be watched.
const GITHUB: &str = "github.com";

/// How it begins when `gh` cannot be used, which only the owner can change.
pub(super) const NO_LOGIN: &str = "gh is not";

/// How many issues, pull requests, or branches are looked at, those that changed last.
const LATEST: usize = 50;

/// How many IDs are remembered, which is more than one look can find.
const IDS_MAX: usize = 5_000;

/// How far before the last look something still counts as new. GitHub shows it a moment later
/// than it happened, and its clock is not this one.
const LATER: SignedDuration = SignedDuration::from_secs(5 * 60);

/// The most of a text that a run is given.
const TEXT_MAX: usize = 16 * 1024;

/// The longest name of a label on GitHub.
const LABEL_MAX: usize = 50;

/// How a check that ended is said to have failed.
const FAILED: [&str; 4] = ["FAILURE", "TIMED_OUT", "STARTUP_FAILURE", "ERROR"];

/// What to look for, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Watch {
    pub(crate) repository: GitHubRepository,
    pub(crate) event: Event,
    /// Only what is about an issue or a pull request that the owner opened.
    pub(crate) mine: bool,
    /// Whether the text of people counts who cannot write to the repository.
    pub(crate) anyone: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    CiFailed,
    ReviewRequested,
    Assigned,
    Labeled(String),
    Commented,
}

pub(super) fn read(value: Value) -> Result<Source, String> {
    let said = |why: String| format!("on: github: {why}; write {EXAMPLE}");
    let Value::Object(mut map) = value else {
        return Err(said("it needs repo and event".to_owned()));
    };
    let mut text = |key: &str| match map.remove(key) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(other) => Err(said(format!("{key} is {other}, and must be text"))),
    };
    let repo = text("repo")?.ok_or_else(|| said("it needs repo".to_owned()))?;
    let parts = repo.split_once('/');
    let repository = parts.and_then(|(owner, name)| GitHubRepository::new(GITHUB, owner, name));
    let repository = repository.ok_or_else(|| {
        said(format!(
            "repo is \"{repo}\", and must be owner/name on {GITHUB}"
        ))
    })?;
    let (event, label, by) = (text("event")?, text("label")?, text("by")?);
    let event = match (event.as_deref(), label) {
        (Some("labeled"), Some(label)) => {
            let plain = |c: char| !c.is_control() && c != '"' && c != '\\';
            let fits = !label.trim().is_empty() && label.chars().count() <= LABEL_MAX;
            if !fits || !label.chars().all(plain) {
                return Err(said(format!("label is \"{label}\", which names no label")));
            }
            Event::Labeled(label)
        }
        (Some("labeled"), None) => {
            return Err(said("labeled needs label, such as label: bug".to_owned()));
        }
        (_, Some(_)) => return Err(said("label is only for event: labeled".to_owned())),
        (Some("ci_failed"), None) => Event::CiFailed,
        (Some("review_requested"), None) => Event::ReviewRequested,
        (Some("assigned"), None) => Event::Assigned,
        (Some("commented"), None) => Event::Commented,
        (event, None) => {
            return Err(said(format!(
                "event is {}, and must be ci_failed, review_requested, assigned, labeled, or \
                 commented",
                event.unwrap_or("missing")
            )));
        }
    };
    let mine = match map.remove("mine") {
        None => false,
        Some(Value::Bool(_)) if event == Event::ReviewRequested => {
            return Err(said(
                "mine is not for review_requested, which is about you already".to_owned(),
            ));
        }
        Some(Value::Bool(mine)) => mine,
        Some(other) => return Err(said(format!("mine is {other}, and must be true or false"))),
    };
    let anyone = match by.as_deref() {
        None => false,
        Some("anyone") => true,
        Some(other) => {
            return Err(said(format!(
                "by is {other}, and can only be anyone; without it only people who can write to \
                 the repository count"
            )));
        }
    };
    if let Some(key) = map.keys().next() {
        return Err(said(format!("{key} is not a setting of github")));
    }
    Ok(Source::GitHub(Watch {
        repository,
        event,
        mine,
        anyone,
    }))
}

impl Watch {
    /// When it starts a run, in a sentence.
    pub(crate) fn when(&self) -> String {
        let repository = &self.repository;
        let yours = |what: &str| match self.mine {
            true => format!(" on {what} of yours"),
            false => String::new(),
        };
        match &self.event {
            Event::CiFailed => {
                format!(
                    "when a check fails{} in {repository}",
                    yours("a pull request")
                )
            }
            Event::ReviewRequested => format!("when your review is asked for in {repository}"),
            Event::Assigned => format!(
                "when {} in {repository} is assigned to you",
                match self.mine {
                    true => "an issue or pull request of yours",
                    false => "an issue or pull request",
                }
            ),
            Event::Labeled(label) => {
                let yours = if self.mine { " of yours" } else { "" };
                format!(
                    "when an issue or pull request{yours} in {repository} gets the label {label}"
                )
            }
            Event::Commented => format!(
                "when someone comments{} in {repository}",
                yours("an issue or pull request")
            ),
        }
    }

    /// The same in a few words, for a list.
    pub(crate) fn short(&self) -> String {
        match &self.event {
            Event::CiFailed => "When a check fails".to_owned(),
            Event::ReviewRequested => "When a review is asked".to_owned(),
            Event::Assigned => "When assigned to you".to_owned(),
            Event::Labeled(label) => format!("When labeled {label}"),
            Event::Commented => "When someone comments".to_owned(),
        }
    }

    /// What tells it from another check. Who may write changes nothing about what is new.
    pub(crate) fn key(&self) -> String {
        let event = match &self.event {
            Event::CiFailed => "ci_failed".to_owned(),
            Event::ReviewRequested => "review_requested".to_owned(),
            Event::Assigned => "assigned".to_owned(),
            Event::Labeled(label) => format!("labeled {label}"),
            Event::Commented => "commented".to_owned(),
        };
        let mine = if self.mine { " mine" } else { "" };
        format!("github {} {event}{mine}", self.repository)
    }

    /// What started a run, in words that go on from "because of".
    pub(crate) fn trigger(&self) -> &'static str {
        match &self.event {
            Event::CiFailed => "a failed check on GitHub",
            Event::ReviewRequested => "a request for a review on GitHub",
            Event::Assigned => "something assigned on GitHub",
            Event::Labeled(_) => "a label on GitHub",
            Event::Commented => "a comment on GitHub",
        }
    }

    /// The search on GitHub for what is looked at, as a text of GraphQL.
    fn search(&self) -> String {
        let mut words = format!("repo:{}", self.repository);
        match &self.event {
            Event::CiFailed => words.push_str(" is:pr is:open"),
            Event::ReviewRequested => words.push_str(" is:pr is:open review-requested:@me"),
            Event::Assigned => words.push_str(" is:open assignee:@me"),
            Event::Labeled(label) => words.push_str(&format!(" label:\"{label}\"")),
            Event::Commented => {}
        }
        if self.mine {
            words.push_str(" author:@me");
        }
        words.push_str(" sort:updated-desc");
        Value::from(words).to_string()
    }
}

pub(super) async fn ask(
    place: &Place<'_>,
    watch: &Watch,
    before: Option<&Known>,
) -> Result<Found, Missed> {
    let gh = place
        .gh
        .ok_or_else(|| Missed::Problem("gh was not found when it was turned on".to_owned()))?;
    let reader = place.host.github(place.cwd, gh, &watch.repository).await;
    let reader = reader.map_err(|error| Missed::Login(error.to_string()))?;
    let known = match before {
        Some(Known::GitHub(ids)) => Some(ids),
        _ => None,
    };
    let look = Look {
        place,
        watch,
        writers: Writers {
            reader,
            known: BTreeMap::new(),
        },
        since: place.before.unwrap_or(place.now),
        known,
    };
    let found = match watch.event {
        Event::CiFailed => look.failures().await,
        _ => look.events().await,
    };
    found.map_err(missed)
}

fn missed(problem: GitHubProblem) -> Missed {
    match problem {
        GitHubProblem::NotSignedIn(host) => {
            Missed::Login(format!("{NO_LOGIN} logged in to {host}"))
        }
        GitHubProblem::NotInstalled | GitHubProblem::RateLimit => {
            Missed::Login(problem.to_string())
        }
        GitHubProblem::NoSuch => Missed::Problem(
            "there is no such repository, or your login has no access to it".to_owned(),
        ),
        other => Missed::Problem(other.to_string()),
    }
}

/// What is known of a repository from the looks before.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, Deserialize)]
pub(crate) struct Ids {
    seen: Vec<String>,
    /// Those that were new, and more than one look takes.
    #[serde(default)]
    owed: Vec<String>,
}

/// Who can write to the repository, each asked once.
struct Writers {
    reader: Arc<dyn GitHubReader>,
    known: BTreeMap<String, bool>,
}

impl Writers {
    async fn has(&mut self, login: &str) -> Result<bool, GitHubProblem> {
        if let Some(known) = self.known.get(login) {
            return Ok(*known);
        }
        // An app is `name[bot]` there, and its rights are not those of a person.
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
        let can = if login.is_empty() || !login.bytes().all(plain) {
            false
        } else {
            let path = format!("collaborators/{login}/permission");
            match self.reader.get(&path).await {
                Ok(may) => matches!(may["permission"].as_str(), Some("admin" | "write")),
                // Nobody that the repository knows, or the owner may not ask.
                Err(GitHubProblem::NoSuch) => false,
                Err(problem) => return Err(problem),
            }
        };
        self.known.insert(login.to_owned(), can);
        Ok(can)
    }
}

#[derive(Deserialize)]
struct Login {
    login: String,
}

/// Who did something, or nobody that GitHub still knows.
fn name_of(who: Option<&Login>) -> &str {
    who.map_or("", |who| who.login.as_str())
}

#[derive(Deserialize)]
struct Nodes<T> {
    nodes: Vec<Option<T>>,
}

impl<T> Nodes<T> {
    fn each(self) -> impl Iterator<Item = T> {
        self.nodes.into_iter().flatten()
    }
}

/// Everything that one answer says.
#[derive(Deserialize)]
struct Answer<S> {
    viewer: Login,
    search: Page<S>,
    #[serde(default)]
    repository: Option<RawRepository>,
}

#[derive(Deserialize)]
struct Page<T> {
    #[serde(rename = "issueCount")]
    count: usize,
    nodes: Vec<Option<T>>,
}

#[derive(Deserialize)]
struct RawRepository {
    #[serde(rename = "defaultBranchRef", default)]
    default: Option<RawBranch>,
}

#[derive(Deserialize)]
struct RawBranch {
    name: String,
    target: RawCommit,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPull {
    number: u64,
    title: String,
    url: String,
    author: Option<Login>,
    head_ref_name: String,
    head_repository: Option<Named>,
    commits: Nodes<AtCommit>,
}

#[derive(Deserialize)]
struct Named {
    #[serde(rename = "nameWithOwner")]
    name: String,
}

#[derive(Deserialize)]
struct AtCommit {
    commit: RawCommit,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawCommit {
    oid: String,
    url: String,
    author: Option<Author>,
    status_check_rollup: Option<Rollup>,
}

#[derive(Deserialize)]
struct Author {
    user: Option<Login>,
}

#[derive(Deserialize)]
struct Rollup {
    #[serde(default)]
    state: String,
    contexts: Option<Nodes<Context>>,
}

/// One check of a commit: of an app, or a status that something else set.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Context {
    name: Option<String>,
    conclusion: Option<String>,
    completed_at: Option<Timestamp>,
    details_url: Option<String>,
    context: Option<String>,
    state: Option<String>,
    target_url: Option<String>,
    created_at: Option<Timestamp>,
}

impl Context {
    fn has_failed(&self) -> bool {
        let how = self.conclusion.as_deref().or(self.state.as_deref());
        how.is_some_and(|how| FAILED.contains(&how))
    }

    fn ended(&self) -> Option<Timestamp> {
        self.completed_at.or(self.created_at)
    }
}

/// A commit at the end of a branch, with its checks.
struct Tip {
    fix: Fix,
    commit: RawCommit,
    /// The title and the address of the pull request, and who opened it.
    pull: Option<(String, String, String)>,
}

impl Tip {
    fn of_pull(repository: &GitHubRepository, pull: RawPull) -> Option<Self> {
        let head = pull.head_repository.map(|head| head.name);
        let head = head.unwrap_or_else(|| "?".to_owned());
        let branch = pull.head_ref_name;
        Some(Self {
            fix: Fix {
                key: format!("{repository} {head}:{branch}"),
                branch,
                pull: Some(pull.number),
                checks: Vec::new(),
                own: false,
            },
            commit: pull.commits.each().last()?.commit,
            pull: Some((
                pull.title,
                pull.url,
                name_of(pull.author.as_ref()).to_owned(),
            )),
        })
    }

    fn of_default(repository: &GitHubRepository, branch: RawBranch) -> Self {
        Self {
            fix: Fix {
                key: format!("{repository} {repository}:{}", branch.name),
                branch: branch.name,
                pull: None,
                checks: Vec::new(),
                own: false,
            },
            commit: branch.target,
            pull: None,
        }
    }

    fn state(&self) -> &str {
        let rollup = self.commit.status_check_rollup.as_ref();
        rollup.map_or("", |rollup| rollup.state.as_str())
    }
}

/// Something that happened, before anybody's words are read.
struct Happened {
    id: String,
    at: Timestamp,
    /// Who did it.
    by: String,
    number: u64,
    /// `issue` or `pull request`.
    kind: &'static str,
    url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSubject {
    #[serde(rename = "__typename")]
    kind: String,
    number: u64,
    url: String,
    timeline_items: Option<Nodes<RawEvent>>,
    comments: Option<Nodes<RawEvent>>,
    reviews: Option<Nodes<RawEvent>>,
}

/// An event of a timeline, a comment, or a review.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawEvent {
    id: Option<String>,
    created_at: Option<Timestamp>,
    url: Option<String>,
    actor: Option<Login>,
    author: Option<Login>,
    label: Option<Label>,
    requested_reviewer: Option<Reviewer>,
    assignee: Option<Reviewer>,
    /// Those of a review, on single lines.
    comments: Option<Nodes<RawEvent>>,
}

#[derive(Deserialize)]
struct Label {
    name: String,
}

/// A person, or else a team.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Reviewer {
    login: Option<String>,
}

/// The words of an issue, a pull request, or a comment.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Words {
    title: String,
    body: String,
    author: Option<Login>,
}

/// The checks of a commit. The rest of what is wanted of it is asked for apart, because only
/// few of them have failed.
const COMMIT: &str = "oid url author{user{login}} statusCheckRollup{state}";

const PULL: &str = "number title url author{login} headRefName \
                    headRepository{nameWithOwner} commits(last:1){nodes{commit{COMMIT}}}";

const COMMENT: &str = "id createdAt url author{login}";

struct Look<'a> {
    place: &'a Place<'a>,
    watch: &'a Watch,
    writers: Writers,
    since: Timestamp,
    /// Absent at the first look.
    known: Option<&'a Ids>,
}

impl Look<'_> {
    async fn query<T: DeserializeOwned>(&self, query: &str) -> Result<T, GitHubProblem> {
        let mut answer = self.writers.reader.query(query, None).await?;
        let data = answer.get_mut("data").map(Value::take);
        let data = data.ok_or(GitHubProblem::Unreadable)?;
        T::deserialize(data).map_err(|_| GitHubProblem::Unreadable)
    }

    /// Whether nothing was known of `id`, about something that happened at `at`.
    fn is_new(&self, id: &str, at: Option<Timestamp>) -> bool {
        let Some(known) = self.known else {
            return false;
        };
        let has = |ids: &[String]| ids.iter().any(|known| known == id);
        // An old one can turn up among the latest because something else changed there.
        let recent = at.is_some_and(|at| self.since.duration_since(at) <= LATER);
        has(&known.owed) || recent && !has(&known.seen)
    }

    /// Whether the words of `login` count. What `viewer` wrote is the owner's.
    async fn counts(&mut self, login: &str, viewer: &str) -> Result<bool, GitHubProblem> {
        Ok(self.watch.anyone || login == viewer || self.writers.has(login).await?)
    }

    /// What is known after this look, which saw the IDs `there`, of which `owed` wait.
    fn after(&self, there: Vec<String>, owed: Vec<String>) -> Known {
        let seen: BTreeSet<&str> = there.iter().map(String::as_str).collect();
        let before = self.known.map(|known| known.seen.as_slice());
        let before = before.unwrap_or_default().iter();
        // What is there stays the longest.
        let mut all: Vec<_> = before
            .filter(|id| !seen.contains(id.as_str()))
            .cloned()
            .collect();
        all.extend(there.iter().filter(|id| !owed.contains(id)).cloned());
        all.drain(..all.len().saturating_sub(IDS_MAX));
        Known::GitHub(Ids { seen: all, owed })
    }

    /// The commits whose checks have failed.
    async fn failures(mut self) -> Result<Found, GitHubProblem> {
        let watch = self.watch;
        let default = match watch.mine {
            true => String::new(),
            false => " defaultBranchRef{name target{oid ... on Commit{url author{user{login}} \
                      statusCheckRollup{state}}}}"
                .to_owned(),
        };
        let query = format!(
            "query($owner:String!,$name:String!){{viewer{{login}} \
             repository(owner:$owner,name:$name){{nameWithOwner{default}}} \
             search(query:{},type:ISSUE,first:{LATEST}){{issueCount nodes{{... on PullRequest\
             {{{}}}}}}}}}",
            watch.search(),
            PULL.replace("COMMIT", COMMIT)
        );
        let answer: Answer<Map<String, Value>> = self.query(&query).await?;
        let viewer = answer.viewer.login;
        let whole = answer.search.count <= LATEST;
        let mut tips = Vec::new();
        for pull in answer.search.nodes.into_iter().flatten() {
            let pull = RawPull::deserialize(Value::Object(pull));
            let pull = pull.map_err(|_| GitHubProblem::Unreadable)?;
            tips.extend(Tip::of_pull(&watch.repository, pull));
        }
        let default = answer.repository.and_then(|there| there.default);
        tips.extend(default.map(|branch| Tip::of_default(&watch.repository, branch)));

        let mut branches = Branches {
            repository: watch.repository.to_string(),
            passing: BTreeSet::new(),
            there: whole.then(BTreeSet::new),
        };
        let mut found = Found::nothing(Known::GitHub(Ids::default()));
        let (mut there, mut owed) = (Vec::new(), Vec::new());
        for tip in tips {
            if let Some(there) = &mut branches.there {
                there.insert(tip.fix.key.clone());
            }
            if tip.state() == "SUCCESS" {
                branches.passing.insert(tip.fix.key.clone());
            }
            if !matches!(tip.state(), "FAILURE" | "ERROR") || there.contains(&tip.commit.oid) {
                continue;
            }
            let oid = tip.commit.oid.clone();
            let is_known = match self.known {
                Some(known) => known.seen.contains(&oid),
                // The first look starts nothing, so nothing more has to be known of it.
                None => true,
            };
            there.push(oid.clone());
            if is_known && (!self.place.trial || found.seen.len() == TAKEN) {
                found.unread += 1;
                continue;
            }
            if !is_known && found.items.len() == TAKEN {
                owed.push(oid);
                continue;
            }
            let contexts = self.contexts(&oid).await?;
            if !is_known && !contexts.iter().any(Context::has_failed) {
                // One that was only canceled can go on, and fail then.
                there.pop();
                continue;
            }
            // When the last of its checks ended. Until then GitHub can say that it waits.
            let ended = contexts.iter().map(Context::ended).max().flatten();
            let is_new = self.is_new(&oid, ended);
            if is_new || self.place.trial {
                let (item, fix) = self.failure(tip, &contexts, &viewer).await?;
                match is_new {
                    true => {
                        found.fixes.insert(oid, fix);
                        found.items.push(item);
                    }
                    false => found.seen.push(item),
                }
            }
        }
        found.known = self.after(there, owed);
        found.branches = Some(branches);
        Ok(found)
    }

    /// The checks of the commit `oid`.
    async fn contexts(&self, oid: &str) -> Result<Vec<Context>, GitHubProblem> {
        #[derive(Deserialize)]
        struct There {
            repository: Option<Object>,
        }
        #[derive(Deserialize)]
        struct Object {
            object: Option<RawCommit>,
        }
        let query = format!(
            "query($owner:String!,$name:String!){{repository(owner:$owner,name:$name)\
             {{object(oid:{}){{... on Commit{{oid statusCheckRollup{{state contexts(first:100)\
             {{nodes{{... on CheckRun{{name conclusion completedAt detailsUrl}} \
             ... on StatusContext{{context state createdAt targetUrl}}}}}}}}}}}}}}}}",
            Value::from(oid)
        );
        let answer: There = self.query(&query).await?;
        let commit = answer.repository.and_then(|there| there.object);
        let rollup = commit.and_then(|commit| commit.status_check_rollup);
        let contexts = rollup.and_then(|rollup| rollup.contexts);
        Ok(contexts.map_or_else(Vec::new, |contexts| contexts.each().collect()))
    }

    /// The commit at `tip` as an item, with the branch that is to be fixed.
    async fn failure(
        &mut self,
        tip: Tip,
        contexts: &[Context],
        viewer: &str,
    ) -> Result<(RunItem, Fix), GitHubProblem> {
        let Tip {
            mut fix,
            commit,
            pull,
        } = tip;
        let author = commit.author.and_then(|author| author.user);
        fix.own = name_of(author.as_ref()) == viewer;
        // A pull request brings its own checks along, and so their names.
        let counts = match &pull {
            Some((_, _, author)) => self.counts(author, viewer).await?,
            None => true,
        };
        let failed: Vec<_> = contexts.iter().filter(|check| check.has_failed()).collect();
        let name = |check: &Context| {
            let name = check.name.as_ref().or(check.context.as_ref());
            name.cloned().unwrap_or_else(|| "a check".to_owned())
        };
        let how = match (failed.as_slice(), counts) {
            ([one], true) => format!("{} failed", name(one)),
            ([], _) => "a check failed".to_owned(),
            (more, _) => format!("{} failed", many(more.len(), "check", "checks")),
        };
        let (title, url) = match &pull {
            Some((title, url, _)) => {
                let number = fix.pull.unwrap_or_default();
                let title = match counts {
                    true => format!("#{number} {title}: {how}"),
                    false => format!("#{number}: {how}"),
                };
                (title, url.clone())
            }
            None => (format!("{}: {how}", fix.branch), commit.url.clone()),
        };
        let mut lines = Vec::new();
        if counts {
            fix.checks = failed.iter().map(|check| name(check)).collect();
            lines.push(format!("Branch: {}", fix.branch));
        }
        lines.push(format!("Commit: {}", commit.oid));
        if counts {
            lines.push("Checks that failed:".to_owned());
            let checks: Vec<_> = failed
                .iter()
                .map(|check| {
                    let url = check.details_url.as_ref().or(check.target_url.as_ref());
                    let url = url.map_or_else(String::new, |url| format!(" {url}"));
                    format!("- {}{url}", name(check))
                })
                .collect();
            lines.push(listed(&checks));
        } else {
            let (_, _, author) = pull.unwrap_or_default();
            lines.push(left_out(
                "The title, the branch, and the names of the checks are",
                &author,
            ));
        }
        let item = RunItem::new(commit.oid, title)
            .with_text(cut(&lines.join("\n")))
            .with_url(url)
            .with_by_stranger(!counts);
        Ok((item, fix))
    }

    /// The requests for a review, what was assigned, labels, or comments.
    async fn events(mut self) -> Result<Found, GitHubProblem> {
        let watch = self.watch;
        let (of_issue, of_pull) = match &watch.event {
            Event::Commented => {
                let comments = format!("comments(last:20){{nodes{{{COMMENT}}}}}");
                let reviews = format!(
                    "{comments} reviews(last:10){{nodes{{id createdAt:submittedAt url \
                     author{{login}} comments(first:20){{nodes{{{COMMENT}}}}}}}}}"
                );
                (comments, reviews)
            }
            Event::Labeled(_) => {
                let labels = "timelineItems(itemTypes:[LABELED_EVENT],last:20){nodes{\
                              ... on LabeledEvent{id createdAt actor{login} label{name}}}}";
                (labels.to_owned(), labels.to_owned())
            }
            Event::Assigned => {
                let assigned = "timelineItems(itemTypes:[ASSIGNED_EVENT],last:20){nodes{\
                                ... on AssignedEvent{id createdAt actor{login} \
                                assignee{... on User{login}}}}}";
                (assigned.to_owned(), assigned.to_owned())
            }
            _ => {
                let requests = "timelineItems(itemTypes:[REVIEW_REQUESTED_EVENT],last:20){nodes{\
                                ... on ReviewRequestedEvent{id createdAt actor{login} \
                                requestedReviewer{... on User{login}}}}}";
                ("title".to_owned(), requests.to_owned())
            }
        };
        let query = format!(
            "query($owner:String!,$name:String!){{viewer{{login}} \
             repository(owner:$owner,name:$name){{nameWithOwner}} \
             search(query:{},type:ISSUE,first:{LATEST}){{issueCount nodes{{__typename \
             ... on Issue{{number url {of_issue}}} ... on PullRequest{{number url {of_pull}}}}}}}}}",
            watch.search()
        );
        let answer: Answer<RawSubject> = self.query(&query).await?;
        let viewer = answer.viewer.login;
        let subjects = answer.search.nodes.into_iter().flatten();
        let mut happened: Vec<_> = subjects
            .flat_map(|subject| happened(subject, &watch.event, &viewer))
            .collect();
        happened.sort_by_key(|one| one.at);

        let mut found = Found::nothing(Known::GitHub(Ids::default()));
        let (mut there, mut owed) = (Vec::new(), Vec::new());
        for one in happened {
            there.push(one.id.clone());
            let is_new = self.is_new(&one.id, Some(one.at));
            if !is_new && !self.place.trial {
                found.unread += 1;
                continue;
            }
            if is_new && one.by == viewer && self.place.worked_at(one.at).next().is_some() {
                found.passed.push(format!(
                    "{} on #{} came from your login while an automation worked",
                    watch.event.what(),
                    one.number
                ));
                continue;
            }
            if is_new && found.items.len() == TAKEN {
                owed.push(one.id);
                continue;
            }
            // Enough of them to see what it finds.
            if !is_new && found.seen.len() == TAKEN {
                continue;
            }
            let Some(item) = self.item(&one, &viewer).await? else {
                continue;
            };
            match is_new {
                true => found.items.push(item),
                false => found.seen.push(item),
            }
        }
        found.known = self.after(there, owed);
        Ok(found)
    }

    /// `one` as an item, unless it says nothing.
    async fn item(
        &mut self,
        one: &Happened,
        viewer: &str,
    ) -> Result<Option<RunItem>, GitHubProblem> {
        #[derive(Deserialize)]
        struct There {
            repository: Option<Subject>,
            #[serde(default)]
            node: Option<Words>,
        }
        #[derive(Deserialize)]
        struct Subject {
            subject: Option<Words>,
        }
        let comments = self.watch.event == Event::Commented;
        // The text of an issue says nothing about a comment on it, and can be long.
        let of_subject = match comments {
            true => "title author{login}",
            false => "title body author{login}",
        };
        let node = match comments {
            true => format!(
                " node(id:{}){{... on IssueComment{{body}} ... on PullRequestReview{{body}} \
                 ... on PullRequestReviewComment{{body}}}}",
                Value::from(one.id.as_str())
            ),
            false => String::new(),
        };
        let query = format!(
            "query($owner:String!,$name:String!){{repository(owner:$owner,name:$name)\
             {{subject:issueOrPullRequest(number:{}){{... on Issue{{{of_subject}}} \
             ... on PullRequest{{{of_subject}}}}}}}{node}}}",
            one.number
        );
        let answer: There = self.query(&query).await?;
        let subject = answer.repository.and_then(|there| there.subject);
        // It can have been deleted since.
        let Some(subject) = subject else {
            return Ok(None);
        };
        let opened_by = name_of(subject.author.as_ref()).to_owned();
        let titled = self.counts(&opened_by, viewer).await?;
        let (number, kind) = (one.number, one.kind);
        let by = match one.by.as_str() {
            "" => "somebody",
            by => by,
        };
        let title = match titled {
            true => format!("#{number} {}", subject.title),
            false => format!("#{number}"),
        };
        let (title, first, words, author) = match &self.watch.event {
            Event::Commented => {
                let body = answer.node.unwrap_or_default().body;
                // As of an approval without a word.
                if body.trim().is_empty() {
                    return Ok(None);
                }
                (
                    format!("{title}: comment by {by}"),
                    format!("{by} commented on {kind} #{number}."),
                    body,
                    one.by.clone(),
                )
            }
            Event::Labeled(label) => (
                format!("{title}: label {label}"),
                format!("{by} gave {kind} #{number} the label {label}."),
                subject.body,
                opened_by,
            ),
            Event::Assigned => (
                format!("{title}: assigned to you"),
                match one.by == viewer {
                    true => format!("The user assigned {kind} #{number} to themselves."),
                    false => format!("{by} assigned {kind} #{number} to the user."),
                },
                subject.body,
                opened_by,
            ),
            _ => (
                format!("{title}: review requested"),
                format!("{by} asked for your review of {kind} #{number}."),
                subject.body,
                opened_by,
            ),
        };
        let what = match comments {
            true => "What it says is",
            false => "The title and the text are",
        };
        let counts = self.counts(&author, viewer).await?;
        let rest = match counts {
            true => words,
            false => left_out(what, &author),
        };
        let text = cut(&format!("{first}\n\n{}", rest.trim()));
        Ok(Some(
            RunItem::new(one.id.as_str(), title)
                .with_text(text.trim_end())
                .with_url(one.url.as_str())
                .with_by_stranger(!(titled && counts)),
        ))
    }
}

impl Event {
    /// One of them, at the start of a sentence.
    fn what(&self) -> &'static str {
        match self {
            Self::CiFailed => "A failed check",
            Self::ReviewRequested => "A request for a review",
            Self::Assigned => "An assignment",
            Self::Labeled(_) => "A label",
            Self::Commented => "A comment",
        }
    }
}

/// What happened to `subject` that `event` waits for.
fn happened(subject: RawSubject, event: &Event, viewer: &str) -> Vec<Happened> {
    let RawSubject {
        kind,
        number,
        url,
        timeline_items,
        comments,
        reviews,
    } = subject;
    let kind = match kind.as_str() {
        "Issue" => "issue",
        _ => "pull request",
    };
    let mut events: Vec<RawEvent> = Vec::new();
    for nodes in [timeline_items, comments, reviews].into_iter().flatten() {
        for mut one in nodes.each() {
            events.extend(one.comments.take().into_iter().flat_map(Nodes::each));
            events.push(one);
        }
    }
    let wanted = |one: &RawEvent| match event {
        Event::Labeled(label) => {
            let given = one.label.as_ref();
            // GitHub takes no notice of case in the name of a label.
            given.is_some_and(|given| given.name.to_lowercase() == label.to_lowercase())
        }
        // One of a team is the owner's too, as the search says.
        Event::ReviewRequested => {
            let of = one.requested_reviewer.as_ref();
            of.and_then(|of| of.login.as_deref())
                .is_none_or(|of| of == viewer)
        }
        // Somebody else can be assigned there as well.
        Event::Assigned => {
            let to = one.assignee.as_ref();
            to.and_then(|to| to.login.as_deref()) == Some(viewer)
        }
        _ => true,
    };
    let events = events.into_iter().filter(wanted);
    events
        .filter_map(|one| {
            let by = one.actor.as_ref().or(one.author.as_ref());
            Some(Happened {
                by: name_of(by).to_owned(),
                id: one.id?,
                // A review that is not sent yet has none.
                at: one.created_at?,
                number,
                kind,
                url: one.url.unwrap_or_else(|| url.clone()),
            })
        })
        .collect()
}

fn left_out(what: &str, author: &str) -> String {
    let who = match author {
        "" => "whoever wrote them",
        author => author,
    };
    format!("{what} left out, because {who} cannot write to the repository.")
}

/// The first part of `text`, when it is long.
fn cut(text: &str) -> String {
    match text.len() > TEXT_MAX {
        true => format!("{}…", &text[..text.floor_char_boundary(TEXT_MAX)]),
        false => text.to_owned(),
    }
}

#[cfg(test)]
pub(crate) mod tests;
