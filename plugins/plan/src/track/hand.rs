//! Handing a plan to a new session, and taking one over there.
//!
//! The two sessions can be in two processes. So the new one takes the plan from the folder of
//! the plugin in the first one when it is loaded, and says there that it did, in a file that the
//! first one does not write itself.

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::protocol::PlanState;
use servo_agent_plugin_sdk::{
    FirstMessage, FrontendServices, ModelOffers, NewSession, PlanNote, SESSION_PLAN_DIR,
    SessionCtx, SessionHandle, SessionId, SessionOps, SwitchTo,
};

use super::keep::{FILE, Kept, MOST};
use super::{Said, Track, running};
use crate::folder::{PLAN, session_dir};
use crate::plan::{self, Answered, Copy, Plan};
use crate::review::{self, HandOffer, MODEL};
use crate::words::{self, Whole};

/// What `/plan` is run with after the owner chose to hand the plan off.
pub(crate) const HAND_OFF: &str = "hand-off";

/// The file that a new session leaves in the folder of the one that it took a plan from. It has
/// the number of the plan.
const TAKEN: &str = "taken";
/// Why the tasks of a plan are not done here.
const AWAY: &str = "handed to a new session";

/// How long the models may take to be listed. The review comes without them otherwise.
const LISTING: Duration = Duration::from_secs(2);
/// How long the surface has to open the new session, and the plan to be ready for it.
const SURFACE: Duration = Duration::from_secs(10);
/// How many models are offered.
const MODELS: usize = 8;

/// A model that can get the plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Model {
    /// Such as `Opus 5.6  high`.
    pub(crate) label: String,
    /// As `provider/model`.
    pub(crate) id: String,
    pub(crate) effort: Option<String>,
}

/// A plan that the owner handed off.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Handing {
    id: u32,
    copy: u32,
    notes: String,
    /// The session that got it, once it is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to: Option<SessionId>,
}

impl Handing {
    /// Whether the new session is open.
    pub(super) fn is_done(&self) -> bool {
        self.to.is_some()
    }
}

/// What came from another session.
pub(super) struct Taken {
    pub(super) kept: Kept,
    pub(super) says: (PlanNote, String),
}

/// The models of `offers` that are offered, the one of `session` first.
fn models(session: &dyn SessionOps, offers: Option<ModelOffers>) -> Vec<Model> {
    let model = |called: &str, id: String, effort: Option<String>| {
        let called = words::line(called, 60);
        Model {
            label: match &effort {
                Some(effort) => format!("{called}  {effort}"),
                None => called,
            },
            id,
            effort,
        }
    };
    let current = session.model();
    if current.is_empty() {
        return Vec::new();
    }
    let offers = offers.unwrap_or_default();
    let all: Vec<_> = offers
        .providers
        .iter()
        .flat_map(|provider| provider.models.iter().map(move |model| (provider, model)))
        .map(|(provider, model)| (format!("{}/{}", provider.name, model.id), model))
        .collect();
    let own = all.iter().find(|(id, _)| *id == current);
    let called = own.map_or_else(
        || current.split_once('/').map_or(&*current, |(_, id)| id),
        |(_, model)| model.called(),
    );
    let mut models = vec![model(called, current.clone(), session.reasoning().effort)];
    let of = current.split_once('/').map_or("", |(provider, _)| provider);
    let is_same = |id: &str| {
        id.split_once('/')
            .is_some_and(|(provider, _)| provider == of)
    };
    let mut others: Vec<_> = all
        .iter()
        .filter(|(id, model)| model.featured && model.unusable.is_none() && *id != current)
        .collect();
    others.sort_by_key(|(id, _)| !is_same(id));
    for (id, other) in others {
        let other = model(other.called(), id.clone(), other.effort.clone());
        // The same model of another provider could not be told from it.
        let is_new = models.iter().all(|listed| listed.label != other.label);
        if is_new && models.len() < MODELS {
            models.push(other);
        }
    }
    models
}

