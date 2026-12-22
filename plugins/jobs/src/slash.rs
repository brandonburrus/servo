//! The `/jobs` slash command.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{CommandDoc, FrontendServices, Result, SessionHandle, SlashCommand};

use crate::command::{SlashRequest, parse_slash};
use crate::manager::{self, Host};
use crate::render::{MARKDOWN_HEADER, render_rows, status_label_with};

const SUMMARY: &str = "List this session's background jobs, read one's log, or kill one.";
const USAGE: &str = "[list | logs <id> [--tail N | --from BYTE] | kill <id>]";
const DETAILS: &str = "With no arguments, `/jobs` lists the session's background jobs, including \
     unverified jobs and why they are unverified. Use `/jobs logs <id>` to read a job's log \
     (the last 200 lines by default, or `--tail N` / `--from BYTE`), and `/jobs kill <id>` to \
     stop a job. `/jobs` never starts a job; the model starts jobs with the `job` command.";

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
                services.print(&session.redact_text(&problem));
                return Ok(());
            }
        };
        let host = Host::for_session(session.as_ref());
        let redact = |text: &str| session.redact_text(text);
        match request {
            SlashRequest::List => match manager::list(&host).await {
                Ok(jobs) if jobs.is_empty() => services.print("No background jobs"),
                Ok(jobs) => {
                    let rows = render_rows(&jobs, &redact);
                    let mut out = String::from(MARKDOWN_HEADER);
                    for row in rows {
                        out.push('\n');
                        out.push_str(&row.markdown_row());
                    }
                    services.print(&out);
                }
                Err(error) => services.print(&session.redact_text(&error.to_string())),
            },
            SlashRequest::Logs { id, selection } => {
                match manager::logs(&host, &id, selection, &redact).await {
                    Ok(text) => services.print(&text),
                    Err(error) => services.print(&session.redact_text(&error.to_string())),
                }
            }
            SlashRequest::Kill { id } => match manager::kill(&host, &id).await {
                Ok(record) => services.print(&status_label_with(&record, &redact)),
                Err(error) => services.print(&session.redact_text(&error.to_string())),
            },
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slash_metadata_names_only_the_safe_spellings() {
        let slash = JobsSlash;
        assert_eq!(slash.name(), "jobs");
        assert!(slash.aliases().is_empty());
        assert!(slash.details().contains("never starts"));
        assert!(slash.usage().contains("logs <id>"));
    }

    #[test]
    fn slash_subcommands_are_the_forms_it_takes() {
        let taken: Vec<String> = JobsSlash
            .subcommands()
            .iter()
            .map(|doc| doc.spelled())
            .collect();
        assert_eq!(
            taken,
            ["/list", "/logs <id> [--tail N | --from BYTE]", "/kill <id>"]
        );
    }
}
