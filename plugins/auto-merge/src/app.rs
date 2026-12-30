//! Auto-merge for an app: what `/auto-merge` does in a terminal, with the app's own screens for
//! what the command would ask.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::protocol::rpc::{CheckState, PullCheck, PullChecks, PullState};
use servo_agent_sdk::{
    AutoMerge, AutoMergeOn, AutoMergePull, AutoMergeSettings, AutoMergeStarted, AutoMergeStatus,
    ContinueAutoMerge, ErrorCode, GithubState, MergePull, OpenOwnPull, RpcError, SessionHandle,
    SetAutoMerge, StartAutoMerge, StopAutoMerge, WhoMerges,
};

use crate::adornment::in_order;
use crate::pages;
use crate::pull::{Pull, Stands};
use crate::settings::{ID, Limits, Merge, Settings};
use crate::slash;
use crate::track::{Around, Followed, Hub, State, Track};
use crate::work::Way;

/// GitHub's own auto-merge would merge without what the owner chose here.
const GITHUBS_OWN: &str =
    "GitHub's own auto-merge is on, and could merge it first. Servo turns that off";

pub(crate) struct App {
    pub(crate) hub: Arc<Hub>,
    pub(crate) around: Around,
}

type Said<T> = Result<T, RpcError>;

fn refused(code: ErrorCode, why: impl Into<String>, hint: &str) -> RpcError {
    RpcError::of(code, why, hint)
}

/// What the plugin says went wrong, which is written for the owner.
fn failed(why: String) -> RpcError {
    refused(ErrorCode::Other, why, "look at it on GitHub, and try again")
}

impl From<Settings> for AutoMergeSettings {
    fn from(settings: Settings) -> Self {
        let merge = match settings.merge {
            Merge::None => WhoMerges::None,
            Merge::Ask => WhoMerges::Ask,
            Merge::Auto => WhoMerges::Auto,
        };
        Self::new(merge)
            .with_conflicts(settings.conflicts)
            .with_ci(settings.ci)
            .with_comments(settings.comments)
            .with_resolve(settings.resolve)
            .with_reply(settings.reply)
    }
}

impl From<AutoMergeSettings> for Settings {
    fn from(settings: AutoMergeSettings) -> Self {
        Self {
            conflicts: settings.conflicts,
            ci: settings.ci,
            comments: settings.comments,
            resolve: settings.resolve,
            reply: settings.reply,
            merge: match settings.merge {
                WhoMerges::Auto => Merge::Auto,
                WhoMerges::None => Merge::None,
                // The owner is asked where it is not clear.
                _ => Merge::Ask,
            },
        }
    }
}

impl App {
    /// What is known of `session`, when a person started it.
    fn track(&self, session: &Arc<dyn SessionHandle>) -> Said<Arc<Track>> {
        if session.depth() > 0 {
            return Err(refused(
                ErrorCode::NotAvailable,
                "Auto-Merge works in the session that you started, not in an agent's",
                "use the session that started the agent",
            ));
        }
        let ctx = session.plugin_ctx(ID).ok_or_else(|| {
            let hint = "turn the auto_merge plugin on in the config";
            refused(
                ErrorCode::NotAvailable,
                "Auto-Merge can't be used on this session",
                hint,
            )
        })?;
        Ok(self.hub.track(&ctx, &self.around))
    }

    /// Have the plugin know what GitHub has now.
    async fn look_at(&self, track: &Arc<Track>) -> Said<Way> {
        track.on_branch(track.ctx.cwd());
        let able = track.able().await;
        let unable = able.as_ref().err().cloned();
        if track.state().unable != unable {
            track.update(|state| state.unable = unable);
        }
        let (reader, repository) = able.map_err(|why| {
            let code = match self.around.trusted {
                true => ErrorCode::NotAvailable,
                false => ErrorCode::Untrusted,
            };
            refused(code, why, "it needs a trusted project on GitHub")
        })?;
        track.shown();
        track.work();
        if track.look().await.is_ok() {
            return Ok(Way { reader, repository });
        }
        if reader.need().await.is_some() {
            return Err(needs_a_sign_in());
        }
        let state = track.state();
        let why = state.problem.as_ref().map(|(_, why)| why.clone());
        Err(failed(
            why.unwrap_or_else(|| "GitHub can't be asked now".to_owned()),
        ))
    }

    /// What the owner has to agree to before auto-merge is turned on for `pull`.
    async fn asks(track: &Track, way: &Way, pull: &Pull) -> Said<Vec<String>> {
        let mut asks = track.doubts(way, pull).await.map_err(failed)?;
        for ask in &mut asks {
            *ask = track.ctx.redact(ask);
        }
        if pull.set_to_merge {
            asks.push(GITHUBS_OWN.to_owned());
        }
        Ok(asks)
    }
}

/// Reading a public repository needs less than changing it.
async fn can_change(way: &Way) -> Said<()> {
    let reaches = matches!(way.reader.writer().await, Ok(Some(_)));
    match reaches || way.reader.need().await.is_none() {
        true => Ok(()),
        false => Err(needs_a_sign_in()),
    }
}

