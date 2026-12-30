//! `servo github`: the owner's sign-in to GitHub, from a shell.

use std::io::{self, IsTerminal as _};
use std::time::Duration;

use servo_agent_core::ConfigOverride;
use servo_agent_plugin_github::{Account, SignInProblem, Via};
use servo_agent_sdk::{Role, SecretsSlot};

use crate::app::{host_context, load_from, require_plugin, sources_for};
use crate::args::{Fail, GitHubArgs};
use crate::out::Out;
use crate::style::{self, Ink};
use crate::table::{printable, printable_json};
use crate::verbs::Verb;

pub(crate) fn run(args: GitHubArgs, verb: &Verb, overrides: &[ConfigOverride]) -> Result<(), Fail> {
    let sources = sources_for(verb.needs, overrides)?;
    let (sources, _, set) = load_from(&sources, verb.needs.plugin_set()?)?;
    require_plugin(&set, verb.plugin)?;
    let slot = SecretsSlot::new();
    slot.provide(set.secret_store());
    let host = host_context(&sources);
    let account = Account::new(slot.handle(), host.servo_home());
    let mut out = Out::stdout();
    let ink = style::stdout_ink();
    let runtime = crate::runtime(verb.needs)?;
    match args {
        GitHubArgs::SignIn => {
            let entering = runtime
                .block_on(account.begin())
                .map_err(|why| fail(&why))?;
            let copied = runtime.block_on(copied(&entering.code));
            out.text(the_code(&entering.code, entering.url, copied, &ink))?;
            // Only where somebody sits, and after the code, which the browser may cover.
            let attended = io::stdin().is_terminal() && io::stdout().is_terminal();
            let opened = attended && runtime.block_on(opened(entering.url));
            out.line(waiting(opened, entering.lasts, &ink))?;
            let login = runtime
                .block_on(account.finish(entering))
                .map_err(|why| fail(&why))?;
            let done = ink.paint(Role::User, "✓");
            out.line(format!("{done} Signed in as {}", named(&login, &ink)))
        }
        GitHubArgs::Status { json } => {
            let folder = host.cwd().or(host.servo_home());
            let via = match folder {
                Some(folder) => runtime.block_on(account.via(folder)),
                None => Via::Nobody,
            };
            match json {
                true => out.line(as_data(&via)),
                false => out.line(standing(&via, &ink)),
            }
        }
        GitHubArgs::SignOut => {
            runtime
                .block_on(account.sign_out())
                .map_err(|why| fail(&why))?;
            out.line("Signed out of GitHub")
        }
    }
}

/// Whether a tool of this computer put `code` on its clipboard.
#[cfg(feature = "tui")]
async fn copied(code: &str) -> bool {
    servo_agent_tui::copy_with_a_tool(code).await
}

#[cfg(not(feature = "tui"))]
async fn copied(_: &str) -> bool {
    false
}

/// Whether the browser of whoever sits here was opened at `url`.
#[cfg(feature = "tui")]
async fn opened(url: &str) -> bool {
    servo_agent_tui::open_in_browser(url).await.is_ok()
}

#[cfg(not(feature = "tui"))]
async fn opened(_: &str) -> bool {
    false
}

/// What goes on after the code, which can take as long as the owner likes.
fn waiting(opened: bool, lasts: Duration, ink: &Ink) -> String {
    let opened = match opened {
        true => "Your browser opens the page.\n",
        false => "",
    };
    let minutes = (lasts.as_secs() / 60).max(1);
    let unit = if minutes == 1 { "minute" } else { "minutes" };
    let says =
        format!("{opened}Waiting for GitHub… The code works for {minutes} {unit}. Ctrl+C stops.");
    ink.paint(Role::Dim, &says)
}

fn fail(problem: &SignInProblem) -> Fail {
    let hint = match problem {
        SignInProblem::NoStore(_) => "check the system keychain, or sign in with gh auth login",
        SignInProblem::Unreachable => "check the network and try again",
        _ => "run servo github sign-in again for a new code",
    };
    Fail::new(problem.to_string(), hint).exiting(1)
}

