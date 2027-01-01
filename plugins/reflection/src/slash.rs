//! The `/reflect` slash command.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::rpc::SuggestionPlace;
use servo_agent_plugin_sdk::{
    AsideSession, CommandActivity, ConfigAdmin, Error, FrontendServices, Memories, MemoryProblem,
    NewSession, NoticeKind, OpenPage, PageAnswer, PageField, PageQuestion, PastSession, Result,
    SessionHandle, SessionId, SlashCommand, StoredSession, SwitchTo, Warning,
};
use tokio::time::MissedTickBehavior;

use crate::accept;
use crate::branch::Made;
use crate::config::{OfSession, ProjectConfig};
use crate::here;
use crate::outside;
use crate::page::{self, Drafts, Look, Offer, Offers, Redact};
use crate::pass::Reflection;
use crate::review::{About, PURPOSE};
use crate::settings::Change;
use crate::setup;
use crate::suggest::{Does, Draft, Fix, Maker, State, Suggestion};

const SUMMARY: &str = "Look through what Servo learned from finished sessions.";
const DETAILS: &str = "When nothing has happened in a session for a few hours, Servo reads it again \
     in the background and keeps what would have made it go better: what you had to correct or \
     told it, and commands that only worked another way. What is about you becomes a \
     [memory](/memory). What everybody in the project needs becomes a suggestion, for a line in \
     its instructions or for a command to deny or to ask about. A ticket that you corrected \
     becomes one too, when an MCP server can change it.\n\n\
     - `/reflect here` reads the session that you are in at once, also while reflection is off\n\
     - `Enter` accepts a suggestion in a new branch, `e` edits it, and `d` declines it for good\n\
     - `b` has it go to your last branch or into your open files instead\n\
     - `p` creates a pull request for the branch of an accepted suggestion\n\
     - `u` undoes a change to a memory, for good, or takes a decision about a suggestion back\n\
     - `o` opens the session that it came from\n\
     - `r`, or `/reflect review`, talks a suggestion over in a session of its own, where Servo \
     can reword it for you to decide on\n\
     - `s`, or `/reflect setup`, turns it on or off and sets the model, how often it looks, and \
     what it may cost\n\n\
     Of the memories, what you typed yourself or what commands showed is saved at once. What may weaken security, \
     and anything that only the model said, waits for you in `/memory`.";

/// How often the notes are read again while the page is up.
const REFRESH: Duration = Duration::from_secs(2);

pub(crate) enum ReflectSlash {
    On(Arc<Reflection>),
    /// The owner did not trust the project.
    Refused,
}

#[async_trait]
impl SlashCommand for ReflectSlash {
    fn name(&self) -> &str {
        "reflect"
    }

    fn summary(&self) -> &str {
        SUMMARY
    }

    fn usage(&self) -> &str {
        "[here|review|setup]"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Opening reflection").with_form("here", "Reading this session")
    }

    fn opens(&self) -> bool {
        true
    }

