//! What a command in the sandbox may do on GitHub with the owner's login.
//!
//! It may read what the login can. It may change only the repositories that the project has as
//! remotes, and there only issues, pull requests, and what is said about them.

use reqwest::{Method, Url};
use serde_json::{Map, Value};

use super::graphql::{self, Asks};
use crate::repository::Repository;

pub(super) const API: &str = "api.github.com";
/// The path that takes GraphQL.
pub(super) const GRAPHQL: &str = "/graphql";

/// Where GitHub sends a download. An address there is good without a login.
const DOWNLOADS: [&str; 3] = [
    ".githubusercontent.com",
    ".blob.core.windows.net",
    "codeload.github.com",
];

/// What begins a path that is read. What answers with another login is not among them.
const READ: [&str; 20] = [
    "",
    "advisories",
    "emojis",
    "events",
    "gists",
    "gitignore",
    "issues",
    "licenses",
    "meta",
    "notifications",
    "orgs",
    "organizations",
    "rate_limit",
    "repos",
    "repositories",
    "search",
    "teams",
    "user",
    "users",
    "versions",
];

/// What of a repository is changed through REST, as the method and the parts of the path after its
/// name. A `*` is any one part.
///
/// Nothing here or among the mutations merges, approves, or moves a branch that there is, and
/// nothing says that a check passed or that a thread is settled: [auto-merge] leaves those to the
/// owner. Nothing publishes either, or deletes what somebody wrote.
///
/// [auto-merge]: https://getservo.dev/reference/built-in-plugins/auto-merge/
const CHANGED: [(&str, &str); 32] = [
    ("DELETE", "issues/*/assignees"),
    ("DELETE", "issues/*/labels"),
    ("DELETE", "issues/*/labels/*"),
    ("DELETE", "issues/*/lock"),
    ("DELETE", "pulls/*/requested_reviewers"),
    ("PATCH", "issues/*"),
    ("PATCH", "issues/comments/*"),
    ("PATCH", "labels/*"),
    ("PATCH", "milestones/*"),
    ("PATCH", "pulls/*"),
    ("PATCH", "pulls/comments/*"),
    ("POST", "actions/jobs/*/rerun"),
    ("POST", "actions/runs/*/cancel"),
    ("POST", "actions/runs/*/rerun"),
    ("POST", "actions/runs/*/rerun-failed-jobs"),
    ("POST", "commits/*/comments"),
    ("POST", "issues"),
    ("POST", "issues/*/assignees"),
    ("POST", "issues/*/comments"),
    ("POST", "issues/*/labels"),
    ("POST", "issues/*/reactions"),
    ("POST", "issues/comments/*/reactions"),
    ("POST", "labels"),
    ("POST", "milestones"),
    ("POST", "pulls"),
    ("POST", "pulls/*/comments"),
    ("POST", "pulls/*/comments/*/replies"),
    ("POST", "pulls/*/requested_reviewers"),
    ("POST", "pulls/comments/*/reactions"),
    ("PUT", "issues/*/labels"),
    ("PUT", "issues/*/lock"),
    ("PUT", "pulls/*/update-branch"),
];

/// The mutations, each with what of its input names the thing that it changes.
const MUTATIONS: [(&str, &str); 32] = [
    ("addAssigneesToAssignable", "assignableId"),
    ("addComment", "subjectId"),
    ("addLabelsToLabelable", "labelableId"),
    ("addPullRequestReview", "pullRequestId"),
    ("addPullRequestReviewThread", "pullRequestId"),
    (
        "addPullRequestReviewThreadReply",
        "pullRequestReviewThreadId",
    ),
    ("addReaction", "subjectId"),
    ("clearLabelsFromLabelable", "labelableId"),
    ("closeIssue", "issueId"),
    ("closePullRequest", "pullRequestId"),
    ("convertPullRequestToDraft", "pullRequestId"),
    ("createIssue", "repositoryId"),
    ("createLinkedBranch", "issueId"),
    ("createPullRequest", "repositoryId"),
    ("lockLockable", "lockableId"),
    ("markPullRequestReadyForReview", "pullRequestId"),
    ("pinIssue", "issueId"),
    ("removeAssigneesFromAssignable", "assignableId"),
    ("removeLabelsFromLabelable", "labelableId"),
    ("removeReaction", "subjectId"),
    ("reopenIssue", "issueId"),
    ("reopenPullRequest", "pullRequestId"),
    ("replaceActorsForAssignable", "assignableId"),
    ("requestReviews", "pullRequestId"),
    ("requestReviewsByLogin", "pullRequestId"),
    ("revertPullRequest", "pullRequestId"),
    ("submitPullRequestReview", "pullRequestReviewId"),
    ("unlockLockable", "lockableId"),
    ("unpinIssue", "issueId"),
    ("updateIssue", "id"),
    ("updateIssueComment", "id"),
    ("updatePullRequest", "pullRequestId"),
];