fn named(login: &str, ink: &Ink) -> String {
    ink.paint(Role::Accent, &format!("@{}", printable(login)))
}

fn the_code(code: &str, url: &str, copied: bool, ink: &Ink) -> String {
    let copied = match copied {
        true => format!(
            "   {} {}",
            ink.paint(Role::User, "✓"),
            ink.paint(Role::Dim, "Copied to your clipboard")
        ),
        false => String::new(),
    };
    format!(
        "Enter this code on {}:\n\n    {}{copied}\n\n{}\n",
        ink.paint(Role::Accent, url),
        ink.paint(Role::Accent, code),
        ink.paint(Role::Dim, "Enter only a code that Servo shows you."),
    )
}

fn standing(via: &Via, ink: &Ink) -> String {
    let (login, with) = match via {
        Via::Servo(login) => (Some(login), "Servo's sign-in"),
        Via::Gh(login) => (login.as_ref(), "gh"),
        _ => return "github.com   not signed in".to_owned(),
    };
    let login = login.map_or_else(|| "signed in".to_owned(), |login| named(login, ink));
    format!("github.com   {login}   {with}")
}

fn as_data(via: &Via) -> String {
    let (via, login) = match via {
        Via::Servo(login) => ("servo", Some(login)),
        Via::Gh(login) => ("gh", login.as_ref()),
        _ => ("none", None),
    };
    let data = serde_json::json!({
        "schema_version": 1,
        "host": "github.com",
        "via": via,
        "login": login,
    });
    printable_json(data.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_code_says_that_it_was_copied_only_when_it_was() {
        let ink = Ink::plain_text();
        let shown = the_code("WDJB-MJHT", "https://github.com/login/device", true, &ink);
        assert_eq!(
            shown,
            "Enter this code on https://github.com/login/device:\n\n    WDJB-MJHT   ✓ Copied to \
             your clipboard\n\nEnter only a code that Servo shows you.\n"
        );
        let shown = the_code("WDJB-MJHT", "https://github.com/login/device", false, &ink);
        assert!(shown.contains("    WDJB-MJHT\n"), "{shown}");
    }

    #[test]
    fn the_command_says_that_it_waits() {
        let says =
            |opened, seconds| waiting(opened, Duration::from_secs(seconds), &Ink::plain_text());
        assert_eq!(
            says(true, 899),
            "Your browser opens the page.\nWaiting for GitHub… The code works for 14 minutes. \
             Ctrl+C stops."
        );
        assert_eq!(
            says(false, 30),
            "Waiting for GitHub… The code works for 1 minute. Ctrl+C stops."
        );
    }

    #[test]
    fn the_status_says_whose_login_is_used() {
        let sample = || "sample-user".to_owned();
        for (via, line, data) in [
            (
                Via::Servo(sample()),
                "github.com   @sample-user   Servo's sign-in",
                ("servo", Some("sample-user")),
            ),
            (
                Via::Gh(Some(sample())),
                "github.com   @sample-user   gh",
                ("gh", Some("sample-user")),
            ),
            (Via::Gh(None), "github.com   signed in   gh", ("gh", None)),
            (Via::Nobody, "github.com   not signed in", ("none", None)),
        ] {
            assert_eq!(standing(&via, &Ink::plain_text()), line);
            let read: serde_json::Value = serde_json::from_str(&as_data(&via)).expect("JSON");
            assert_eq!(read["schema_version"], 1);
            assert_eq!(read["via"], data.0);
            assert_eq!(read["login"], serde_json::json!(data.1));
        }
    }

    #[test]
    fn a_failure_says_what_to_do() {
        let hint = |problem| fail(&problem).to_string();
        assert!(hint(SignInProblem::Expired).contains("in time"));
        assert!(hint(SignInProblem::Denied).contains("refused"));
        assert!(hint(SignInProblem::Unreachable).contains("reach"));
        assert!(hint(SignInProblem::NoStore("locked".to_owned())).contains("locked"));
    }
}
