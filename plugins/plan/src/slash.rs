//! The `/plan` slash command.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::PlanState;
use servo_agent_plugin_sdk::{
    CommandActivity, CommandDoc, Completion, FrontendServices, NoticeKind, Page, Result,
    SessionHandle, SlashCommand,
};

use crate::review;
use crate::settings::ID;
use crate::track::HAND_OFF;
use crate::track::{Hub, Said, Track};

const SUMMARY: &str = "Have Servo plan with you before it changes anything.";
const USAGE: &str = "[<what> | cancel]";
const DETAILS: &str = "Until you approve a plan, Servo can read and run commands, but not change \
     your project. The plan opens on the whole screen. You can write notes while you read it, \
     approve it, or send it back. Then Servo works through its tasks.\n\n\
     - `/plan move the sessions to SQLite` starts and says what you want\n\
     - `/plan` starts without a word, or opens the plan that there is";

pub(crate) struct PlanSlash(pub(crate) Arc<Hub>);

#[async_trait]
impl SlashCommand for PlanSlash {
    fn name(&self) -> &str {
        "plan"
    }

    fn summary(&self) -> &str {
        SUMMARY
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Opening the plan")
            .with_argument("Starting plan mode")
            .with_form("cancel", "Canceling the plan")
    }

    fn usage(&self) -> &str {
        USAGE
    }

    fn details(&self) -> &str {
        DETAILS
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("cancel", "Leave plan mode, or give up the plan").with_details(
                "It works at any time. Before there is a plan, Servo goes on with what you asked \
                 without one. What was done for a plan stays.",
            ),
        ]
    }

    async fn completions(
        &self,
        args: &str,
        _services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        let track = self.0.known(&session.id());
        let is_open = track.is_some_and(|track| track.facts().is_some());
        match is_open && "cancel".starts_with(args.trim_start()) {
            true => vec![Completion::new(
                "cancel",
                "Leave plan mode, or give up the plan",
            )],
            false => Vec::new(),
        }
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        if let Err(problem) = self.answer(args.trim(), services, &session).await {
            services.notice(NoticeKind::Feedback, &session.redact_text(&problem));
        }
        Ok(())
    }
}

impl PlanSlash {
    async fn answer(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: &Arc<dyn SessionHandle>,
    ) -> Said<()> {
        if session.depth() > 0 {
            return Err("A plan is for the session that you started, not for an agent's".into());
        }
        let ctx = session.plugin_ctx(ID);
        let ctx = ctx.ok_or("A plan can't be used in this session")?;
        if !session.hooks_active(ID) {
            return Err("Plans are off in this session after an error. /reload may help".into());
        }
        let track = self.0.track(&ctx);
        let state = track.facts().map(|facts| facts.state);
        match (args, state) {
            // The review has this run.
            (HAND_OFF, _) => track.hand_off(services, session).await?,
            ("cancel", _) => track.cancel().await?,
            ("", Some(PlanState::Waiting)) => track.ask().await?,
            ("", Some(PlanState::Working)) => return show(&track, services).await,
            ("", Some(_)) => {
                track.joined();
                return Err(
                    "Plan mode is on. Servo shows you the plan when it is written. /plan cancel \
                     leaves it"
                        .to_owned(),
                );
            }
            ("", None) => track.start_for_owner(false).await?,
            (what, state) => {
                match state {
                    Some(PlanState::Planning | PlanState::Waiting) => track.joined(),
                    _ => track.start_for_owner(true).await?,
                }
                services
                    .submit(what.to_owned())
                    .map_err(|error| format!("Your message was not sent: {error}"))?;
            }
        }
        services.done();
        Ok(())
    }
}

/// Show the plan that is worked on, and take the owner's notes on it.
async fn show(track: &Arc<Track>, services: &dyn FrontendServices) -> Said<()> {
    let page = |hint: Option<&str>| {
        let review = track.running()?;
        let review = match hint {
            Some(hint) => {
                let mut review = review.with_notes(String::new());
                review.hint = hint.to_owned();
                review
            }
            None => review,
        };
        let title = track.facts().map(|facts| facts.title).unwrap_or_default();
        Ok::<_, String>(Page::review(format!("Plan › {title}"), review))
    };
    let up = services
        .open_page(page(None)?)
        .await
        .map_err(|_| "The plan can't be shown here. `plan show` prints its tasks".to_owned())?;
    let mut changes = track.changes();
    let mut hint = None;
    loop {
        let act = tokio::select! {
            act = up.next() => act,
            Ok(()) = changes.changed() => {
                if let Ok(page) = page(hint) {
                    up.show(page);
                }
                continue;
            }
        };
        let Some(act) = act else {
            break;
        };
        let text = act.text.unwrap_or_default();
        match act.action.as_str() {
            "send" if !text.trim().is_empty() => match track.send_notes(&text).await {
                Ok(()) => {
                    hint = Some(review::SENT);
                    up.show(page(hint)?);
                }
                Err(problem) => up.say(&problem),
            },
            "keep" => track.keep_notes(&text),
            _ => {}
        }
    }
    services.done();
    Ok(())
}