fn needs_a_sign_in() -> RpcError {
    refused(
        ErrorCode::NotAvailable,
        "Auto-Merge needs a sign-in to GitHub",
        "sign in with github.sign_in, or run gh auth login in a shell",
    )
}

/// One that auto-merge is on for, with how it stands.
fn followed(track: &Track, number: u64) -> Said<(Followed, Pull)> {
    track.both(number).ok_or_else(|| {
        refused(
            ErrorCode::NotFound,
            format!("Auto-Merge is not on for #{number}"),
            "turn it on with auto_merge.start",
        )
    })
}

fn is_open_of(track: &Track, number: u64) -> Said<Pull> {
    let state = track.state();
    let pull = state.pulls.get(&number).filter(|pull| pull.is_open());
    pull.cloned().ok_or_else(|| {
        refused(
            ErrorCode::NotFound,
            format!("#{number} is not an open pull request of this session"),
            "auto_merge.status lists those of the session",
        )
    })
}

#[async_trait]
impl AutoMerge for App {
    fn known(&self, session: &Arc<dyn SessionHandle>) -> AutoMergeStatus {
        match self.track(session) {
            Ok(track) => {
                let hide = |text: &str| track.ctx.redact(text);
                let config = self.hub.config();
                let mut status = status(&track.state(), config.limits, hide);
                status.defaults = config.defaults.map(AutoMergeSettings::from);
                status
            }
            Err(error) => {
                let mut status = AutoMergeStatus::default();
                status.problem = Some(error.message);
                status
            }
        }
    }

    async fn look(&self, session: Arc<dyn SessionHandle>) -> Said<AutoMergeStatus> {
        let track = self.track(&session)?;
        // What went wrong is in the answer, beside what was known before.
        let _ = self.look_at(&track).await;
        Ok(self.known(&session))
    }

    async fn start(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: StartAutoMerge,
    ) -> Said<AutoMergeStarted> {
        let track = self.track(&session)?;
        let way = self.look_at(&track).await?;
        let settings = asked.settings.map(Settings::from);
        let settings = settings.or(self.hub.config().defaults).ok_or_else(|| {
            refused(
                ErrorCode::Invalid,
                "Auto-Merge has no defaults yet",
                "send settings, or set the auto_merge keys in the config",
            )
        })?;
        can_change(&way).await?;
        let Some(number) = asked.number else {
            open_one(&track, &way, Some(settings), false).await?;
            return Ok(AutoMergeStarted::default());
        };
        let pull = is_open_of(&track, number)?;
        if track.both(number).is_none() {
            let asks = Self::asks(&track, &way, &pull).await?;
            if asks.iter().any(|ask| !asked.agreed.contains(ask)) {
                return Ok(AutoMergeStarted::new(asks));
            }
            if pull.set_to_merge {
                let writer = track.writer(&way.repository).await.map_err(failed)?;
                let off = writer.leave_merging_to_us(&pull.id).await;
                off.map_err(|refusal| {
                    let why = track.ctx.redact(&refusal.says);
                    failed(format!("GitHub didn't turn its own auto-merge off: {why}"))
                })?;
            }
        }
        let on = track.follow(number, settings).await;
        on.map_err(|why| {
            let hint = "turn it off there first, or work on it there";
            refused(ErrorCode::Busy, track.ctx.redact(&why), hint)
        })?;
        Ok(AutoMergeStarted::default())
    }

    async fn open(&self, session: Arc<dyn SessionHandle>, asked: OpenOwnPull) -> Said<()> {
        let track = self.track(&session)?;
        let way = self.look_at(&track).await?;
        can_change(&way).await?;
        let settings = asked.settings.map(Settings::from);
        open_one(&track, &way, settings, asked.draft).await
    }

    async fn set(&self, session: Arc<dyn SessionHandle>, asked: SetAutoMerge) -> Said<()> {
        let track = self.track(&session)?;
        followed(&track, asked.number)?;
        track.change(asked.number, asked.settings.into());
        Ok(())
    }

    async fn stop(&self, session: Arc<dyn SessionHandle>, asked: StopAutoMerge) -> Said<()> {
        let track = self.track(&session)?;
        let numbers: Vec<u64> = match asked.number {
            Some(number) => {
                followed(&track, number)?;
                vec![number]
            }
            None => track.update(|state| {
                state.opening = None;
                state.kept.followed.keys().copied().collect()
            }),
        };
        for number in numbers {
            slash::stop(&track, &session, number).await;
        }
        Ok(())
    }

    async fn go_on(&self, session: Arc<dyn SessionHandle>, asked: ContinueAutoMerge) -> Said<()> {
        let track = self.track(&session)?;
        let (followed, _) = followed(&track, asked.number)?;
        if followed.paused.is_none() {
            return Ok(());
        }
        track.go_on(asked.number).await.map_err(|why| {
            let hint = "turn it off there first, or work on it there";
            refused(ErrorCode::Busy, track.ctx.redact(&why), hint)
        })
    }