/// Who can be named in a change without being in a repository.
const PEOPLE: [&str; 5] = ["Bot", "Mannequin", "Organization", "Team", "User"];

/// The most ids of one change, which is also what GitHub looks up at once.
const IDS_MAX: usize = 100;

/// Why a request is not passed on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    /// It changes something outside the project's repositories.
    Elsewhere(String),
    /// It is a change that is not made from the sandbox, in any repository.
    Kind(String),
    /// The project is read-only.
    ReadOnly,
    /// It goes somewhere else than GitHub, or asks for what is not handed on.
    Nowhere,
    /// It cannot be read.
    Unclear,
}

/// Where a request goes once it is allowed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Way {
    pub(super) to: Url,
    /// Whether the login goes along.
    pub(super) is_signed: bool,
}

/// What a request to the GraphQL API needs before it is passed on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Needs {
    Nothing,
    /// These have to be of the project: first what is changed, and then what else is named.
    Ids {
        change: String,
        ids: Vec<String>,
    },
}

/// Whose repositories can be changed.
#[derive(Clone, Copy, Debug)]
pub(super) struct Ours<'a> {
    pub(super) repositories: &'a [Repository],
    pub(super) read_only: bool,
}

impl Ours<'_> {
    fn has(&self, owner: &str, name: &str) -> bool {
        let same = |ours: &Repository| {
            ours.owner.eq_ignore_ascii_case(owner) && ours.name.eq_ignore_ascii_case(name)
        };
        self.repositories.iter().any(same)
    }
}

/// The way of a request for `target` at `host`, if it may go there. What is asked of the GraphQL
/// API has to go through [`query`] too.
pub(super) fn way(
    method: &Method,
    host: &str,
    target: &str,
    ours: Ours<'_>,
) -> Result<Way, Refusal> {
    let host = host.to_ascii_lowercase();
    let host = host.strip_suffix(":443").unwrap_or(&host);
    let to = Url::parse(&format!("https://{host}{target}")).map_err(|_| Refusal::Unclear)?;
    let path = target.split(['?', '#']).next().unwrap_or_default();
    // It is judged as GitHub gets it, and not as what it looked like before.
    if to.host_str() != Some(host) || to.port().is_some() || !target.starts_with('/') {
        return Err(Refusal::Unclear);
    }
    let reads = matches!(*method, Method::GET | Method::HEAD);
    if host != API {
        let is_download = DOWNLOADS
            .iter()
            .any(|known| host == *known || known.starts_with('.') && host.ends_with(known));
        return match is_download && reads {
            true => Ok(Way {
                to,
                is_signed: false,
            }),
            false => Err(Refusal::Nowhere),
        };
    }
    let hides = ["%2e", "%2f", "%5c", "\\", "//", ";"];
    let lower = path.to_ascii_lowercase();
    if to.path() != path || hides.iter().any(|it| lower.contains(it)) {
        return Err(Refusal::Unclear);
    }
    let way = Way {
        to,
        is_signed: true,
    };
    if path == GRAPHQL && *method == Method::POST && target == GRAPHQL {
        return Ok(way);
    }
    let parts: Vec<&str> = path[1..].split('/').collect();
    if reads {
        return match READ.contains(&parts[0]) {
            true => Ok(way),
            false => Err(Refusal::Nowhere),
        };
    }
    if ours.read_only {
        return Err(Refusal::ReadOnly);
    }
    let ["repos", owner, name, what @ ..] = parts.as_slice() else {
        return Err(Refusal::Kind(format!("{method} {path}")));
    };
    if !ours.has(owner, name) {
        return Err(Refusal::Elsewhere(format!("{owner}/{name}")));
    }
    let is_known = |(known, pattern): &(&str, &str)| {
        let pattern: Vec<&str> = pattern.split('/').collect();
        let mut both = pattern.iter().zip(what);
        *known == method.as_str()
            && pattern.len() == what.len()
            && both.all(|(pattern, part)| pattern == part || *pattern == "*" && !part.is_empty())
    };
    match CHANGED.iter().any(is_known) {
        true => Ok(way),
        false => Err(Refusal::Kind(format!("{method} {path}"))),
    }
}

