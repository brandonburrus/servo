//! The `/widgets` slash command.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, CommandDoc, Completion, FrontendServices, NoticeKind, Result, SessionHandle,
    SlashCommand,
};

use crate::ID;
use crate::ask::{Decision, InSession, Wants};
use crate::check::{Place, attempt};
use crate::hub::{Hub, apart};
use crate::page;
use crate::store::Widget;

const SUMMARY: &str = "Add small things of your own to Servo, or look at the ones you have.";
const USAGE: &str = "[new <what it should show>]";
const DETAILS: &str = "A widget is a small program that adds a line, a few words beside the \
     model's name, a page, or a slash command. Servo writes it for you and asks before it \
     starts. It runs in a sandbox and can't answer permission questions.\n\n\
     - `/widgets new what this week cost` has Servo make one\n\
     - `/widgets` lists yours. Turn one on or off with `Space`, move its line with `m`, and \
     remove it with `x`";

pub(crate) struct WidgetsSlash(pub(crate) Arc<Hub>);

#[async_trait]
impl SlashCommand for WidgetsSlash {
    fn name(&self) -> &str {
        ID
    }

    fn aliases(&self) -> Vec<&str> {
        vec!["widget"]
    }

    fn summary(&self) -> &str {
        SUMMARY
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Opening your widgets").with_form("new", "Asking for a widget")
    }

    fn usage(&self) -> &str {
        USAGE
    }

    /// Only a terminal draws them.
    fn opens(&self) -> bool {
        true
    }

    fn details(&self) -> &str {
        DETAILS
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("new", "Have Servo make a widget").with_details(
                "Say what it should show, and where if you care. Servo writes a small program, \
                 tries it, and asks you before it is on.",
            ),
        ]
    }

    async fn completions(
        &self,
        args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        match "new".starts_with(args.trim_start()) {
            true => vec![Completion::new("new", "Have Servo make a widget")],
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

impl WidgetsSlash {
    async fn answer(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: &Arc<dyn SessionHandle>,
    ) -> std::result::Result<(), String> {
        if session.depth() > 0 {
            return Err("Widgets are for the session that you started, not for an agent's".into());
        }
        let (word, rest) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
        match (word, rest.trim()) {
            ("", _) => self.list(services, session).await,
            ("new", "") => {
                Err("Say what it should show: /widgets new what this week cost".to_owned())
            }
            ("new", what) => {
                self.0.holds().await.map_err(no_sandbox)?;
                if !session.hooks_active(ID) {
                    return Err(
                        "Widgets are off in this session after an error. /reload may help".into(),
                    );
                }
                let room = self.0.room(&session.id());
                room.wished.store(true, Ordering::SeqCst);
                let sent = services.submit(what.to_owned());
                sent.map_err(|error| {
                    room.wished.store(false, Ordering::SeqCst);
                    format!("The widget was not asked for: {error}")
                })?;
                services.done();
                Ok(())
            }
            (other, _) => Err(format!(
                "/widgets has no {other}. Try /widgets, or /widgets new and what it should show"
            )),
        }
    }

    async fn list(
        &self,
        services: &dyn FrontendServices,
        session: &Arc<dyn SessionHandle>,
    ) -> std::result::Result<(), String> {
        let wants = page::list(&self.0, services, session).await;
        let Some(widget) = wants.map_err(|error| error.message().to_owned())? else {
            return Ok(());
        };
        self.turn_on(&widget, services, session).await
    }

    /// Ask about the files of `widget`, and turn it on after a yes.
    async fn turn_on(
        &self,
        widget: &Widget,
        services: &dyn FrontendServices,
        session: &Arc<dyn SessionHandle>,
    ) -> std::result::Result<(), String> {
        self.0.holds().await.map_err(no_sandbox)?;
        let name = &widget.name;
        let files = widget.folder.clone()?;
        let store = self.0.store()?;
        let tried = attempt(&self.0, name, &files, Place::of(&**session)).await?;
        if tried.broke {
            let why = tried.problems.first().cloned().unwrap_or_default();
            return Err(format!("{name} can't be turned on: {why}"));
        }
        let before = store.before(name);
        let wants = Wants {
            name,
            files: &files,
            before: before.as_ref().map(|(_, before)| before),
            place: widget.place(),
            preview: tried.preview(),
            is_wished: false,
        };
        let decided = wants.decide(&mut InSession(&**session)).await;
        let Decision::On { without_messages } =
            decided.map_err(|error| error.message().to_owned())?
        else {
            services.done();
            return Ok(());
        };
        let (owned, name) = (name.clone(), name.clone());
        apart(move || store.turn_on(&owned, &files, without_messages)).await?;
        self.0.look_again();
        let said = format!("{name} is on. /widgets turns it off");
        services.notice(NoticeKind::Feedback, &said);
        Ok(())
    }
}

fn no_sandbox(why: String) -> String {
    format!("Widgets run only in a sandbox: {why}")
}

#[cfg(test)]
mod tests;
