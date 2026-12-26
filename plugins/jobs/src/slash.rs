//! The `/jobs` slash command.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    CommandDoc, FrontendServices, NoticeKind, Result, SessionHandle, SlashCommand,
};

use crate::agents;
use crate::command::{SlashRequest, parse_slash};
use crate::manager::{self, Host};
use crate::render::{MARKDOWN_HEADER, list_rows, noun, status_label_with};

const SUMMARY: &str = "List this session's background jobs, read one's log, or kill one.";
const USAGE: &str =
    "[list [--only agents|commands] | logs <id> [--tail N | --from BYTE] | kill <id>]";
const DETAILS: &str = "Lists, reads, and stops this session's background jobs, agents included.\n\n\
     - `/jobs` lists them, unverified jobs and why among them; `/jobs list --only agents` or \
     `--only commands` shows one kind\n\
     - `/jobs logs <id>` reads a log: the last 200 lines, or `--tail N` / `--from BYTE`; an \
     agent has none, so read it with `/agents`\n\
     - `/jobs kill <id>` stops a job or an agent\n\
     - `/jobs` never starts one; the model does, with the `job` command";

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

    fn usage(&self) -> &str {
        USAGE
    }

    fn details(&self) -> &str {
        DETAILS
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("list", "List this session's background jobs")
                .with_usage("[--only agents|commands]")
                .with_details(
                    "Lists commands and agents together, or one kind with `--only`. With no \
                     arguments, `/jobs` does the same.",
                ),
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
        let redact = |text: &str| session.redact_text(text);
        match request {
            SlashRequest::List { only } => match list_rows(&host, only, &redact).await {
                Ok(rows) if rows.is_empty() => {
                    services.done();
                    services.notice(NoticeKind::Feedback, &format!("No {}", noun(only)));
                }
                Ok(rows) => {
                    let mut out = String::from(MARKDOWN_HEADER);
                    for row in rows {
                        out.push('\n');
                        out.push_str(&row.markdown_row());
                    }
                    services.print(&out);
                }
                Err(error) => services.notice(
                    NoticeKind::Feedback,
                    &session.redact_text(&error.to_string()),
                ),
            },
            SlashRequest::Logs { id, selection } => {
                let read =
                    match agents::refuse_log(session.as_ref(), &id, "open it with /agents").await {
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
            SlashRequest::Kill { id } => {
                let stopped = match agents::stop(session.as_ref(), &id).await {
                    Ok(Some(agent)) => Ok(agent.state.to_string()),
                    Ok(None) => manager::kill(&host, &id)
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