    fn details(&self) -> &str {
        DETAILS
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let tell = |text: &str| services.notice(NoticeKind::Feedback, text);
        let form = args.trim();
        if !["", "here", "review", "setup"].contains(&form) {
            tell(
                "/reflect opens a page, /reflect here reads this session now, /reflect review \
                 talks its suggestions over, and /reflect setup sets it up",
            );
            return Ok(());
        }
        let Self::On(reflection) = self else {
            tell(
                "Reflection is off here because you did not trust this project. Run servo trust \
                 grant in its folder, then restart servo",
            );
            return Ok(());
        };
        match form {
            "setup" => return setup::run(reflection, services, &session).await,
            "here" => {
                here::run(reflection, services, session.as_ref()).await;
                return Ok(());
            }
            _ => {}
        }
        let own = session.id();
        let redacts = Arc::clone(&session);
        let redact: Arc<Redact> = Arc::new(move |text: &str| redacts.redact_text(text));
        let mut up = Up {
            reflection: Arc::clone(reflection),
            session,
            redact,
            sessions: Vec::new(),
            config: services.config(),
            drafts: Drafts::default(),
            to: SuggestionPlace::default(),
        };
        if let Err(why) = up.list().await {
            tell(&(up.redact)(&format!(
                "The sessions could not be read: {why}"
            )));
            return Ok(());
        }
        let look = match up.look().await {
            Ok(look) => look,
            Err(problem) => {
                tell(&(up.redact)(&problem.to_string()));
                return Ok(());
            }
        };
        if form == "review" {
            return up.review(services, look.first_offer()).await;
        }
        let Ok(page) = services.open_page(look.page()).await else {
            services.print(&look.text());
            return Ok(());
        };
        let left = up.attend(page.as_ref(), services, look).await;
        drop(page);
        match left {
            Some(Left::Review(one)) => up.review(services, Some(&one)).await?,
            Some(Left::To(session)) if session == own => tell("It came from this session"),
            Some(Left::To(session)) => {
                let stored = StoredSession::new(session.to_string());
                services.switch_to(SwitchTo::Stored(stored)).await?;
            }
            None => {}
        }
        Ok(())
    }
}

/// What the owner leaves the page for.
enum Left {
    To(SessionId),
    Review(Box<Suggestion>),
}

struct Up {
    reflection: Arc<Reflection>,
    session: Arc<dyn SessionHandle>,
    redact: Arc<Redact>,
    sessions: Vec<PastSession>,
    config: Option<Arc<dyn ConfigAdmin>>,
    drafts: Drafts,
    /// Where an accepted suggestion goes.
    to: SuggestionPlace,
}

impl Up {
    fn maker(&self) -> Maker {
        Maker {
            root: self.reflection.root.clone(),
            project: self.reflection.project(),
            config: self.config.clone().map(|config| {
                let session = Arc::clone(&self.session);
                Arc::new(OfSession { config, session }) as Arc<dyn ProjectConfig>
            }),
            servers: self.reflection.servers.get(),
        }
    }

    async fn list(&mut self) -> Result<()> {
        self.sessions = self.session.past_sessions()?.list().await?;
        Ok(())
    }

    async fn look(&mut self) -> std::result::Result<Look, MemoryProblem> {
        let memories = match self.reflection.memories.get() {
            Some(store) => store.read().await?,
            None => Memories::default(),
        };
        let maker = self.maker();
        let offers = Offers::read(&self.reflection, &maker, &mut self.drafts, self.to).await;
        let redact = Arc::clone(&self.redact);
        Ok(Look::new(
            &self.reflection,
            &self.sessions,
            &memories,
            offers,
            redact,
        ))
    }

    /// Do what the owner asks for until they close the page or leave it for something
    /// else, which this returns.
    async fn attend(
        &mut self,
        page: &dyn OpenPage,
        services: &dyn FrontendServices,
        mut look: Look,
    ) -> Option<Left> {
        let mut changes = self.reflection.hub.changes();
        let mut tick = tokio::time::interval(REFRESH);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        tick.reset();
        loop {
            let (act, is_new) = tokio::select! {
                act = page.next() => (Some(act?), true),
                _ = changes.changed() => (None, true),
                _ = tick.tick() => (None, false),
            };
            let said = match &act {
                None => None,
                Some(act) => {
                    let row = act.row().unwrap_or_default();
                    match act.action.as_str() {
                        page::OPEN => match look.session(row) {
                            Some(session) => return Some(Left::To(session.id.clone())),
                            None => None,
                        },
                        page::REVIEW => match look.offer(row) {
                            Some(offer) => {
                                return Some(Left::Review(Box::new(offer.suggestion.clone())));
                            }
                            None => None,
                        },
                        page::SETUP => {
                            let reflection = Arc::clone(&self.reflection);
                            let done = setup::run(&reflection, services, &self.session).await;
                            let latest = self.reflection.hub.lock().latest.clone();
                            self.reflection = latest.unwrap_or(reflection);
                            done.err().map(|error| error.to_string())
                        }
                        page::UNDO => match look.memory(row) {
                            Some(name) => self.undo(name).await,
                            None => None,
                        },
                        page::PLACE => {
                            self.to = look.goes().next();
                            None
                        }
                        what => match look.offer(row) {
                            Some(offer) => self.decide(page, services, what, offer).await,
                            None => None,
                        },
                    }
                }
            };
            // Another place for a change is no news about the change.
            let is_new = is_new && act.is_none_or(|act| act.action != page::PLACE);
            match is_new {
                true => self.drafts = Drafts::default(),
                false => self.drafts.age(),
            }
            if let Ok(now) = self.look().await
                && !now.is_same(&look)
            {
                page.show(now.page());
                look = now;
            }
            if let Some(said) = said.filter(|said| !said.is_empty()) {
                page.say(&(self.redact)(&said));
            }
        }
    }

