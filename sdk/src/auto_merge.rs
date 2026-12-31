//! Auto-merge as an app shows and steers it: how the pull requests of a session stand, and what
//! Servo does about each. See `spec/tech/auto-merge.md`.

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::protocol::RpcError;
use crate::protocol::rpc::{PullChecks, PullState};
use crate::session::SessionHandle;

/// Looks after the pull requests of a session.
///
/// The host asks it for a surface that is not a terminal, which has `/auto-merge` for the same.
/// The owner is at that surface, so what it asks for is what they want.
#[async_trait]
pub trait AutoMerge: Send + Sync + 'static {
    /// What is known now. It asks nobody, since it is read again and again.
    fn known(&self, session: &Arc<dyn SessionHandle>) -> AutoMergeStatus;

    /// Ask GitHub, and say what is known then.
    async fn look(&self, session: Arc<dyn SessionHandle>) -> Result<AutoMergeStatus, RpcError>;

    async fn start(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: StartAutoMerge,
    ) -> Result<AutoMergeStarted, RpcError>;

    /// Have the model open a pull request, in a turn of its own.
    async fn open(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: OpenOwnPull,
    ) -> Result<(), RpcError>;

    async fn set(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: SetAutoMerge,
    ) -> Result<(), RpcError>;

    async fn stop(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: StopAutoMerge,
    ) -> Result<(), RpcError>;

    async fn go_on(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: ContinueAutoMerge,
    ) -> Result<(), RpcError>;

    async fn merge(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: MergePull,
    ) -> Result<(), RpcError>;
}

crate::service::services!(dyn AutoMerge => "what looks after pull requests");

/// Read how the session's pull requests stand. [`AutoMergeStatus`] is told from then on,
/// whenever it is another.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadAutoMerge {
    /// Ask GitHub before it is answered. Servo asks by itself for as long as a surface shows the
    /// session.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refresh: bool,
}

impl ReadAutoMerge {
    #[must_use]
    pub const fn new(refresh: bool) -> Self {
        Self { refresh }
    }
}

/// Turn auto-merge on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct StartAutoMerge {
    /// Which pull request of the session. Without it the model opens one, in a turn of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u64>,
    /// What it does. Without them it is the owner's defaults, which are the `auto_merge`
    /// settings of the config.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<AutoMergeSettings>,
    /// What the owner said yes to, each as [`AutoMergeStarted::asks`] had it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agreed: Vec<String>,
}

impl StartAutoMerge {
    #[must_use]
    pub fn new(number: Option<u64>) -> Self {
        Self {
            number,
            ..Self::default()
        }
    }

    with_fields!(
        with_settings => settings: Option<AutoMergeSettings>,
        with_agreed => agreed: Vec<String>,
    );
}

/// Have the model open a pull request for what the session did, in a turn of its own once the
/// session has nothing else to do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OpenOwnPull {
    /// Whether it is a draft first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub draft: bool,
    /// What auto-merge does for it. Without them that stays off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<AutoMergeSettings>,
}

impl OpenOwnPull {
    #[must_use]
    pub const fn new(draft: bool, settings: Option<AutoMergeSettings>) -> Self {
        Self { draft, settings }
    }
}

/// Whether auto-merge is on now.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutoMergeStarted {
    /// What the owner has to agree to first, one sentence each. When there are some, nothing was
    /// turned on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asks: Vec<String>,
}

impl AutoMergeStarted {
    #[must_use]
    pub fn new(asks: Vec<String>) -> Self {
        Self { asks }
    }
}

/// Change what auto-merge does for a pull request that it is on for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SetAutoMerge {
    pub number: u64,
    pub settings: AutoMergeSettings,
}

impl SetAutoMerge {
    #[must_use]
    pub const fn new(number: u64, settings: AutoMergeSettings) -> Self {
        Self { number, settings }
    }
}

/// Turn auto-merge off. The turn that Servo started for it ends, and what was pushed stays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct StopAutoMerge {
    /// Which pull request. Without it that is all of them, and one that the model opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u64>,
}

