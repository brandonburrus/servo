//! The slash commands the terminal surface contributes.
//!
//! They are written against [`FrontendServices`] rather than against this
//! crate, so the same `/model` runs in a surface that draws its transcript with
//! another toolkit. Registration is the plugin's job; this is only the list.

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use servo_plugin_api::{
    CreateOpts, Error, FrontendServices, ListFilter, PickItem, Result, ResumeOpts, ResumeTarget,
    SessionHandle, SlashCommand,
};

use crate::frontend::here;

/// The commands this surface contributes, in the order `/help` lists them.
pub(crate) fn builtins() -> Vec<Arc<dyn SlashCommand>> {
    vec![
        Arc::new(Help),
        Arc::new(New),
        Arc::new(Resume),
        Arc::new(Model),
        Arc::new(Quit),
    ]
}

/// `/help`: what this build can be asked to do.
struct Help;

#[async_trait]
impl SlashCommand for Help {
    fn name(&self) -> &str {
        "help"
    }

    fn summary(&self) -> &str {
        "List the commands this build has"
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        services.print(&listing(services.slash_commands()));
        Ok(())
    }
}

/// What `/help` says, from the commands the build registered.
///
/// It is written from the same list the loop routes against, so a command cannot
/// be added without appearing here or removed without leaving.
fn listing(commands: Vec<(String, String)>) -> String {
    let mut text = String::new();
    for (name, summary) in commands {
        let _ = writeln!(text, "- `/{name}` — {summary}");
    }
    text.push_str(
        "\nA command runs here, in the surface; it is not sent to the model and does \
         not become part of the session.",
    );
    text
}

/// `/new`: a session of its own, with nothing carried over but this surface.
struct New;

#[async_trait]
impl SlashCommand for New {
    fn name(&self) -> &str {
        "new"
    }

    fn summary(&self) -> &str {
        "Start a fresh session in this directory and switch to it"
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let opened = services
            .manager()
            .create(CreateOpts::none().with_cwd(here()?))
            .await?;
        say_warnings(services, &opened.warnings);
        services.switch_to(opened.session).await
    }
}

/// `/resume`: a session this directory already ran.
struct Resume;

#[async_trait]
impl SlashCommand for Resume {
    fn name(&self) -> &str {
        "resume"
    }

    fn summary(&self) -> &str {
        "Open a session this directory already ran"
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let here = here()?;
        let target = match args.trim() {
            "" => match choose(services, &here).await? {
                Some(target) => target,
                None => return Ok(()),
            },
            id => ResumeTarget::from_arg(Some(id)),
        };
        let opts = ResumeOpts::new(target, here);
        match services.manager().resume(opts).await {
            Ok(opened) => {
                say_warnings(services, &opened.warnings);
                services.switch_to(opened.session).await
            }
            // Another process is writing this session, so this one cannot be
            // shown instead: the person is told which process to go back to.
            Err(error @ Error::Locked(_)) => {
                services.print(&format!("{error}"));
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
}

/// The session `name` names, or the one picked out of a list.
async fn choose(
    services: &dyn FrontendServices,
    here: &std::path::Path,
) -> Result<Option<ResumeTarget>> {
    let sessions = services.manager().list(ListFilter::in_dir(here)).await?;
    if sessions.is_empty() {
        services.print("there is no session in this directory to resume");
        return Ok(None);
    }
    let items = sessions
        .iter()
        .map(|meta| {
            let label = meta.title.clone().unwrap_or_else(|| meta.id.to_string());
            PickItem::new(label).with_detail(format!("{} · {}", meta.updated_at, meta.model))
        })
        .collect();
    let Some(at) = services.pick("Resume which session?", items).await? else {
        return Ok(None);
    };
    Ok(sessions
        .get(at)
        .map(|meta| ResumeTarget::Id(meta.id.to_string())))
}

/// `/model`: which model this session asks.
struct Model;

#[async_trait]
impl SlashCommand for Model {
    fn name(&self) -> &str {
        "model"
    }

    fn summary(&self) -> &str {
        "Show or change the model this session runs"
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        // A model change is applied between turns, so asking for one mid-turn would
        // wait for that turn with the screen frozen and the keys unrouted. The
        // command says so instead of hanging: the turn can be interrupted with Esc,
        // and the change then goes through.
        if running(&*session).await {
            services.print(
                "this session is running a turn; interrupt it with Esc, then change the model",
            );
            return Ok(());
        }
        let wanted = match args.trim() {
            "" => {
                let models = services.manager().models();
                if models.is_empty() {
                    services.print("this build has no model to switch to");
                    return Ok(());
                }
                let items = models.iter().cloned().map(PickItem::new).collect();
                let Some(at) = services.pick("Switch to which model?", items).await? else {
                    return Ok(());
                };
                match models.get(at) {
                    Some(name) => name.clone(),
                    None => return Ok(()),
                }
            }
            name => name.to_owned(),
        };
        // A model that does not resolve leaves the session on the one it had: the
        // session is the one that decides, so the command asks and reports. The
        // switch can also fail for a reason that has nothing to do with the name,
        // such as the log refusing `model.changed`, so the error is quoted rather
        // than read as a verdict on what was typed.
        match session.set_model(&wanted).await {
            Ok(info) => services.print(&format!("the model is now `{}`", info.model)),
            Err(error) => {
                services.print(&format!(
                    "the model could not be switched to `{wanted}`: {error}"
                ));
            }
        }
        Ok(())
    }
}

/// Whether a turn is in flight, asked of the session and not of the screen.
///
/// The log only gains a turn's reason once it is over, and a turn whose hooks are
/// still running has not committed `turn.started` yet: neither is the question a
/// command is asking. `wait_idle` is: it hands back the turn that ended and stays
/// pending while one runs, so a probe of no duration tells them apart without
/// waiting for the turn to finish.
pub(crate) async fn running(session: &dyn SessionHandle) -> bool {
    tokio::time::timeout(std::time::Duration::ZERO, session.wait_idle())
        .await
        .is_err()
}

/// `/quit`: leave, closing the session the way a finished turn does.
struct Quit;

#[async_trait]
impl SlashCommand for Quit {
    fn name(&self) -> &str {
        "quit"
    }

    fn aliases(&self) -> &[&str] {
        &["exit"]
    }

    fn summary(&self) -> &str {
        "Leave the surface"
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        services.quit();
        Ok(())
    }
}

/// What a resumed session wanted said before it is shown.
fn say_warnings(services: &dyn FrontendServices, warnings: &[String]) {
    for warning in warnings {
        services.print(warning);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::surface::named;

    /// Every name and alias this surface contributes is listed by the spelling it
    /// is reached by, so `/help` and the routing are one list read twice.
    #[test]
    fn what_help_lists_is_what_can_be_asked_for() {
        let commands = builtins();
        let said = listing(crate::surface::listed(&commands));
        for name in commands.iter().flat_map(|command| {
            std::iter::once(command.name()).chain(command.aliases().iter().copied())
        }) {
            assert!(
                said.contains(&format!("- `/{name}`")),
                "`/{name}` is not listed: {said}"
            );
        }
        assert!(
            said.contains("not sent to the model"),
            "the list says what a command does not do: {said}"
        );
    }

    /// An alias is a second way to reach the same command, not a second command:
    /// `/quit` leaves from either name.
    #[test]
    fn an_alias_reaches_the_command_it_aliases() {
        let commands = builtins();
        let quit = named(&commands, "quit").expect("the surface can be left");
        let exit = named(&commands, "exit").expect("`/exit` is the same command");
        assert_eq!(quit.name(), exit.name());
        assert!(named(&commands, "nothing").is_none());
    }
}