    /// Show `suggestion` in the review of this project, in a new one when none is open.
    async fn review(
        &self,
        services: &dyn FrontendServices,
        suggestion: Option<&Suggestion>,
    ) -> Result<()> {
        let Some(suggestion) = suggestion else {
            services.notice(NoticeKind::Feedback, "There is nothing to decide on");
            return Ok(());
        };
        let kept = &self.reflection.kept;
        let is_open =
            |past: &&PastSession| past.is_open && past.purpose.as_deref() == Some(PURPOSE);
        let session = match self.sessions.iter().find(is_open) {
            // It is in front of the owner.
            _ if kept.review(&self.session.id()).is_some() => self.session.id(),
            Some(open) => {
                let stored = StoredSession::new(open.id.to_string());
                services.switch_to(SwitchTo::Stored(stored)).await?.id
            }
            None => {
                let mut new = NewSession::default()
                    .without_worktree()
                    .with_purpose(PURPOSE)
                    .with_read_only(true);
                new.cwd = self.session.cwd();
                services.switch_to(SwitchTo::New(new)).await?.id
            }
        };
        let about = About {
            suggestion: suggestion.id.clone(),
            told: false,
        };
        if let Err(error) = kept.set_review(&session, &about) {
            let why = format!("Servo does not know which suggestion you mean: {error}");
            services.warn(&Warning::new(why, "say it in your message"));
        }
        let (reflection, one) = (Arc::clone(&self.reflection), suggestion.clone());
        let opening = tokio::task::spawn_blocking(move || reflection.opening(&one));
        let opening = opening
            .await
            .map_err(|error| Error::Other(error.to_string()))?;
        services.print(&(self.redact)(&opening));
        Ok(())
    }

    /// Do `what` with a suggestion, as it stands on the page. Gives what there is to say.
    async fn decide(
        &self,
        page: &dyn OpenPage,
        services: &dyn FrontendServices,
        what: &str,
        offer: &Offer,
    ) -> Option<String> {
        let suggestion = &offer.suggestion;
        // A review can have changed it since it was shown.
        let there = self.reflection.suggestions();
        let is_as_shown = |one: &Suggestion| one.id == suggestion.id && one.does == suggestion.does;
        if !there.iter().any(is_as_shown) {
            return Some("It changed meanwhile. Read it once more".to_owned());
        }
        match what {
            page::ACCEPT => {
                let draft = offer.draft.as_ref()?;
                return Some(match self.accept(services, offer, draft).await {
                    Ok(said) => said,
                    Err(why) if why == accept::CHANGED => why,
                    Err(why) => format!("Nothing was accepted: {why}"),
                });
            }
            page::DECLINE => {
                let noted = self
                    .reflection
                    .note(suggestion, State::Declined, None)
                    .await;
                let said = noted.map(|()| "Declined. It is not suggested again".to_owned());
                return Some(said.unwrap_or_else(|why| why));
            }
            page::TAKE_BACK => {
                let back = self.reflection.take_back(&self.maker(), suggestion).await;
                let said = back.map(|()| "It is there to decide on again".to_owned());
                return Some(said.unwrap_or_else(|why| why));
            }
            page::PULL => {
                let (branch, _) = suggestion.branch()?;
                page.say("Creating the pull request");
                let pull = self.reflection.pull(branch, &*self.redact).await;
                return Some(match pull {
                    Ok(pull) => format!("Created {}", pull.url),
                    Err(why) => why,
                });
            }
            page::EDIT => {}
            _ => return None,
        }
        let does = edited(page, &suggestion.does).await?;
        let project = &self.reflection.project;
        let kept = self.reflection.kept.change_suggestions(project, |there| {
            if let Some(one) = there.iter_mut().find(|one| one.id == suggestion.id) {
                // The words are the owner's now.
                (one.does, one.before) = (does, None);
            }
        });
        Some(match kept.await {
            Ok(()) => "Changed. Nothing is written before you accept it".to_owned(),
            Err(error) => format!("What you decided could not be written down: {error}"),
        })
    }

