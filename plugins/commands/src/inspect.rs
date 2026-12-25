use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    FrontendServices, InspectedMessage, Inspection, NoticeKind, Page, PageRow, Result,
    SessionHandle, SlashCommand,
};

/// `/inspect`: every message of the session as the log holds it.
pub(super) struct Inspect;

#[async_trait]
impl SlashCommand for Inspect {
    fn name(&self) -> &str {
        "inspect"
    }

    fn summary(&self) -> &str {
        "Look through the session's messages and the records behind them"
    }

    fn details(&self) -> &str {
        "Opens a table of every message this session has committed.\n\n\
         - Each row has its id, author, estimated size, source record, and the commands it ran\n\
         - Opening a message shows every record about it as the log stores it, with nothing cut\n\
         - Read-only, with no arguments, and a running turn carries on"
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let inspection = session.inspect().await?;
        if inspection.messages.is_empty() {
            services.done();
            services.notice(NoticeKind::Feedback, "This session has no messages yet");
            return Ok(());
        }
        services.page(inspection_page(&inspection)).await
    }
}

/// What `/inspect` opens: a row per message, and behind each row the records about it.
fn inspection_page(inspection: &Inspection) -> Page {
    let rows: Vec<PageRow> = inspection
        .messages
        .iter()
        .map(|message| {
            let message = message.clone();
            let unread = inspection.unread.clone();
            PageRow::new([
                message.id.to_string(),
                message.role.clone(),
                format!("~{}", message.tokens),
                format!("seq {} {}", message.seq, message.kind),
                commands_cell(&message.commands),
            ])
            .with_detail_lazy(move || records_text(&message, unread.as_deref()))
        })
        .collect();
    let count = rows.len();
    // A problem with the log is on the page's edge as well as in every detail, so a
    // person who reads the table and never opens a row is still told.
    let problem = if inspection.unread.is_some() {
        " · log problem"
    } else {
        ""
    };
    let title = format!(
        "Session · {count} {}{problem}",
        if count == 1 { "message" } else { "messages" }
    );
    Page::table(
        title,
        ["Message", "Role", "Tokens", "Record", "Commands"],
        rows,
    )
}

/// What a message ran, in the width of a cell: nothing, the one command, or how many
/// and the first.
fn commands_cell(commands: &[String]) -> String {
    match commands {
        [] => "-".to_owned(),
        [only] => only.clone(),
        [first, ..] => format!("{} · {first}", commands.len()),
    }
}

/// Every record about a message, in log order, each as the line the log stores it. A
/// record the log had no line for says so where its line would be, and a log that could
/// not be read says why before any of them.
fn records_text(message: &InspectedMessage, unread: Option<&str>) -> String {
    let mut text = String::new();
    if let Some(why) = unread {
        let _ = write!(text, "Problem with the log: {why}\n\n");
    }
    let records: Vec<String> = message
        .records
        .iter()
        .map(|record| match &record.json {
            Some(json) => format!("seq {}  {}\n{json}", record.seq, record.kind),
            None => format!(
                "seq {}  {}: not in the log on disk",
                record.seq, record.kind
            ),
        })
        .collect();
    text.push_str(&records.join("\n\n"));
    text
}

#[cfg(test)]
mod tests;
