use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    Browser, BrowserSheets, CommandActivity, FrontendServices, Inspection, ListFilter, ModelNames,
    NoticeKind, Page, PriceTable, Result, SessionHandle, SlashCommand,
};

mod aside;
mod beside;
mod book;
mod compaction;
mod ending;
mod figures;
mod message;
mod permissions;
mod sheets;
mod words;

pub(crate) use permissions::asks;

use book::{Book, Handoffs};

/// `/inspect`: everything the session did, and what the log holds of it.
pub(super) struct Inspect {
    /// What each model costs, as the config had it when the plugin was registered.
    pub(super) prices: PriceTable,
}

/// The page of `/inspect` for a surface that has the session's records and not the session,
/// with what answers for its rows.
#[must_use]
pub fn records(
    inspection: Inspection,
    prices: &PriceTable,
    names: ModelNames,
) -> (Browser, BrowserSheets) {
    // What the parts of the prompt are called, only the session itself knows.
    let book = Book::new(inspection, prices, None)
        .with_names(names)
        .for_app();
    (book.browser(), BrowserSheets::new(book))
}

#[async_trait]
impl SlashCommand for Inspect {
    fn name(&self) -> &str {
        "inspect"
    }

    fn summary(&self) -> &str {
        "Look through everything this session did, what it cost, and what the model was sent"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Opening Session Inspector")
    }

    fn opens(&self) -> bool {
        true
    }

    fn details(&self) -> &str {
        "Opens a page that lists every step of this session, with the details of the selected one beside it.\n\n\
         - `Tab` goes between everything, commands, problems, permissions, and cost and time\n\
         - `/` searches all of it, the output of commands included\n\
         - `Enter` opens a step on the whole page, or goes into an agent\n\
         - `m` shows what was sent to the model for a step, and `r` shows its records in the log\n\
         - `/inspect cost` opens on cost and time, and with the id of a message or of an agent's session on that one, as `/cost` does\n\
         - `/inspect <call id>` opens on the command with that id, as `/diff` does for the command that changed a file\n\
         - Read-only, and a running turn carries on"
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let inspection = session.inspect().await?;
        if inspection.messages.is_empty() {
            services.done();
            services.notice(NoticeKind::Feedback, "This session has no messages yet");
            return Ok(());
        }
        // The names of the parts of the prompt. A session that cannot say them still has the
        // text of it.
        let prompt = session.system_prompt().await.ok();
        let names = crate::names::of(services, &*session).await;
        // The log of the earlier session does not say where its work went.
        let mut near = ListFilter::all().with_limit(usize::MAX);
        near.cwd = session.cwd();
        let listed = services.sessions().list(near).await.unwrap_or_default();
        let handoffs = Handoffs::of(&session.id(), &listed.entries);
        let book = Book::new(inspection, &self.prices, prompt)
            .with_names(names)
            .with_handoffs(handoffs);
        let mut browser = book.browser();
        let id = args.trim();
        let cost = match id.split_once(' ') {
            Some(("cost", of)) => Some(of.trim()),
            _ => (id == "cost").then_some(""),
        };
        if let Some(of) = cost {
            let Some(costs) = book.opened_on_cost(of) else {
                services.done();
                services.notice(
                    NoticeKind::Feedback,
                    "This session has no message or agent with that id",
                );
                return Ok(());
            };
            browser = costs;
        } else if !id.is_empty() {
            let Some(row) = book.command_of(id) else {
                services.done();
                services.notice(
                    NoticeKind::Feedback,
                    "This session has no command with that id",
                );
                return Ok(());
            };
            browser = browser.with_start(row);
        }
        services.page(Page::browser("Inspect", browser, book)).await
    }
}

#[cfg(test)]
mod tests;