impl Track {
    /// What the owner can choose about a new session for the plan.
    pub(super) async fn hand_offer(&self, session: &Arc<dyn SessionOps>) -> Option<HandOffer> {
        let is_first = self.state().plan().is_some_and(|plan| {
            // One that is worked on goes on where it is.
            plan.proposed.is_some() && plan.approved.is_none()
        });
        if !is_first {
            return None;
        }
        let offers = tokio::time::timeout(LISTING, session.models(false)).await;
        Some(HandOffer {
            models: models(&**session, offers.ok().and_then(Result::ok)),
            stays: running(&**session, true).await,
        })
    }

    /// The owner chose to hand copy `number` off. The surface opens the new session, with
    /// [`hand_off`](Self::hand_off).
    pub(super) fn hand(
        self: &Arc<Self>,
        number: u32,
        notes: &str,
        given: &[(String, String)],
        models: &[Model],
    ) {
        let label = given.iter().find(|(field, _)| field == MODEL);
        let label = label.map(|(_, label)| label.as_str());
        let chosen = models.iter().find(|model| Some(&*model.label) == label);
        let chosen = chosen.or(models.first()).cloned();
        self.update(|state| {
            state.problem = None;
            state.chosen = chosen;
            notes.clone_into(&mut state.kept.notes);
            state.kept.handing = state.plan().map(|plan| Handing {
                id: plan.id,
                copy: number,
                notes: notes.to_owned(),
                to: None,
            });
        });
        let track = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(SURFACE).await;
            // `chosen` is taken by the surface.
            let is_left = track.state().chosen.take().is_some();
            if is_left {
                let why = "open this session in a terminal to do it";
                track.not_handed(why).await;
            }
        });
    }

    /// Open a session that gets the plan, for the surface that the owner chose it in.
    pub(crate) async fn hand_off(
        self: &Arc<Self>,
        services: &dyn FrontendServices,
        session: &Arc<dyn SessionHandle>,
    ) -> Said<()> {
        let none = "There is no plan to hand off. /plan opens the one that waits for you";
        // The answer is on its way.
        let mut changes = self.changes();
        let ready = async {
            loop {
                if let Some(model) = self.state().chosen.take() {
                    return Some(model);
                }
                changes.changed().await.ok()?;
            }
        };
        let model = tokio::time::timeout(SURFACE, ready).await;
        let model = model.ok().flatten().ok_or(none)?;
        // The turn that proposed it can still have a word to say.
        let _ = session.wait_idle().await;
        let opened = {
            let _one = self.one.lock().await;
            match self.open_next(services, session, model).await {
                Ok(to) => {
                    self.handed(to).await;
                    self.forget_taken();
                    Ok(())
                }
                Err(problem) => {
                    self.forget_taken();
                    Err(problem)
                }
            }
        };
        if let Err(problem) = opened {
            self.not_handed(&session.redact_text(&problem)).await;
        }
        Ok(())
    }

    /// What a new session left here is no news after this one opened it.
    fn forget_taken(&self) {
        if let Some(home) = self.ctx.plugin_dir() {
            let _ = std::fs::remove_file(home.join(TAKEN));
        }
    }

    async fn open_next(
        &self,
        services: &dyn FrontendServices,
        session: &Arc<dyn SessionHandle>,
        model: Model,
    ) -> Said<SessionId> {
        let home = self.home()?;
        let (handing, copy, tasks, draft) = {
            let state = self.state();
            let changed = "the plan changed meanwhile";
            let handing = state.kept.handing.clone().ok_or(changed)?;
            let plan = state.plan().filter(|plan| plan.id == handing.id);
            let plan = plan.ok_or(changed)?;
            let copy = plan.proposed.clone();
            let copy = copy.filter(|copy| copy.number == handing.copy);
            let copy = copy.ok_or(changed)?;
            let draft = plan::read(&home, plan.id, copy.number)?;
            (handing, copy, plan.with(&draft), draft)
        };
        let whole = Whole {
            title: &draft.title,
            text: &draft.text,
            tasks: &tasks,
            only_at: (!self.fits(draft.text.len()).await)
                .then(|| format!("{}/{PLAN}", words::folder(1))),
        };
        let names: Vec<&str> = copy.files.iter().map(|file| file.name.as_str()).collect();
        let text = words::handed(&handing.notes, &names, &whole);
        let permissions = session.permissions().await;
        let mode = permissions.map_err(|error| error.to_string())?.mode;
        let mut new = NewSession::default()
            .without_worktree()
            .with_handed_off_from(Some(session.id()))
            .with_model(Some(model.id))
            .with_effort(model.effort)
            .with_mode(Some(mode))
            .with_first(Some(FirstMessage::new(text, handing.notes)));
        new.cwd = session.cwd();
        let opened = services.switch_to(SwitchTo::New(new)).await;
        opened
            .map(|opened| opened.id)
            .map_err(|error| error.to_string())
    }

    /// Session `to` has the plan.
    async fn handed(&self, to: SessionId) {
        let Some(handing) = self.state().kept.handing.clone() else {
            return;
        };
        self.answered(review::HAND_OFF, &handing.notes);
        let draft = self
            .home()
            .and_then(|home| plan::read(&home, handing.id, handing.copy));
        let title = self.update(|state| {
            state.kept.handing = Some(Handing {
                to: Some(to),
                ..handing.clone()
            });
            state.kept.notes.clear();
            let plan = state.plan_mut()?;
            if let Ok(draft) = &draft {
                plan.tasks = plan.with(draft).settled();
            }
            let copy = plan.proposed.take()?;
            plan.approved = Some(copy.clone());
            Some(copy.title)
        });
        let title = title.unwrap_or_default();
        self.goes_away(handing.id).await;
        self.say(
            PlanNote::Approved,
            &format!("Plan approved and handed off {title}"),
        );
    }

    /// Nothing is done for plan `id` here any more, because another session has it.
    async fn goes_away(&self, id: u32) {
        self.update(|state| {
            let mut plans = state.kept.plans.iter_mut();
            if let Some(plan) = plans.find(|plan| plan.id == id && plan.is_open()) {
                plan.tasks.give_up(AWAY);
                plan.end();
            }
            state.kept.owed = None;
            state.kept.untold = Some(words::handed_away(id));
        });
        self.let_go().await;
        self.goal_ends(Some(id));
    }

    /// Ask the owner again, and say `why` it could not be handed off.
    async fn not_handed(self: &Arc<Self>, why: &str) {
        self.update(|state| {
            state.kept.handing = None;
            state.problem = Some(why.to_owned());
        });
        if let Err(problem) = self.ask().await {
            self.ctx.warn(
                &format!("The plan was not handed off: {why}. {problem}"),
                "type /plan to answer it again",
            );
        }
    }

    /// Let go of the plan that is worked on when a session took it over that the owner handed
    /// the work to with `/handoff`.
    pub(crate) async fn see_if_taken(&self) {
        let Some(file) = self.ctx.plugin_dir().map(|home| home.join(TAKEN)) else {
            return;
        };
        let Ok(Some(id)) = files::read_text(&file, 100) else {
            return;
        };
        let _one = self.one.lock().await;
        let _ = std::fs::remove_file(&file);
        let Ok(id) = id.trim().parse::<u32>() else {
            return;
        };
        let title = self
            .state()
            .plan()
            .filter(|plan| plan.id == id)
            .map(|plan| {
                let copy = plan.newest();
                copy.map(|copy| copy.title.clone()).unwrap_or_default()
            });
        if let Some(title) = title {
            self.goes_away(id).await;
            self.say(PlanNote::Off, &format!("Plan handed off {title}"));
        }
    }
}

