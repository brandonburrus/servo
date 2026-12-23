//! The `/jobs` slash command.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    CommandDoc, FrontendServices, NoticeKind, Result, SessionHandle, SlashCommand,
};

use crate::command::{SlashRequest, parse_slash};
use crate::manager::{self, Host};
use crate::render::{MARKDOWN_HEADER, render_rows, status_label_with};

const SUMMARY: &str = "List this session's background jobs, read one's log, or kill one.";
const USAGE: &str = "[list | logs <id> [--tail N | --from BYTE] | kill <id>]";
const DETAILS: &str = "Lists, reads, and stops this session's background jobs.\n\n\
     - `/jobs` lists them, unverified jobs and why among them\n\
     - `/jobs logs <id>` reads a log: the last 200 lines, or `--tail N` / `--from BYTE`\n\
     - `/jobs kill <id>` stops a job\n\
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
                .with_details("With no arguments, `/jobs` does the same."),
            CommandDoc::new("logs", "Read a background job's log")
                .with_usage("<id> [--tail N | --from BYTE]")
                .with_details(
                    "Reads the job's log: the last 200 lines by default, `--tail N` lines, \
                     or from byte offset `--from BYTE`. `--tail` and `--from` cannot be used \
                     together.",
                ),
            CommandDoc::new("kill", "Stop a background job")
                .with_usage("<id>")
                .with_details("Stops the job with the given id."),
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
            SlashRequest::List => match manager::list(&host).await {
                Ok(jobs) if jobs.is_empty() => {
                    services.notice(NoticeKind::Feedback, "No background jobs")
                }
                Ok(jobs) => {
                    let rows = render_rows(&jobs, &redact);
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
                match manager::logs(&host, &id, selection, &redact).await {
                    Ok(text) => services.print(&text),
                    Err(error) => services.notice(
                        NoticeKind::Feedback,
                        &session.redact_text(&error.to_string()),
                    ),
                }
            }
            SlashRequest::Kill { id } => match manager::kill(&host, &id).await {
                Ok(record) => {
                    services.notice(NoticeKind::Feedback, &status_label_with(&record, &redact))
                }
                Err(error) => services.notice(
                    NoticeKind::Feedback,
                    &session.redact_text(&error.to_string()),
                ),
            },
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
