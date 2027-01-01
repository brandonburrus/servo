//! The session's pull requests under the prompt field.

use std::sync::Arc;

use servo_agent_plugin_sdk::{
    GitHubRepository, GithubState, PromptAdornment, PromptAdornmentEnv, PromptAdornmentSlot,
    PromptAdornmentSpan, Role, SessionOps,
};

use crate::ID;
use crate::pull::Pull;
use crate::track::{Around, Hub, State};

pub(crate) struct Line {
    pub(crate) hub: Arc<Hub>,
    pub(crate) around: Around,
}

impl PromptAdornment for Line {
    fn id(&self) -> &str {
        "pull-requests"
    }

    fn slot(&self) -> PromptAdornmentSlot {
        PromptAdornmentSlot::BelowRight
    }

    fn shown(&self, session: &dyn SessionOps) {
        // Only a session that a person started has pull requests of its own.
        if session.depth() > 0 {
            return;
        }
        if let Some(ctx) = session.plugin_ctx(ID) {
            self.hub.track(&ctx, &self.around).shown();
        }
    }

    fn render(&self, _env: &PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>> {
        let track = self.hub.known()?;
        let state = track.state();
        let spans = spans(&state);
        (!spans.is_empty()).then_some(spans)
    }
}

/// The session's pull requests in the order they are listed.
pub(crate) fn in_order(state: &State) -> Vec<&Pull> {
    let mut pulls: Vec<&Pull> = state.pulls.values().collect();
    pulls.sort_by_key(|pull| {
        let place = match pull.state {
            GithubState::Draft => 0,
            GithubState::Open => 1,
            GithubState::Merged => 2,
            _ => 3,
        };
        (place, pull.number)
    });
    pulls
}

/// A sign of how a pull request stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    /// How many checks failed.
    Failed(usize),
    /// How many checks are done while others run, whatever came of them, and how many there are.
    Runs(usize, usize),
    Ready,
    Comments(usize),
}

impl Mark {
    /// Those for its checks, and one for its comments.
    pub(crate) fn of(pull: &Pull) -> Vec<Self> {
        if !pull.is_open() {
            return Vec::new();
        }
        let (failed, all) = (pull.failed().count(), pull.checks.len());
        let failed = (failed > 0).then_some(Self::Failed(failed));
        let runs = pull.runs().then(|| Self::Runs(all - pull.running(), all));
        let ready = pull.is_ready().then_some(Self::Ready);
        let comments = (pull.threads > 0).then_some(Self::Comments(pull.threads));
        [failed, runs, ready, comments]
            .into_iter()
            .flatten()
            .collect()
    }

    /// The sign alone, which is one column wide.
    pub(crate) const fn sign(self) -> &'static str {
        match self {
            Self::Failed(_) => "✕",
            Self::Runs(..) => "◜",
            Self::Ready => "✓",
            Self::Comments(_) => "❝",
        }
    }

    /// What it counts, as it stands after the sign.
    fn count(self) -> String {
        match self {
            Self::Failed(count) | Self::Comments(count) => count.to_string(),
            Self::Runs(done, all) => format!(" {done}/{all}"),
            Self::Ready => String::new(),
        }
    }

    pub(crate) const fn tone(self) -> Role {
        match self {
            Self::Failed(_) => Role::Alert,
            Self::Runs(..) => Role::Accent,
            Self::Ready => Role::User,
            Self::Comments(_) => Role::Warn,
        }
    }
}

fn spans(state: &State) -> Vec<PromptAdornmentSpan> {
    let mut spans = Vec::new();
    let repository: Option<&GitHubRepository> = state.repository.as_ref();
    for pull in in_order(state) {
        let number = PromptAdornmentSpan::new(format!("#{}", pull.number), pull.state.role())
            .with_link(repository.map(|repository| repository.pull_url(pull.number)));
        if spans.is_empty() {
            spans.push(PromptAdornmentSpan::new("PRs: ", Role::Dim));
            spans.push(number.with_item(true));
        } else {
            spans.push(PromptAdornmentSpan::new(", ", Role::Dim).with_item(true));
            spans.push(number);
        }
        for mark in Mark::of(pull) {
            spans.push(PromptAdornmentSpan::new(" ", Role::Dim));
            let sign = PromptAdornmentSpan::new(mark.sign(), mark.tone());
            spans.push(sign.with_turning(matches!(mark, Mark::Runs(..))));
            let count = mark.count();
            if !count.is_empty() {
                spans.push(PromptAdornmentSpan::new(count, mark.tone()));
            }
        }
    }
    spans
}

#[cfg(test)]
mod tests;
