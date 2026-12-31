//! Pull requests as GitHub has them.
//!
//! Everything in here but numbers and IDs was written by somebody: it is shown and handed on
//! as text, and decides nothing.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use servo_agent_sdk::{GitHubProblem, GitHubReader, GithubState, display_safe};

/// The most branches that are asked about at once, the last ones that were worked on.
const BRANCHES: usize = 20;

/// How many characters of a name that GitHub has are shown.
const NAME: usize = 100;

/// `text` on one line that draws as itself, with at most `most` characters.
pub(crate) fn line(text: &str, most: usize) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let line = display_safe(&words.join(" ")).trim().to_owned();
    if line.chars().count() <= most {
        return line;
    }
    line.chars().take(most - 1).chain(['…']).collect()
}

/// A short form of a commit's ID.
pub(crate) fn short(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}

/// How a check stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Stands {
    Runs,
    Passed,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Check {
    pub(crate) name: String,
    pub(crate) stands: Stands,
    /// The job whose log says what went wrong, for one of GitHub's own.
    pub(crate) job: Option<u64>,
    /// The workflow that job is of, and what it ran for.
    pub(crate) workflow: Option<(String, String)>,
    /// What it says of itself, for any other.
    pub(crate) says: String,
    pub(crate) url: Option<String>,
}

/// One pull request, without what was said on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pull {
    pub(crate) id: String,
    pub(crate) number: u64,
    pub(crate) title: String,
    pub(crate) state: GithubState,
    /// Whether its branch is in another repository.
    pub(crate) forked: bool,
    pub(crate) branch: String,
    /// The commit at the end of its branch.
    pub(crate) head: String,
    /// The branch it goes into.
    pub(crate) base: String,
    pub(crate) by: String,
    /// When it was opened, by GitHub's clock.
    pub(crate) opened_ms: Option<u64>,
    /// Whether GitHub can merge it without a conflict. `None` while it works that out.
    pub(crate) merges: Option<bool>,
    pub(crate) in_the_way: InTheWay,
    pub(crate) review: Review,
    /// Whether GitHub was told to merge it by itself.
    pub(crate) set_to_merge: bool,
    pub(crate) queued: bool,
    /// The commit it was merged as.
    pub(crate) merged_as: Option<String>,
    pub(crate) checks: Vec<Check>,
    /// How many threads of a review are open.
    pub(crate) threads: usize,
}

/// What GitHub says of merging it now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum InTheWay {
    Nothing,
    /// The base branch has commits that it has to have first.
    Behind,
    Blocked,
    /// A check that is not required has not passed.
    Unstable,
    #[default]
    Unknown,
}

/// What reviews are missing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Review {
    pub(crate) wants_changes: bool,
    pub(crate) required: bool,
    /// How many were asked for and have not come.
    pub(crate) asked: usize,
}

impl Pull {
    pub(crate) fn is_open(&self) -> bool {
        matches!(self.state, GithubState::Open | GithubState::Draft)
    }

    pub(crate) fn failed(&self) -> impl Iterator<Item = &Check> {
        self.checks
            .iter()
            .filter(|check| check.stands == Stands::Failed)
    }

    pub(crate) fn runs(&self) -> bool {
        self.running() > 0
    }

    /// How many checks still run.
    pub(crate) fn running(&self) -> usize {
        let checks = self.checks.iter();
        checks.filter(|check| check.stands == Stands::Runs).count()
    }

    /// Whether nothing that GitHub knows of is in the way of a merge.
    pub(crate) fn is_ready(&self) -> bool {
        self.state == GithubState::Open
            && self.waits_for().is_none()
            && self.in_the_way == InTheWay::Nothing
    }

    /// Whether nothing is in the way but commits of the base branch, which the repository
    /// wants it to have first.
    pub(crate) fn is_only_behind(&self) -> bool {
        let rest = Self {
            in_the_way: InTheWay::Nothing,
            ..self.clone()
        };
        self.in_the_way == InTheWay::Behind && rest.is_ready()
    }

