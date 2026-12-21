//! The `/jobs` slash command.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{FrontendServices, Result, SessionHandle, SlashCommand};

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
}