/// What the session of `ctx` gets of the plans in `from`, the folder of the plugin in the session
/// that handed its work off: the plan that the owner handed off by itself, or the one that was
/// worked on.
pub(super) fn take(ctx: &SessionCtx, from: &Path, home: &Path) -> Option<Taken> {
    let kept: Kept = files::read_json(&from.join(FILE), MOST).ok()??;
    let own = ctx.session_id();
    let handing = kept.handing.as_ref();
    let handing = handing.filter(|handing| handing.to.as_ref().is_none_or(|to| to == own));
    let taken = match handing {
        Some(handing) => {
            let plan = kept.plans.iter().find(|plan| plan.id == handing.id)?;
            let copies = [&plan.proposed, &plan.approved];
            let mut copies = copies.into_iter().flatten();
            let copy = copies.find(|copy| copy.number == handing.copy)?;
            let draft = plan::read(from, plan.id, copy.number).ok()?;
            let fresh = Plan::new(1, false, false);
            let tasks = fresh.with(&draft);
            let taken =
                bring(ctx, from, home, plan.id, copy).and_then(|()| say_taken(from, plan.id));
            taken.map(|()| {
                let kept = new(copy, tasks, handing.notes.clone());
                (kept, copy, handing.notes.clone())
            })
        }
        None => {
            let plans = kept.plans.iter().rev();
            let mut plans = plans.filter(|plan| plan.is_open());
            let plan = plans
                .next()
                .filter(|plan| plan.state == PlanState::Working)?;
            let copy = plan.approved.as_ref()?;
            let draft = plan::read(from, plan.id, copy.number).ok()?;
            let notes = plan
                .answered
                .as_ref()
                .map(|answered| answered.notes.clone());
            let notes = notes.unwrap_or_default();
            let window = ctx.info().context_window;
            let is_long = window.is_some_and(|tokens| draft.text.len() as u64 > tokens);
            let whole = Whole {
                title: &draft.title,
                text: &draft.text,
                tasks: &plan.tasks,
                only_at: is_long.then(|| format!("{}/{PLAN}", words::folder(1))),
            };
            let names: Vec<&str> = copy.files.iter().map(|file| file.name.as_str()).collect();
            let says = words::handed(&notes, &names, &whole);
            bring(ctx, from, home, plan.id, copy)
                .and_then(|()| say_taken(from, plan.id))
                .map(|()| {
                    let mut kept = new(copy, plan.tasks.clone(), notes.clone());
                    kept.untold = Some(says);
                    (kept, copy, notes)
                })
        }
    };
    match taken {
        Ok((kept, copy, notes)) => {
            let tasks = &kept.plans.first()?.tasks;
            let with = if notes.trim().is_empty() {
                ""
            } else {
                " with notes"
            };
            let says = format!("Plan approved{with} {}", review::line(copy, tasks));
            Some(Taken {
                kept,
                says: (PlanNote::Approved, says),
            })
        }
        Err(error) => {
            ctx.warn(
                &format!("The plan couldn't be brought to this session: {error}"),
                "it is still in the session that you came from",
            );
            None
        }
    }
}