    /// The first thing it waits for, in words.
    pub(crate) fn waits_for(&self) -> Option<String> {
        let failed = self.failed().count();
        let some = |count: usize, one: &str, many: &str| match count {
            1 => format!("1 {one}"),
            count => format!("{count} {many}"),
        };
        if self.merges == Some(false) {
            return Some("merge conflict".to_owned());
        }
        if failed > 0 {
            return Some(some(failed, "check failed", "checks failed"));
        }
        if self.threads > 0 {
            return Some(some(self.threads, "open comment", "open comments"));
        }
        if self.runs() {
            return Some("checks run".to_owned());
        }
        if self.review.wants_changes {
            return Some("a review asks for changes".to_owned());
        }
        if self.state == GithubState::Draft {
            return Some("draft, waits to be marked ready".to_owned());
        }
        if self.review.required || self.review.asked > 0 {
            return Some("waits for a review".to_owned());
        }
        match self.in_the_way {
            InTheWay::Nothing if self.merges.is_none() => Some("GitHub is checking".to_owned()),
            InTheWay::Nothing => None,
            InTheWay::Behind => Some("behind its base branch".to_owned()),
            InTheWay::Blocked => Some("blocked by a rule of the repository".to_owned()),
            InTheWay::Unstable => Some("a check has not passed".to_owned()),
            InTheWay::Unknown => Some("GitHub is checking".to_owned()),
        }
    }
}

/// How a repository merges, and who asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    /// The owner's name on GitHub.
    pub(crate) owner: String,
    pub(crate) default_branch: String,
    /// `merge`, `squash`, or `rebase`: the one GitHub offers the owner first.
    pub(crate) method: String,
}

/// Who wrote something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Who {
    pub(crate) name: String,
    /// Whether it is an app that an admin of the repository installed.
    pub(crate) is_app: bool,
}

/// One comment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Note {
    pub(crate) id: String,
    pub(crate) by: Who,
    pub(crate) text: String,
    pub(crate) at: String,
}

/// An open thread of a review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Thread {
    pub(crate) id: String,
    pub(crate) path: String,
    pub(crate) line: Option<u64>,
    pub(crate) from: Option<u64>,
    pub(crate) notes: Vec<Note>,
}

impl Thread {
    /// Where it is, such as `upload.rs, line 88`.
    pub(crate) fn place(&self) -> String {
        let file = self.path.rsplit('/').next().unwrap_or(&self.path);
        let file = line(file, NAME);
        match self.line {
            Some(number) => format!("{file}, line {number}"),
            None => file,
        }
    }
}

/// What was said on a pull request, and who worked on it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Talk {
    pub(crate) threads: Vec<Thread>,
    /// The reviews that ask for changes and say something.
    pub(crate) reviews: Vec<Note>,
    /// The conversation.
    pub(crate) comments: Vec<Note>,
    /// Its last commits, each with the name on GitHub of who wrote it, when it has one.
    pub(crate) commits: Vec<(String, Option<String>)>,
    /// The open pull requests below it that are merged with it.
    pub(crate) below: Vec<u64>,
}

const PULL: &str = "fragment pull on PullRequest { id number title state isDraft isCrossRepository \
headRefName headRefOid baseRefName createdAt author { login } mergeable mergeStateStatus reviewDecision \
autoMergeRequest { enabledAt } isInMergeQueue mergeCommit { oid } \
reviewRequests(first: 1) { totalCount } reviewThreads(first: 100) { nodes { isResolved } NEXT } \
commits(last: 1) { nodes { commit { statusCheckRollup { id contexts(first: 100) { nodes { \
CHECK } NEXT } } } } } }";

const CHECK: &str = "__typename ... on CheckRun { name status conclusion databaseId detailsUrl \
title summary checkSuite { app { slug } workflowRun { event workflow { name } } } } \
... on StatusContext { context state description targetUrl }";

const NEXT: &str = "pageInfo { hasNextPage endCursor }";
const BEFORE: &str = "pageInfo { hasPreviousPage startCursor }";

/// How many more pages of a list are read. One that goes on is not taken for a whole one.
const PAGES: usize = 20;

const PLACE: &str = "viewer { login } repository(owner: $owner, name: $name) { \
defaultBranchRef { name } viewerDefaultMergeMethod mergeCommitAllowed squashMergeAllowed \
rebaseMergeAllowed ";

const TALK: &str = "query($owner: String!, $name: String!, $number: Int!) { \
repository(owner: $owner, name: $name) { pullRequest(number: $number) { id \
reviewThreads(first: 100) { nodes { THREAD } NEXT } \
latestReviews(first: 50) { nodes { REVIEW } NEXT } \
comments(last: 50) { nodes { NOTE } } \
commits(last: 100) { nodes { COMMIT } BEFORE } STACK } } }";

