//! The `/jobs` slash command.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    BackgroundKind, CommandActivity, CommandDoc, FrontendServices, NoticeKind, Result,
    SessionHandle, SlashCommand,
};

use crate::agents;
use crate::command::{SlashRequest, parse_slash};
use crate::manager::{self, Host, now_ms};
use crate::page::{self, Jobs, Redact};
use crate::render::{MARKDOWN_HEADER, list_rows, status_label_with};
use crate::timer;

const SUMMARY: &str = "Show this session's background jobs, read their logs, or stop one.";
const USAGE: &str = "[list | logs <id> [--tail N | --from BYTE] | kill <id>]";
const DETAILS: &str = "Shows this session's background jobs beside what each printed last, and stops them. \
     Agents are in `/agents`.\n\n\
     - `/jobs list` prints them, unverified jobs and why among them\n\
     - `/jobs logs <id>` reads a log: the last 200 lines, or `--tail N` / `--from BYTE`; an \
     agent has none, so read it with `/agents`\n\
     - `/jobs kill <id>` stops a job or an agent, and `/jobs kill wake` a wake that waits \
     for time alone\n\
     - `/jobs` never starts one; the model does, with the `job` command";

/// What `/jobs` lists. Agents have a screen of their own, which says more of them.
const COMMANDS: Option<BackgroundKind> = Some(BackgroundKind::Command);

/// The `/jobs` slash command.
pub(crate) struct JobsSlash;

#[async_trait]
impl SlashCommand for JobsSlash {
    fn name(&self) -> &str {
        "jobs"
    }

    fn summary(&self) -> &str {
        SUMMARY
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Opening background jobs")
            .with_form("logs", "Reading the log")
            .with_form("kill", "Stopping {}")
    }

    fn opens(&self) -> bool {
        true
    }

    fn usage(&self) -> &str {
        USAGE
    }

    fn details(&self) -> &str {
        DETAILS
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("list", "List this session's background jobs")
                .with_details("Prints them as a table. Agents are in `/agents`."),
            CommandDoc::new("logs", "Read a background job's log")
                .with_usage("<id> [--tail N | --from BYTE]")
                .with_details(
                    "Reads the job's log: the last 200 lines by default, `--tail N` lines, \
                     or from byte offset `--from BYTE`. `--tail` and `--from` cannot be used \
                     together. An agent has no log; open it with `/agents`.",
                ),
            CommandDoc::new("kill", "Stop a background job")
                .with_usage("<id>")
                .with_details(
                    "Stops the job with the given id. An agent stops with everything it \
                     started.",
                ),
        ]
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let request = match parse_slash(args) {
            Ok(request) => request,
            Err(problem) => {
                services.notice(NoticeKind::Feedback, &session.redact_text(&problem));
                return Ok(());
            }
        };
        let host = Host::for_session(session.as_ref());
        if matches!(request, SlashRequest::Show) {
            let session = Arc::clone(&session);
            let redact: Arc<Redact> = Arc::new(move |text: &str| session.redact_text(text));
            // A surface without pages has them as text, and so has a list that failed.
            if let Ok(jobs) = Jobs::read(&host, redact).await
                && let Ok(up) = services.open_page(jobs.page()).await
            {
                page::attend(up, &host, jobs).await;
                return Ok(());
            }
        }
        let redact = |text: &str| session.redact_text(text);
        match request {
            SlashRequest::Show | SlashRequest::List => {
                let timer = host.background().and_then(|background| background.timer());
                let timer = timer
                    .map(|timer| format!("{} in {}", timer::NAME, timer::left(&timer, now_ms())));
                match list_rows(&host, COMMANDS, &redact).await {
                    Ok(rows) if rows.is_empty() && timer.is_some() => {
                        services.print(&timer.unwrap_or_default());
                    }
                    Ok(rows) if rows.is_empty() => {
                        services.done();
                        services.notice(NoticeKind::Feedback, "No background jobs");
                    }
                    Ok(rows) => {
                        let mut out = String::from(MARKDOWN_HEADER);
                        for row in rows {
                            out.push('\n');
                            out.push_str(&row.markdown_row());
                        }
                        if let Some(timer) = timer {
                            out.push_str("\n\n");
                            out.push_str(&timer);
                        }
                        services.print(&out);
                    }
                    Err(error) => services.notice(
                        NoticeKind::Feedback,
                        &session.redact_text(&error.to_string()),
                    ),
                }
            }
            SlashRequest::Logs { id, selection } => {
                let read = match agents::refuse_log(
                    session.as_ref(),
                    &id,
                    "open it with /agents",
                    "open it with /workflows",
                )
                .await
                {
                    Ok(()) => manager::logs(&host, &id, selection, &redact).await,
                    Err(error) => Err(error),
                };
                match read {
                    Ok(text) => services.print(&text),
                    Err(error) => services.notice(
                        NoticeKind::Feedback,
                        &session.redact_text(&error.to_string()),
                    ),
                }
            }
            SlashRequest::Kill { id } if id == timer::ID => {
                let background = host.background();
                let stopped = background.is_some_and(|background| background.stop_timer());
                services.done();
                services.notice(
                    NoticeKind::Feedback,
                    match stopped {
                        true => "Stopped the timed wake",
                        false => "No timed wake is armed",
                    },
                );
            }
            SlashRequest::Kill { id } => {
                let stopped = match agents::stop(session.as_ref(), &id).await {
                    Ok(Some((agent, _))) => Ok(agent.state.to_string()),
                    Ok(None) if session.stop_job(&id, true).await? => Ok("stopped".to_owned()),
                    Ok(None) => manager::kill(&host, &id, None)
                        .await
                        .map(|record| status_label_with(&record, &redact)),
                    Err(error) => Err(error),
                };
                let said = match stopped {
                    Ok(label) => {
                        services.done();
                        label
                    }
                    Err(error) => session.redact_text(&error.to_string()),
                };
                services.notice(NoticeKind::Feedback, &said);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