/// Say in the folder of the first session that plan `id` is carried out in another one.
fn say_taken(from: &Path, id: u32) -> io::Result<()> {
    files::replace(&from.join(TAKEN), id.to_string().as_bytes())
}

/// What is kept of the plan in its new session.
fn new(copy: &Copy, tasks: crate::tasks::Tasks, notes: String) -> Kept {
    let copy = Copy {
        number: 1,
        why: None,
        ..copy.clone()
    };
    let mut plan = Plan::new(1, false, false);
    plan.state = PlanState::Working;
    plan.copies = 1;
    plan.answered = Some(Answered {
        copy: copy.clone(),
        notes,
    });
    plan.approved = Some(copy);
    plan.tasks = tasks.settled();
    Kept {
        last: 1,
        plans: vec![plan],
        ..Kept::default()
    }
}

/// Copy the files of `copy` to the copies of the new session, and to the folder that its model
/// writes to. No command has run in the new session, so nothing is there that leads elsewhere.
fn bring(ctx: &SessionCtx, from: &Path, home: &Path, id: u32, copy: &Copy) -> io::Result<()> {
    let from = plan::copies(from, id).join(copy.number.to_string());
    let folder = session_dir(ctx).map(|dir| dir.join(SESSION_PLAN_DIR).join("1"));
    let places = [Some(plan::copies(home, 1).join("1")), folder];
    let names = copy.files.iter().map(|file| file.name.as_str());
    for name in names.chain([PLAN]) {
        let bytes = files::read(&from.join(name), MOST)?;
        let bytes = bytes.ok_or_else(|| io::Error::other(format!("{name} is gone")))?;
        for place in places.iter().flatten() {
            let file = place.join(name);
            files::private_dir(file.parent().unwrap_or(place))?;
            files::replace(&file, &bytes)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