/// What the GraphQL `query` with `variables` needs.
pub(super) fn query(
    query: &str,
    variables: &Map<String, Value>,
    ours: Ours<'_>,
) -> Result<Needs, Refusal> {
    let change = match graphql::read(query, variables).map_err(|_| Refusal::Unclear)? {
        Asks::Nothing => return Ok(Needs::Nothing),
        Asks::Change(change) => change,
    };
    if ours.read_only {
        return Err(Refusal::ReadOnly);
    }
    let known = MUTATIONS.iter().find(|(name, _)| *name == change.name);
    let Some((_, target)) = known else {
        return Err(Refusal::Kind(change.name));
    };
    if change.input.get("event") == Some(&Value::String("APPROVE".to_owned())) {
        return Err(Refusal::Kind("an approval".to_owned()));
    }
    // Without it GitHub would refuse the change, or make it to something that another one names.
    let Some(Value::String(target)) = change.input.get(*target) else {
        return Err(Refusal::Kind(change.name));
    };
    let mut ids = vec![target.clone()];
    all_ids(&change.input, &mut ids)?;
    if ids.len() > IDS_MAX {
        return Err(Refusal::Unclear);
    }
    Ok(Needs::Ids {
        change: change.name,
        ids,
    })
}

/// Add every id in `input` to `ids`.
fn all_ids(input: &Map<String, Value>, ids: &mut Vec<String>) -> Result<(), Refusal> {
    for (key, value) in input {
        let key = key.to_ascii_lowercase();
        // `expectedHeadOid` is a commit.
        let names = (key.ends_with("id") || key.ends_with("ids"))
            && !key.ends_with("oid")
            && key != "clientmutationid";
        let values = match value {
            Value::Array(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        };
        for value in values {
            match value {
                Value::Object(inner) => all_ids(inner, ids)?,
                Value::Null => {}
                Value::String(id) if names => {
                    if !ids.contains(id) {
                        ids.push(id.clone());
                    }
                }
                _ if names => return Err(Refusal::Unclear),
                // A list in a list, which no input of GitHub has.
                Value::Array(_) => return Err(Refusal::Unclear),
                _ => {}
            }
        }
    }
    Ok(())
}

/// The query that tells where `ids` are, and what the repositories are called now.
pub(super) fn whose(ids: &[String], ours: Ours<'_>) -> Value {
    let names = ours.repositories.iter().enumerate().map(|(at, ours)| {
        // Their parts hold nothing that would end a string.
        let Repository { owner, name, .. } = ours;
        format!("r{at}: repository(owner: \"{owner}\", name: \"{name}\") {{ nameWithOwner }} ")
    });
    let names: String = names.collect();
    let query = format!(
        "query($ids: [ID!]!) {{ {names}nodes(ids: $ids) {{ __typename \
         ... on Repository {{ nameWithOwner }} \
         ... on RepositoryNode {{ repository {{ nameWithOwner }} }} \
         ... on Label {{ repository {{ nameWithOwner }} }} \
         ... on Milestone {{ repository {{ nameWithOwner }} }} \
         ... on PullRequestReviewThread {{ repository {{ nameWithOwner }} }} }} }}"
    );
    serde_json::json!({ "query": query, "variables": { "ids": ids } })
}

/// Whether all of `ids` are in our repositories, going by GitHub's `answer` to [`whose`].
pub(super) fn are_ours(ids: &[String], answer: &Value, ours: Ours<'_>) -> Result<(), Refusal> {
    let data = &answer["data"];
    let now = (0..ours.repositories.len())
        .filter_map(|at| data[format!("r{at}")]["nameWithOwner"].as_str());
    let now: Vec<&str> = now.collect();
    let is_ours = |named: &str| {
        let listed = named
            .split_once('/')
            .is_some_and(|(owner, name)| ours.has(owner, name));
        listed || now.iter().any(|now| now.eq_ignore_ascii_case(named))
    };
    let nodes = data["nodes"].as_array().filter(|it| it.len() == ids.len());
    for (at, node) in nodes.ok_or(Refusal::Unclear)?.iter().enumerate() {
        let of = node["repository"]["nameWithOwner"]
            .as_str()
            .or(node["nameWithOwner"].as_str());
        let is_person = at > 0
            && node["__typename"]
                .as_str()
                .is_some_and(|kind| PEOPLE.contains(&kind));
        match of {
            Some(of) if is_ours(of) => {}
            Some(of) => return Err(Refusal::Elsewhere(of.to_owned())),
            None if is_person => {}
            None => return Err(Refusal::Elsewhere(ids[at].clone())),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
