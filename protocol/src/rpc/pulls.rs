//! The pull requests of a project, for an app that shows them. Only [`ChangePull`] and
//! [`RerunCheck`] change something.
//!
//! Every text in them was written by somebody on GitHub, so it is data. Each is cut where it is
//! long, and `cut` says so. Times are as GitHub gives them, such as `2026-01-05T10:00:00Z`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{NoPulls, PullState};

/// List the open pull requests of a project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListOpenPulls {
    pub root: PathBuf,
    /// Ask GitHub now, and do not take what it said within the last minute.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refresh: bool,
}

impl ListOpenPulls {
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            refresh: false,
        }
    }

    with_fields!(with_refresh => refresh: bool);
}

/// Read one pull request of a project, whatever its state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadPull {
    pub root: PathBuf,
    pub number: u64,
    /// Ask GitHub now, and do not take what it said within the last minute.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refresh: bool,
}

impl ReadPull {
    #[must_use]
    pub fn new(root: PathBuf, number: u64) -> Self {
        Self {
            root,
            number,
            refresh: false,
        }
    }

    with_fields!(with_refresh => refresh: bool);
}

/// List whom a pull request of a project can ask for a review, and the labels it can have.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListPullChoices {
    pub root: PathBuf,
}

impl ListPullChoices {
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }
}

/// Whom a pull request can ask, and its labels, as they were at most a minute ago.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PullChoices {
    /// The logins of who has access to the repository. Teams are not among them.
    pub people: Vec<String>,
    pub labels: Vec<PullLabel>,
    /// Why there are none to show, when that is not because there are none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<NoPulls>,
    /// What went wrong, when `why` is `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Change a pull request in the owner's name, because they did so at the app.
///
/// What is asked for is done in this order, and the first thing that GitHub refuses is the
/// answer. What was done before it stays.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ChangePull {
    pub root: PathBuf,
    pub number: u64,
    /// What it says about itself from now on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<NewPullText>,
    /// The names of labels to add, and to take away.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub label: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unlabel: Vec<String>,
    /// The logins of whom to ask for a review, also once more, and of whom to ask no longer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ask: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unask: Vec<String>,
    /// Make it a draft, open, or closed, whatever it is now. A merged one stays merged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<PullState>,
}

impl ChangePull {
    #[must_use]
    pub fn new(root: PathBuf, number: u64) -> Self {
        Self {
            root,
            number,
            text: None,
            label: Vec::new(),
            unlabel: Vec::new(),
            ask: Vec::new(),
            unask: Vec::new(),
            state: None,
        }
    }

    with_fields!(
        with_text => text: Option<NewPullText>,
        with_label => label: Vec<String>,
        with_unlabel => unlabel: Vec<String>,
        with_ask => ask: Vec<String>,
        with_unask => unask: Vec<String>,
        with_state => state: Option<PullState>,
    );
}

/// A new text for a pull request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct NewPullText {
    /// Markdown.
    pub text: String,
    /// The text that was changed, as [`Pull::text`] had it. With another one there now, nothing
    /// is changed.
    pub was: String,
}

impl NewPullText {
    #[must_use]
    pub fn new(text: impl Into<String>, was: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            was: was.into(),
        }
    }
}

/// Read the end of the log of a check, by its [`PullCheck::job`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadCheckLog {
    pub root: PathBuf,
    pub job: u64,
}

impl ReadCheckLog {
    #[must_use]
    pub fn new(root: PathBuf, job: u64) -> Self {
        Self { root, job }
    }
}

/// What a check wrote. Whoever runs it chose the words.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CheckLog {
    /// The step that failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    pub text: String,
    /// The number of the line in `text` that says what failed, where one does. The first is 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_line: Option<u64>,
    /// Whether the beginning is missing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
}

/// Read the picture of somebody whom an answer about the pull requests of `root` named.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadFace {
    pub root: PathBuf,
    /// Their login, as that answer has it.
    pub login: String,
}

impl ReadFace {
    #[must_use]
    pub fn new(root: PathBuf, login: impl Into<String>) -> Self {
        Self {
            root,
            login: login.into(),
        }
    }
}

/// The picture of somebody on GitHub. It is empty when there is none to show.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Face {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_b64: Option<String>,
    /// What the bytes are: `image/png`, `image/jpeg`, `image/gif`, or `image/webp`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
}

/// Have a check run again, by its [`PullCheck::job`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RerunCheck {
    pub root: PathBuf,
    pub job: u64,
}

impl RerunCheck {
    #[must_use]
    pub fn new(root: PathBuf, job: u64) -> Self {
        Self { root, job }
    }
}