const THREAD: &str =
    "id isResolved path line startLine comments(first: 50) { nodes { NOTE } NEXT }";
const REVIEW: &str = "id state body submittedAt author { __typename login }";
const NOTE: &str = "id body createdAt author { __typename login }";
const COMMIT: &str = "commit { oid author { user { login } } }";

/// `query` with the parts that its capital words stand for.
fn spelled(query: &str) -> String {
    [
        ("THREAD", THREAD),
        ("REVIEW", REVIEW),
        ("NOTE", NOTE),
        ("COMMIT", COMMIT),
        ("CHECK", CHECK),
        ("NEXT", NEXT),
        ("BEFORE", BEFORE),
    ]
    .into_iter()
    .fold(query.to_owned(), |query, (word, means)| {
        query.replace(word, means)
    })
}

/// An enterprise server can be too old to know of stacks.
const STACK: &str =
    "stack { entries(first: 50) { nodes { position pullRequest { number state } } } }";

/// Read the pull requests whose head is one of `branches`, and those with one of `numbers`.
/// Of several, those that GitHub doesn't have are left out.
pub(crate) async fn read(
    reader: &dyn GitHubReader,
    branches: &[String],
    numbers: &[u64],
) -> Result<(Place, Vec<Pull>), GitHubProblem> {
    let first = read_first(reader, branches, numbers).await;
    let alone = branches.is_empty() && numbers.len() == 1;
    let (place, mut pulls, more) = match first {
        // GitHub answers nothing at all when one of several is not there.
        Err(GitHubProblem::NoSuch) if !numbers.is_empty() && !alone => {
            let (place, mut pulls, more) = read_first(reader, branches, &[]).await?;
            for number in numbers {
                match read_first(reader, &[], &[*number]).await {
                    Ok((_, found, _)) => pulls.extend(found),
                    Err(GitHubProblem::NoSuch) => {}
                    Err(problem) => return Err(problem),
                }
            }
            (place, pulls, more)
        }
        first => first?,
    };
    if !more.is_empty() {
        let (_, rest, _) = read_first(reader, &[], &more).await?;
        for pull in rest {
            if !pulls.iter().any(|known| known.number == pull.number) {
                pulls.push(pull);
            }
        }
    }
    Ok((place, pulls))
}

/// The same, with the numbers of those on the branches that the answer had no room for.
async fn read_first(
    reader: &dyn GitHubReader,
    branches: &[String],
    numbers: &[u64],
) -> Result<(Place, Vec<Pull>, Vec<u64>), GitHubProblem> {
    let mut query = format!("query($owner: String!, $name: String!) {{ {PLACE}");
    for (at, branch) in branches.iter().rev().take(BRANCHES).enumerate() {
        let branch = Value::from(branch.as_str());
        query.push_str(&format!(
            "b{at}: pullRequests(headRefName: {branch}, first: 5, states: OPEN) \
             {{ nodes {{ ...pull }} {NEXT} }} "
        ));
    }
    for number in numbers {
        query.push_str(&format!(
            "n{number}: pullRequest(number: {number}) {{ ...pull }} "
        ));
    }
    query.push_str("} } ");
    if !branches.is_empty() || !numbers.is_empty() {
        query.push_str(&spelled(PULL));
    }
    let mut answer = reader.query(&query, None).await?;
    let data = answer.get_mut("data").ok_or(GitHubProblem::Unreadable)?;
    let place = place(data).ok_or(GitHubProblem::Unreadable)?;
    let repository = data.get_mut("repository").and_then(Value::as_object_mut);
    let mut pulls: Vec<Pull> = Vec::new();
    let mut more = Vec::new();
    for (name, held) in repository.ok_or(GitHubProblem::Unreadable)? {
        let branch = || {
            branches
                .iter()
                .rev()
                .nth(name.strip_prefix('b')?.parse().ok()?)
        };
        if let Some(cursor) = next_page(held, Way::On)?
            && let Some(branch) = branch()
        {
            more.extend(others_on(reader, branch, cursor).await?);
        }
        let nodes = if name.starts_with('n') && held.is_object() {
            std::slice::from_mut(held)
        } else if let Some(nodes) = held.get_mut("nodes").and_then(Value::as_array_mut) {
            nodes.as_mut_slice()
        } else {
            continue;
        };
        for node in nodes {
            whole(reader, node, &THREADS_OPEN).await?;
            let rollup = "/commits/nodes/0/commit/statusCheckRollup";
            if let Some(rollup) = node.pointer_mut(rollup) {
                whole(reader, rollup, &CHECKS).await?;
            }
            let raw = RawPull::deserialize(&*node).map_err(|_| GitHubProblem::Unreadable)?;
            let pull = raw.read();
            if !pulls.iter().any(|known| known.number == pull.number) {
                pulls.push(pull);
            }
        }
    }
    Ok((place, pulls, more))
}

