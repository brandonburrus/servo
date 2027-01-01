//! What `/fork` asks when files changed since the turn that the fork ends on: which of them
//! the copy starts with.

use std::sync::Arc;

use servo_agent_plugin_sdk::{
    Browser, BrowserCell, BrowserRow, BrowserSource, BrowserView, Error, ForkFiles, ForkStart,
    FrontendServices, Page, PageAction, PageKey, PagePart, Result, Sheet,
};

use super::files::{self, counted};

/// What the action of the page is called.
const FORK: &str = "fork";

/// The versions of the files there are to choose from, and what became of them since.
struct Versions {
    start: ForkStart,
    listed: Vec<ForkFiles>,
}

/// Ask which files the fork gets. `None` when the person backs out.
pub(super) async fn choose(
    start: ForkStart,
    services: &dyn FrontendServices,
) -> Result<Option<ForkFiles>> {
    let versions = Arc::new(Versions::of(start));
    let page = services.open_page(versions.page()).await.map_err(|error| {
        Error::Invalid(format!(
            "files changed since turn {}; say which ones the copy gets with --files turn or --files now ({})",
            versions.start.turn,
            error.message()
        ))
    })?;
    while let Some(act) = page.next().await {
        if act.action == FORK
            && let Some(files) = act.row().and_then(ForkFiles::parse)
        {
            return Ok(Some(files));
        }
    }
    Ok(None)
}

impl Versions {
    fn of(start: ForkStart) -> Self {
        let listed = match start.unknown {
            Some(_) => vec![ForkFiles::Now],
            None => vec![ForkFiles::Turn, ForkFiles::Now],
        };
        Self { start, listed }
    }

    fn name(&self, files: ForkFiles) -> String {
        match files {
            ForkFiles::Turn => format!("Files as of turn {}", self.start.turn),
            _ => "Files as they are now".to_owned(),
        }
    }

    fn page(self: &Arc<Self>) -> Page {
        let rows = self.listed.iter().map(|files| {
            BrowserRow::new(self.name(*files), BrowserCell::default(), vec![0])
                .with_id(files.as_str().to_owned())
        });
        let views = vec![BrowserView::new("Files", Vec::new())];
        let browser = Browser::new(views, Vec::new(), rows.collect());
        let fork = PageAction::new(FORK, Some(PageKey::Enter), "Fork");
        let title = format!("Fork from turn {}", self.start.turn);
        Page::browser(title, browser.with_actions(vec![fork]), Self::shared(self))
    }

    fn shared(this: &Arc<Self>) -> Shared {
        Shared(Arc::clone(this))
    }

    fn details(&self, files: ForkFiles) -> Vec<PagePart> {
        let ForkStart {
            turn,
            changed,
            unknown,
            ..
        } = &self.start;
        if let Some(why) = unknown {
            return vec![PagePart::text(format!(
                "The files as of turn {turn} are not known: {why}. The copy starts with your files as they are now, uncommitted changes included."
            ))];
        }
        let what = match files {
            ForkFiles::Turn => format!(
                "The copy starts with your files as they were when turn {turn} ended. This is what the conversation remembers."
            ),
            _ => "The copy starts with your files as they are, uncommitted changes included. The model may remember older versions of the files below.".to_owned(),
        };
        let mut parts = vec![
            PagePart::text(what),
            PagePart::heading_of(
                format!("{} changed since turn {turn}", counted(changed.len())),
                files::sum(changed),
            ),
        ];
        parts.extend(files::listed(changed, &[]));
        parts
    }
}

/// The page can outlive the call that shows it.
struct Shared(Arc<Versions>);

impl BrowserSource for Shared {
    fn read(&self, row: usize, _sheet: Sheet) -> Vec<PagePart> {
        let files = self.0.listed.get(row);
        files.map_or_else(Vec::new, |files| self.0.details(*files))
    }

    /// The rows whose name or changed files say `text`.
    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let changed = files::say(&self.0.start.changed, &text);
        let listed = self.0.listed.iter().enumerate();
        listed
            .filter(|(_, files)| changed || self.0.name(**files).to_lowercase().contains(&text))
            .map(|(row, _)| row)
            .collect()
    }
}
