//! The `/goal` slash command.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, CommandDoc, Completion, FrontendServices, NoticeKind, Result, SessionHandle,
    SlashCommand,
};

use crate::form;
use crate::goal::{Stands, Wish};
use crate::page;
use crate::settings::ID;
use crate::track::{Hub, Said, Track};

const SUMMARY: &str = "Say what has to be true at the end, and have Servo go on until it is.";
const USAGE: &str = "[<goal> | pause | resume | end]";
const DETAILS: &str = "Servo starts another turn whenever the model stops too early. It has a \
     second model look at the work before the goal counts as met, and it asks you at a limit of \
     cost and turns.\n\n\
     - `/goal all tests pass and the changelog is written` sets that goal and starts\n\
     - `/goal` shows how the goal stands. Without one it has you fill in a goal, with a command \
     that has to succeed and with limits";

pub(crate) struct GoalSlash(pub(crate) Arc<Hub>);

#[async_trait]
impl SlashCommand for GoalSlash {
    fn name(&self) -> &str {
        "goal"
    }

    fn summary(&self) -> &str {
        SUMMARY
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Opening the goal")
            .with_argument("Setting the goal")
            .with_form("pause", "Pausing the goal")
            .with_form("resume", "Resuming the goal")
            .with_form("end", "Ending the goal")
    }

    fn usage(&self) -> &str {
        USAGE
    }

    fn details(&self) -> &str {
        DETAILS
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("pause", "Start no more turns for the goal").with_details(
                "The goal stays, and a turn that Servo started for it is interrupted. \
                 `/goal resume` goes on.",
            ),
            CommandDoc::new("resume", "Go on with a goal that is paused"),
            CommandDoc::new("end", "Give the goal up").with_details("What was done stays."),
        ]
    }

    async fn completions(
        &self,
        args: &str,
        _services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        let stands = self.0.known(&session.id()).and_then(|track| track.stands());
        let ways: &[(&str, &str)] = match stands {
            None => &[],
            Some(Stands::Paused | Stands::NeedsInput | Stands::AtLimit) => {
                &[("resume", "Go on with the goal"), ("end", "Give it up")]
            }
            Some(_) => &[
                ("pause", "Start no more turns for it"),
                ("end", "Give it up"),
            ],
        };
        ways.iter()
            .filter(|(way, _)| way.starts_with(args.trim_start()))
            .map(|(way, says)| Completion::new(*way, *says))
            .collect()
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

impl GoalSlash {
    async fn answer(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: &Arc<dyn SessionHandle>,
    ) -> Said<()> {
        if session.depth() > 0 {
            return Err("A goal is for the session that you started, not for an agent's".into());
        }
        let ctx = session.plugin_ctx(ID);
        let ctx = ctx.ok_or("A goal can't be used on this session")?;
        if !session.hooks_active(ID) {
            return Err("Goals are off in this session after an error. /reload may help".into());
        }
        let track = self.0.track(&ctx);
        match args {
            "" if track.stands().is_some() => {
                return page::show(&self.0, &track, services, session).await;
            }
            "" => return fill(&self.0, &track, services, session).await,
            "pause" => stop(track.pause()?, session).await,
            "end" => stop(track.give_up()?, session).await,
            "resume" => track.resume().await?,
            text => return start(&track, services, form::fresh(text, self.0.limits()), false),
        }
        services.done();
        Ok(())
    }
}

/// Interrupt the turn that Servo started for a goal which it stopped working on.
pub(crate) async fn stop(runs: bool, session: &Arc<dyn SessionHandle>) {
    if runs {
        // The goal has stopped either way.
        let _ = session.interrupt().await;
    }
}

/// Send the goal to the model, which sets it. `filled` says that the owner did not type it
/// after the command.
fn start(track: &Track, services: &dyn FrontendServices, wish: Wish, filled: bool) -> Said<()> {
    let text = wish.text.clone();
    track.wish(wish);
    let sent = match filled {
        true => services.submit_as(text.clone(), format!("/goal {text}")),
        false => services.submit(text),
    };
    sent.map_err(|error| {
        track.unwish();
        format!("The goal was not set: {error}")
    })?;
    services.done();
    Ok(())
}

/// Whether what the session's model costs is known.
pub(crate) fn priced(hub: &Hub, session: &Arc<dyn SessionHandle>) -> bool {
    hub.has_price(&session.model())
}

/// Have the owner fill in a goal, and start with it.
pub(crate) async fn fill(
    hub: &Hub,
    track: &Track,
    services: &dyn FrontendServices,
    session: &Arc<dyn SessionHandle>,
) -> Said<()> {
    let page = form::empty(services).await.map_err(|_| {
        "A goal can't be filled in here. Type it after the command: /goal <goal>".to_owned()
    })?;
    let start_with = form::fresh("", hub.limits());
    let wish = form::ask(&*page, &start_with, false, priced(hub, session), session).await;
    drop(page);
    match wish {
        Some(wish) => start(track, services, wish, true),
        None => {
            services.done();
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests;