/// Which way a list is read on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    /// From its beginning.
    On,
    /// From its end.
    Back,
}

/// A list that can go on past the first answer.
struct List {
    /// What it is of.
    on: &'static str,
    name: &'static str,
    /// What is asked of each.
    each: &'static str,
    way: Way,
}

const THREADS_OPEN: List = List {
    on: "PullRequest",
    name: "reviewThreads",
    each: "isResolved",
    way: Way::On,
};

const CHECKS: List = List {
    on: "StatusCheckRollup",
    name: "contexts",
    each: "CHECK",
    way: Way::On,
};

const THREADS: List = List {
    each: "THREAD",
    ..THREADS_OPEN
};

const REPLIES: List = List {
    on: "PullRequestReviewThread",
    name: "comments",
    each: "NOTE",
    way: Way::On,
};

const REVIEWS: List = List {
    name: "latestReviews",
    each: "REVIEW",
    ..THREADS_OPEN
};

const COMMITS: List = List {
    name: "commits",
    each: "COMMIT",
    way: Way::Back,
    ..THREADS_OPEN
};

/// Where `list` goes on, or `None` when that is all of it.
fn next_page(list: &Value, way: Way) -> Result<Option<String>, GitHubProblem> {
    let (more, cursor) = match way {
        Way::On => ("/pageInfo/hasNextPage", "/pageInfo/endCursor"),
        Way::Back => ("/pageInfo/hasPreviousPage", "/pageInfo/startCursor"),
    };
    if list.pointer(more).and_then(Value::as_bool) != Some(true) {
        return Ok(None);
    }
    let cursor = list.pointer(cursor).and_then(Value::as_str);
    cursor
        .map(|cursor| Some(cursor.to_owned()))
        .ok_or(GitHubProblem::Unreadable)
}

/// Read the rest of `list` in `holder`, so that nothing counts as not there that only had no
/// room in the first answer.
async fn whole(
    reader: &dyn GitHubReader,
    holder: &mut Value,
    list: &List,
) -> Result<(), GitHubProblem> {
    let List {
        on,
        name,
        each,
        way,
    } = list;
    let Some(held) = holder.get(name) else {
        return Ok(());
    };
    let Some(mut cursor) = next_page(held, *way)? else {
        return Ok(());
    };
    let id = holder.get("id").filter(|id| id.is_string()).cloned();
    let id = id.ok_or(GitHubProblem::Unreadable)?;
    let each = spelled(each);
    let (part, page) = match way {
        Way::On => ("first: 100, after", NEXT),
        Way::Back => ("last: 100, before", BEFORE),
    };
    for _ in 0..PAGES {
        let from = Value::from(cursor);
        let query = format!(
            "query($owner: String!, $name: String!) {{ \
             repository(owner: $owner, name: $name) {{ id }} node(id: {id}) {{ ... on {on} {{ \
             {name}({part}: {from}) {{ nodes {{ {each} }} {page} }} }} }} }}"
        );
        let mut answer = reader.query(&query, None).await?;
        let more = answer
            .pointer_mut(&format!("/data/node/{name}"))
            .ok_or(GitHubProblem::Unreadable)?;
        let next = next_page(more, *way)?;
        let fresh = more.get_mut("nodes").and_then(Value::as_array_mut);
        let fresh = std::mem::take(fresh.ok_or(GitHubProblem::Unreadable)?);
        let known = holder[*name].get_mut("nodes").and_then(Value::as_array_mut);
        let known = known.ok_or(GitHubProblem::Unreadable)?;
        let at = match way {
            Way::On => known.len(),
            Way::Back => 0,
        };
        known.splice(at..at, fresh);
        match next {
            Some(next) => cursor = next,
            None => return Ok(()),
        }
    }
    Err(GitHubProblem::Unreadable)
}