impl StopAutoMerge {
    #[must_use]
    pub const fn new(number: Option<u64>) -> Self {
        Self { number }
    }
}

/// Go on with a pull request that is paused, and count its pushes and its cost anew.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ContinueAutoMerge {
    pub number: u64,
}

impl ContinueAutoMerge {
    #[must_use]
    pub const fn new(number: u64) -> Self {
        Self { number }
    }
}

/// Merge a pull request that is ready, whatever its settings say of who merges it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct MergePull {
    pub number: u64,
    /// The commit that the owner saw, which is [`AutoMergePull::head`]. With another one there
    /// now, nothing is merged.
    pub head: String,
}

impl MergePull {
    #[must_use]
    pub fn new(number: u64, head: impl Into<String>) -> Self {
        Self {
            number,
            head: head.into(),
        }
    }
}

/// What auto-merge does about a pull request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutoMergeSettings {
    /// Whether the model is woken for conflicts, and for a branch that is out of date.
    pub conflicts: bool,
    /// Whether it is woken for failed checks.
    pub ci: bool,
    /// Whether it is woken for review comments.
    pub comments: bool,
    /// Whether it may resolve those, in a turn that Servo started.
    pub resolve: bool,
    /// Whether it may answer them there, under the owner's name.
    pub reply: bool,
    pub merge: WhoMerges,
}

impl AutoMergeSettings {
    /// None of it, and the merge as `merge` says.
    #[must_use]
    pub const fn new(merge: WhoMerges) -> Self {
        Self {
            conflicts: false,
            ci: false,
            comments: false,
            resolve: false,
            reply: false,
            merge,
        }
    }

    with_fields!(
        with_conflicts => conflicts: bool,
        with_ci => ci: bool,
        with_comments => comments: bool,
        with_resolve => resolve: bool,
        with_reply => reply: bool,
    );
}

/// Who merges a pull request once nothing is in the way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WhoMerges {
    /// The owner, by themselves.
    None,
    /// Servo, once it has asked the owner.
    Ask,
    /// Servo.
    Auto,
}

/// How the session's pull requests stand.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutoMergeStatus {
    /// Drafts, then other open ones, then those that are merged or closed.
    pub pulls: Vec<AutoMergePull>,
    /// What a pull request starts with, once the owner has chosen it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defaults: Option<AutoMergeSettings>,
    /// Whether the model was asked to open a pull request and has not done so yet. It may still do
    /// so when the turn for it is over.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opening: bool,
    /// Why GitHub can't be asked now. The rest is as it was before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// A pull request whose branch the session worked on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutoMergePull {
    pub number: u64,
    /// On one line. Whoever opened the pull request wrote it.
    pub title: String,
    pub state: PullState,
    /// The page of it at the host of the repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub branch: String,
    pub base: String,
    /// Its newest commit, for [`MergePull::head`].
    pub head: String,
    pub checks: PullChecks,
    /// How many threads of review comments are open.
    pub comments: u64,
    /// Whether nothing is in the way of a merge.
    pub ready: bool,
    /// What it waits for, or what Servo does about it, in a few words.
    pub says: String,
    /// What there is to it when auto-merge is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<AutoMergeOn>,
}

/// What auto-merge does for a pull request, and has done.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutoMergeOn {
    pub settings: AutoMergeSettings,
    /// Why it waits for the owner to have it go on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<String>,
    /// Whether a turn runs that Servo started for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub working: bool,
    /// Whether GitHub has it to merge.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub merging: bool,
    /// How many pushes came of it since the owner last looked, and how many may.
    pub pushes: u32,
    pub pushes_most: u32,
    /// What its turns have cost since then, in millionths of a US dollar, and what they may.
    pub cost_micros: u64,
    pub cost_micros_most: u64,
}

impl AutoMergeOn {
    /// It has done nothing yet, and may do nothing.
    #[must_use]
    pub const fn new(settings: AutoMergeSettings) -> Self {
        Self {
            settings,
            paused: None,
            working: false,
            merging: false,
            pushes: 0,
            pushes_most: 0,
            cost_micros: 0,
            cost_micros_most: 0,
        }
    }
}