    async fn merge(&self, session: Arc<dyn SessionHandle>, asked: MergePull) -> Said<()> {
        let track = self.track(&session)?;
        let (followed, pull) = followed(&track, asked.number)?;
        let number = asked.number;
        if pull.head != asked.head {
            return Err(refused(
                ErrorCode::Changed,
                format!("#{number} has another commit now"),
                "look at it again before you merge it",
            ));
        }
        if !pull.is_ready() || followed.merges.is_some() || followed.paused.is_some() {
            let says = pages::waits(&track.state(), &pull);
            return Err(refused(
                ErrorCode::Invalid,
                format!("#{number} can't be merged now: {}", track.ctx.redact(&says)),
                "auto_merge.status says when it is ready",
            ));
        }
        track.merge_now(number, &asked.head);
        Ok(())
    }
}

/// Have the model open a pull request, and look after it from then on when there are `settings`.
async fn open_one(track: &Track, way: &Way, settings: Option<Settings>, draft: bool) -> Said<()> {
    let current = {
        let state = track.state();
        let branch = state.kept.branches.last();
        let mut open = state.pulls.values().filter(|pull| pull.is_open());
        open.find(|pull| Some(&pull.branch) == branch)
            .map(|pull| pull.number)
    };
    if let Some(number) = current {
        return Err(refused(
            ErrorCode::Exists,
            format!("This branch has a pull request: #{number}"),
            "send its number",
        ));
    }
    if !track.has_work().await {
        return Err(refused(
            ErrorCode::Invalid,
            "There is no pull request, and nothing to open one with",
            "have the model change something first",
        ));
    }
    track.prepare(way, settings, draft).await.map_err(failed)
}

fn status(state: &State, limits: Limits, hide: impl Fn(&str) -> String) -> AutoMergeStatus {
    let mut status = AutoMergeStatus::default();
    let pulls = in_order(state).into_iter();
    status.pulls = pulls.map(|pull| one(state, pull, limits, &hide)).collect();
    status.opening = state.opening.is_some();
    let problem = state.problem.as_ref().map(|(_, why)| why);
    status.problem = state.unable.as_ref().or(problem).map(|why| hide(why));
    status
}

fn one(
    state: &State,
    pull: &Pull,
    limits: Limits,
    hide: &impl Fn(&str) -> String,
) -> AutoMergePull {
    let mut one = AutoMergePull::default();
    one.number = pull.number;
    one.title = hide(&pull.title);
    one.state = match pull.state {
        GithubState::Draft => PullState::Draft,
        GithubState::Open => PullState::Open,
        GithubState::Merged => PullState::Merged,
        _ => PullState::Closed,
    };
    let repository = state.repository.as_ref();
    one.url = repository.map(|repository| repository.pull_url(pull.number));
    one.branch = hide(&servo_agent_sdk::display_safe(&pull.branch));
    one.base = hide(&servo_agent_sdk::display_safe(&pull.base));
    one.head.clone_from(&pull.head);
    one.checks = checks(pull, hide);
    one.comments = pull.threads as u64;
    one.ready = pull.is_open() && pull.is_ready();
    let on = state.kept.followed.get(&pull.number);
    one.says = hide(&match on {
        Some(_) => pages::waits(state, pull),
        // Whether it is on is not said in words here.
        None if pull.is_open() => pull
            .waits_for()
            .unwrap_or_else(|| "ready to merge".to_owned()),
        None => pull.state.name().to_owned(),
    });
    one.on = on.map(|followed| {
        let running = state.running.as_ref();
        let mut on = AutoMergeOn::new(followed.settings.into());
        on.paused = followed.paused.as_deref().map(hide);
        on.working = running.is_some_and(|run| run.number == pull.number);
        on.merging = followed.merges.is_some();
        on.pushes = followed.counted;
        on.pushes_most = limits.fixes;
        on.cost_micros = followed.cost;
        // It was read as a number that is not below zero.
        on.cost_micros_most = (limits.cost * 1_000_000.0).round() as u64;
        on
    });
    one
}

fn checks(pull: &Pull, hide: &impl Fn(&str) -> String) -> PullChecks {
    let of = |stands: Stands| {
        let checks = pull
            .checks
            .iter()
            .filter(move |check| check.stands == stands);
        checks.map(|check| {
            let mut one = PullCheck::default();
            one.name = hide(&check.name);
            one.state = match check.stands {
                Stands::Passed => CheckState::Passed,
                Stands::Failed => CheckState::Failed,
                Stands::Runs => CheckState::Running,
            };
            one.url = check.url.as_deref().map(hide);
            one
        })
    };
    let mut checks = PullChecks::default();
    checks.passed = of(Stands::Passed).count() as u64;
    checks.failed = of(Stands::Failed).count() as u64;
    checks.running = of(Stands::Runs).count() as u64;
    checks.open = of(Stands::Failed).chain(of(Stands::Runs)).collect();
    checks
}

#[cfg(test)]
mod tests;