/// The open pull requests of `branch` after `cursor` that are not from another repository.
/// Anybody can open one from a fork whose branch has the same name.
async fn others_on(
    reader: &dyn GitHubReader,
    branch: &str,
    mut cursor: String,
) -> Result<Vec<u64>, GitHubProblem> {
    let branch = Value::from(branch);
    let mut numbers = Vec::new();
    for _ in 0..PAGES {
        let from = Value::from(cursor);
        let query = format!(
            "query($owner: String!, $name: String!) {{ \
             repository(owner: $owner, name: $name) {{ \
             pullRequests(headRefName: {branch}, first: 100, states: OPEN, after: {from}) {{ \
             nodes {{ number isCrossRepository }} {NEXT} }} }} }}"
        );
        let answer = reader.query(&query, None).await?;
        let list = answer
            .pointer("/data/repository/pullRequests")
            .ok_or(GitHubProblem::Unreadable)?;
        let nodes = list.get("nodes").and_then(Value::as_array);
        let own = nodes
            .ok_or(GitHubProblem::Unreadable)?
            .iter()
            .filter(|node| node["isCrossRepository"] == false);
        numbers.extend(own.filter_map(|node| node["number"].as_u64()));
        match next_page(list, Way::On)? {
            Some(next) => cursor = next,
            None => return Ok(numbers),
        }
    }
    Err(GitHubProblem::Unreadable)
}

/// Read what was said on the pull request `number`.
pub(crate) async fn talk(
    reader: &dyn GitHubReader,
    number: u64,
    on_github: bool,
) -> Result<Talk, GitHubProblem> {
    let query = spelled(TALK).replace("STACK", if on_github { STACK } else { "" });
    let mut answer = reader.query(&query, Some(number)).await?;
    let raw = answer
        .pointer_mut("/data/repository/pullRequest")
        .ok_or(GitHubProblem::Unreadable)?;
    for list in [&THREADS, &REVIEWS, &COMMITS] {
        whole(reader, raw, list).await?;
    }
    let threads = raw.pointer_mut("/reviewThreads/nodes");
    let threads = threads.and_then(Value::as_array_mut);
    for thread in threads.into_iter().flatten() {
        if thread["isResolved"] == false {
            whole(reader, thread, &REPLIES).await?;
        }
    }
    let raw = RawTalk::deserialize(&*raw).map_err(|_| GitHubProblem::Unreadable)?;
    Ok(raw.read(number))
}

/// Whether `name` can write to the repository.
pub(crate) async fn can_write(
    reader: &dyn GitHubReader,
    name: &str,
) -> Result<bool, GitHubProblem> {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
    if name.is_empty() || !name.bytes().all(plain) {
        return Ok(false);
    }
    let path = format!("collaborators/{name}/permission");
    match reader.get(&path).await {
        Ok(may) => Ok(matches!(
            may["permission"].as_str(),
            Some("admin" | "write")
        )),
        // Nobody that the repository knows.
        Err(GitHubProblem::NoSuch) => Ok(false),
        Err(problem) => Err(problem),
    }
}

fn place(data: &Value) -> Option<Place> {
    let text = |at: &str| data.pointer(at)?.as_str().map(str::to_owned);
    let allows = |method: &str| {
        let at = match method {
            "merge" => "/repository/mergeCommitAllowed",
            "squash" => "/repository/squashMergeAllowed",
            _ => "/repository/rebaseMergeAllowed",
        };
        data.pointer(at).and_then(Value::as_bool) == Some(true)
    };
    let offered = text("/repository/viewerDefaultMergeMethod")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let method = if allows(&offered) {
        offered
    } else {
        let first = ["merge", "squash", "rebase"]
            .into_iter()
            .find(|method| allows(method));
        first.unwrap_or("merge").to_owned()
    };
    Some(Place {
        owner: text("/viewer/login")?,
        default_branch: text("/repository/defaultBranchRef/name").unwrap_or_default(),
        method,
    })
}

/// A list as GraphQL answers with it. What the login may not see is missing.
#[derive(Deserialize)]
struct Nodes<T> {
    nodes: Vec<Option<T>>,
}