/// The open pull requests of a project, as they were at most a minute ago.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OpenPulls {
    /// `owner/name`, once the project is known to have a repository on GitHub.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// The one that changed last is first.
    pub pulls: Vec<OpenPull>,
    /// Whether there are others.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
    /// Why there are none to show, when that is not because there are none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<NoPulls>,
    /// What went wrong, when `why` is `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// One pull request, as it was at most a minute ago.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PullAnswer {
    /// `owner/name`, once the project is known to have a repository on GitHub.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull: Option<Pull>,
    /// Why there is no `pull`. A number that GitHub has no pull request for is `not_visible`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<NoPulls>,
    /// What went wrong, when `why` is `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// What a list shows of a pull request.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OpenPull {
    pub number: u64,
    /// On one line.
    pub title: String,
    pub state: PullState,
    /// The page of it at the host of the repository.
    pub url: String,
    /// The branch that it brings in.
    pub branch: String,
    /// Whose fork `branch` is in, when it is in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork: Option<String>,
    /// The branch that it goes to.
    pub base: String,
    /// The login of who opened it. There is none when the account is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    /// How many comments it has, those on the code and those of reviews included.
    pub comments: u64,
    pub checks: PullChecks,
    /// Whether it waits for a review by the person who is signed in. One that a team was asked
    /// for does not count.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asks_me: bool,
}

/// How the checks of a pull request's newest commit stand.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PullChecks {
    pub passed: u64,
    pub failed: u64,
    pub running: u64,
    /// Those that failed, and then those that run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open: Vec<PullCheck>,
}

/// A check, or a commit status.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PullCheck {
    pub name: String,
    pub state: CheckState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    /// The page that tells more. Whoever runs the check chose it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The job of GitHub Actions that it is, whose log can be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckState {
    /// Also one that was skipped, or that does not say either way.
    Passed,
    Failed,
    /// It runs, or has yet to begin.
    Running,
    /// One that this build does not know.
    #[default]
    #[serde(other)]
    Other,
}

/// A pull request with all that its page shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Pull {
    /// What a list shows of it.
    pub summary: OpenPull,
    /// The newest commit of its branch.
    pub head: String,
    /// What its author wrote about it, as Markdown.
    pub text: PullText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    /// When it was merged, or closed without that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<String>,
    /// The login of who merged it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_by: Option<String>,
    pub labels: Vec<PullLabel>,
    /// The issues that it closes once it is merged.
    pub closes: Vec<ClosedIssue>,
    /// Lines.
    pub added: u64,
    pub removed: u64,
    /// Whether it conflicts with its base. GitHub does not always know yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflicts: Option<bool>,
    /// What the repository's rules still ask of its reviewers, or that they have it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewState>,
    /// Who was asked for a review and has not given it: a login, or the name of a team.
    pub asked: Vec<String>,
    /// All of them, in the order that GitHub has.
    pub checks: Vec<PullCheck>,
    /// The last one of each person.
    pub reviews: Vec<PullReview>,
    /// The oldest first.
    pub comments: Vec<PullComment>,
    /// The oldest first.
    pub commits: Vec<PullCommit>,
    pub files: Vec<PullFile>,
    /// What was attached to it, the newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<PullArtifact>,
    /// How many of each GitHub has more.
    pub left_out: PullLeftOut,
}

/// A document or a page that somebody, or a check, attached to a pull request.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PullArtifact {
    pub number: u64,
    pub name: String,
    /// Whether it is a web page, which only GitHub shows. Its `text` is empty.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub page: bool,
    /// Markdown.
    pub text: PullText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// The commit that it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

/// A text of somebody on GitHub.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PullText {
    pub text: String,
    /// Whether its end is missing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PullLabel {
    pub name: String,
    /// Six hexadecimal digits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// What it is for. Only [`PullChoices`] has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ClosedIssue {
    /// `owner/name`, when it is in another repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    pub number: u64,
    pub title: String,
    pub url: String,
}

/// What a review, or all of them together, came to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ReviewState {
    Approved,
    ChangesRequested,
    /// Only of one review.
    Commented,
    /// Only of one review, which no longer counts.
    Dismissed,
    /// Only of all of them: one is needed.
    Required,
    /// One that this build does not know.
    #[default]
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PullReview {
    /// What [`PullComment::review`] names it by.
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// That of the last one with which the person approved or asked for changes, if any did.
    pub state: ReviewState,
    pub text: PullText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

/// A comment on the pull request, or on its code.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PullComment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub text: PullText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// The review that it came with, which `reviews` need not have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<String>,
    /// What it is about, when that is code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<CommentPlace>,
}

/// The lines that a thread of comments is about.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CommentPlace {
    /// The same for a comment and the replies to it.
    pub thread: String,
    pub path: String,
    /// The first line, and none for the whole file. For one that is outdated these are the
    /// lines as they were.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<u64>,
    /// The last lines of the change above the comment, each after a space, `+`, or `-`.
    pub code: String,
    /// The lines changed since.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub outdated: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resolved: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PullCommit {
    /// The whole of its ID.
    pub id: String,
    pub message: PullText,
    /// The login of who wrote it, or the name in the commit where no account has its address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// How its checks stand together, when it has some.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<CheckState>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PullFileState {
    Added,
    Removed,
    Modified,
    Renamed,
    Copied,
    /// One that this build does not know.
    #[default]
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PullFile {
    pub path: String,
    /// What it was called before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub state: PullFileState,
    /// Lines.
    pub added: u64,
    pub removed: u64,
    /// The hunks of a unified diff. GitHub gives none for a large file and for one that is not
    /// text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<PullText>,
}

/// How many are not in the answer. The page on GitHub has them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PullLeftOut {
    pub checks: u64,
    pub reviews: u64,
    pub comments: u64,
    pub commits: u64,
    pub files: u64,
}