    /// Accept `offer` where the page says. Gives what there is to say.
    async fn accept(
        &self,
        services: &dyn FrontendServices,
        offer: &Offer,
        draft: &Draft,
    ) -> std::result::Result<String, String> {
        let suggestion = &offer.suggestion;
        if let Does::Correct(fix) = &suggestion.does {
            self.correct(services, fix).await?;
            self.reflection
                .note(suggestion, State::Accepted, None)
                .await?;
            return Ok(
                "A session in the background makes the change. It asks you before it sends \
                 anything"
                    .to_owned(),
            );
        }
        // One that cannot be read is not the same as none.
        self.reflection.look_for_repository()?;
        let to = match offer.branch {
            Some(_) => self.to,
            None => SuggestionPlace::OpenFiles,
        };
        let maker = self.maker();
        let made = self
            .reflection
            .accept(&maker, suggestion, draft, to)
            .await?;
        Ok(match (made, suggestion.kind()) {
            (Made::Branch { name, .. }, _) => {
                format!("It is on {name} now. Your open files are as they were")
            }
            (_, Change::Workflows) => "Done, and not committed. /workflows has it now".to_owned(),
            _ => "Done, and not committed. It works from the next session on".to_owned(),
        })
    }

    /// Start the session that corrects something outside the project. Says whether it can.
    async fn correct(
        &self,
        services: &dyn FrontendServices,
        fix: &Fix,
    ) -> std::result::Result<(), String> {
        let mut new = NewSession::default()
            .without_worktree()
            .with_purpose(outside::PURPOSE)
            .with_only_command(&fix.command);
        new.cwd = self.session.cwd();
        let aside = AsideSession::new(new, outside::task(fix));
        let started = services.switch_to(SwitchTo::Aside(aside)).await;
        started.map(drop).map_err(|error| error.to_string())
    }

    async fn undo(&self, name: &str) -> Option<String> {
        let store = self.reflection.memories.get()?;
        Some(match store.undo(name).await {
            Ok(()) => format!("Undid it. Reflection does not change {name} that way again"),
            Err(problem) => problem.to_string(),
        })
    }
}

/// `does` with the text that the owner types for it. `None` when they leave it.
async fn edited(page: &dyn OpenPage, does: &Does) -> Option<Does> {
    let title = match does {
        Does::Remove { .. } => "Write what stands there instead",
        Does::Line { .. } => "Edit the line",
        Does::Rule { .. } | Does::Hook { .. } => "Edit the command",
        Does::Correct(_) => "Edit what is right",
        // It is a whole file, which one field does not hold.
        Does::Workflow(_) | Does::Agent(_) | Does::Skill(_) => return None,
    };
    let now = does.words().to_owned();
    let question = PageQuestion::new(title).with_field(Some(PageField::new(now)));
    let Some(PageAnswer::Typed(typed)) = page.ask(question).await else {
        return None;
    };
    does.reworded(&typed)
}

#[cfg(test)]
pub(crate) mod tests;