impl<T> Nodes<T> {
    fn all(self) -> impl Iterator<Item = T> {
        self.nodes.into_iter().flatten()
    }
}

#[derive(Deserialize)]
struct Login {
    #[serde(rename = "__typename", default)]
    kind: String,
    login: String,
}

impl Login {
    fn who(this: Option<Self>) -> Who {
        // Of an account that is gone nothing is left but this name.
        this.map_or_else(
            || Who {
                name: "ghost".to_owned(),
                is_app: false,
            },
            |login| Who {
                name: line(&login.login, NAME),
                is_app: login.kind == "Bot",
            },
        )
    }
}

#[derive(Deserialize)]
struct Oid {
    oid: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Count {
    total_count: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Resolved {
    is_resolved: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPull {
    id: String,
    number: u64,
    title: String,
    state: String,
    is_draft: bool,
    is_cross_repository: bool,
    head_ref_name: String,
    head_ref_oid: String,
    base_ref_name: String,
    created_at: Option<jiff::Timestamp>,
    author: Option<Login>,
    mergeable: String,
    merge_state_status: String,
    review_decision: Option<String>,
    auto_merge_request: Option<Value>,
    #[serde(default)]
    is_in_merge_queue: bool,
    merge_commit: Option<Oid>,
    review_requests: Option<Count>,
    review_threads: Nodes<Resolved>,
    commits: Nodes<Value>,
}

impl RawPull {
    fn read(self) -> Pull {
        let state = match (self.state.as_str(), self.is_draft) {
            ("MERGED", _) => GithubState::Merged,
            ("CLOSED", _) => GithubState::Closed,
            (_, true) => GithubState::Draft,
            (_, false) => GithubState::Open,
        };
        let decision = self.review_decision.as_deref();
        let checks = self.commits.all().last().and_then(|last| {
            let at = "/commit/statusCheckRollup/contexts/nodes";
            last.pointer(at)?.as_array().map(|all| checks(all))
        });
        Pull {
            id: self.id,
            number: self.number,
            title: line(&self.title, 200),
            state,
            forked: self.is_cross_repository,
            branch: self.head_ref_name,
            head: self.head_ref_oid,
            base: self.base_ref_name,
            by: Login::who(self.author).name,
            opened_ms: self
                .created_at
                .and_then(|at| u64::try_from(at.as_millisecond()).ok()),
            merges: match self.mergeable.as_str() {
                "MERGEABLE" => Some(true),
                "CONFLICTING" => Some(false),
                _ => None,
            },
            in_the_way: match self.merge_state_status.as_str() {
                "CLEAN" | "HAS_HOOKS" => InTheWay::Nothing,
                "BEHIND" => InTheWay::Behind,
                "UNSTABLE" => InTheWay::Unstable,
                "BLOCKED" | "DIRTY" | "DRAFT" => InTheWay::Blocked,
                _ => InTheWay::Unknown,
            },
            review: Review {
                wants_changes: decision == Some("CHANGES_REQUESTED"),
                required: decision == Some("REVIEW_REQUIRED"),
                asked: self.review_requests.map_or(0, |asked| asked.total_count),
            },
            set_to_merge: self.auto_merge_request.is_some(),
            queued: self.is_in_merge_queue,
            merged_as: self.merge_commit.map(|commit| commit.oid),
            checks: checks_once(checks.unwrap_or_default()),
            threads: self
                .review_threads
                .all()
                .filter(|thread| !thread.is_resolved)
                .count(),
        }
    }
}

/// A job that was run again is there twice, the last time last.
fn checks_once(checks: Vec<Check>) -> Vec<Check> {
    let mut once: Vec<Check> = Vec::with_capacity(checks.len());
    for check in checks {
        let is_same =
            |known: &&mut Check| known.name == check.name && known.workflow == check.workflow;
        match once.iter_mut().find(is_same) {
            Some(known) if known.job.is_some() && check.job > known.job => *known = check,
            // Two that only share a name both count.
            _ => once.push(check),
        }
    }
    once
}

fn checks(all: &[Value]) -> Vec<Check> {
    all.iter().map(check).collect()
}

fn check(raw: &Value) -> Check {
    let text = |name: &str| raw.get(name).and_then(Value::as_str);
    let state = text("state").or_else(|| match text("status") {
        Some("COMPLETED") => text("conclusion"),
        _ => Some("PENDING"),
    });
    let stands = match state {
        Some("SUCCESS" | "NEUTRAL" | "SKIPPED") => Stands::Passed,
        Some("PENDING" | "EXPECTED") => Stands::Runs,
        _ => Stands::Failed,
    };
    let own = raw.pointer("/checkSuite/app/slug").and_then(Value::as_str);
    let job = raw.get("databaseId").and_then(Value::as_u64);
    let says: Vec<&str> = ["title", "summary", "description"]
        .into_iter()
        .filter_map(text)
        .filter(|said| !said.trim().is_empty())
        .collect();
    let workflow = raw.pointer("/checkSuite/workflowRun").and_then(|run| {
        let workflow = run.pointer("/workflow/name")?.as_str()?;
        let event = run.get("event")?.as_str()?;
        Some((workflow.to_owned(), event.to_owned()))
    });
    let url = text("detailsUrl").or_else(|| text("targetUrl"));
    let is_page = |url: &&str| {
        url.starts_with("https://")
            && url.len() <= 2048
            && url.bytes().all(|byte| byte.is_ascii_graphic())
    };
    Check {
        name: line(
            text("name").or_else(|| text("context")).unwrap_or("check"),
            NAME,
        ),
        stands,
        job: job.filter(|_| own == Some("github-actions")),
        workflow,
        says: says.join("\n\n"),
        url: url.filter(is_page).map(str::to_owned),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawNote {
    id: String,
    body: String,
    #[serde(alias = "submittedAt")]
    created_at: Option<String>,
    author: Option<Login>,
    #[serde(default)]
    state: String,
}

impl RawNote {
    fn read(self) -> Note {
        Note {
            id: self.id,
            by: Login::who(self.author),
            text: self.body,
            at: self.created_at.unwrap_or_default(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawThread {
    id: String,
    is_resolved: bool,
    path: String,
    line: Option<u64>,
    start_line: Option<u64>,
    comments: Nodes<RawNote>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawTalk {
    review_threads: Nodes<RawThread>,
    latest_reviews: Option<Nodes<RawNote>>,
    comments: Nodes<RawNote>,
    commits: Nodes<Value>,
    #[serde(default)]
    stack: Option<Value>,
}

impl RawTalk {
    fn read(self, number: u64) -> Talk {
        let threads = self
            .review_threads
            .all()
            .filter(|thread| !thread.is_resolved);
        let reviews = self.latest_reviews.map(|all| {
            all.all()
                .filter(|review| review.state == "CHANGES_REQUESTED")
                .map(RawNote::read)
                .filter(|review| !review.text.trim().is_empty())
                .collect()
        });
        Talk {
            threads: threads
                .map(|thread| Thread {
                    id: thread.id,
                    path: line(&thread.path, 500),
                    line: thread.line,
                    from: thread.start_line,
                    notes: thread.comments.all().map(RawNote::read).collect(),
                })
                .collect(),
            reviews: reviews.unwrap_or_default(),
            comments: self.comments.all().map(RawNote::read).collect(),
            commits: self
                .commits
                .all()
                .filter_map(|node| {
                    let oid = node.pointer("/commit/oid")?.as_str()?.to_owned();
                    let by = node.pointer("/commit/author/user/login");
                    Some((oid, by.and_then(Value::as_str).map(str::to_owned)))
                })
                .collect(),
            below: below(self.stack.as_ref(), number),
        }
    }
}

/// The open pull requests under `number` in its stack.
fn below(stack: Option<&Value>, number: u64) -> Vec<u64> {
    let entries = stack
        .and_then(|stack| stack.pointer("/entries/nodes"))
        .and_then(Value::as_array);
    let mut entries: Vec<(u64, u64, bool)> = entries
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let place = entry.get("position")?.as_u64()?;
            let pull = entry.pointer("/pullRequest/number")?.as_u64()?;
            let state = entry.pointer("/pullRequest/state")?.as_str()?;
            Some((place, pull, state == "OPEN"))
        })
        .collect();
    entries.sort_unstable();
    entries
        .into_iter()
        .take_while(|(_, pull, _)| *pull != number)
        .filter_map(|(_, pull, open)| open.then_some(pull))
        .collect()
}

#[cfg(test)]
mod tests;
