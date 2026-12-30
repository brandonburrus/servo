//! The browser that a client has for the commands of the session.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use servo_agent_sdk::protocol::connection::{
    AskForBrowser, BrowserAllowed, BrowserDone, BrowserOffered, CancelBrowser, RunBrowser,
};
use servo_agent_sdk::{BrowserAttached, BrowserSurface, Error, FrontendHost, Result};

use super::link::{Link, Unanswered};

#[async_trait]
impl BrowserSurface for Link {
    async fn run(&self, run: RunBrowser) -> Result<BrowserDone> {
        self.ask(&run).await.map_err(|unanswered| match unanswered {
            Unanswered::Left => Error::Other("the app with the browser was closed".to_owned()),
            Unanswered::Refused(error) => error,
        })
    }

    fn cancel(&self, run: u64) {
        self.tell(&CancelBrowser::new(run));
    }
}

/// What one client offered, which goes with the client.
#[derive(Default)]
pub(super) struct Offer(OnceLock<BrowserAttached>);

impl Offer {
    /// Have the session's commands use the browser of the client behind `link`.
    pub(super) fn make(&self, frontend: &FrontendHost, link: Arc<Link>) -> Result<BrowserOffered> {
        let browser = frontend
            .browser()
            .ok_or_else(|| Error::Invalid("this session takes no browser".to_owned()))?;
        if self.0.get().is_some() {
            return Ok(BrowserOffered::new(false));
        }
        let (attached, was_offered) = browser.attach(link);
        // Another offer of the same client that came first stays.
        let _ = self.0.set(attached);
        Ok(BrowserOffered::new(!was_offered))
    }

    /// Whether a run may do what it wants.
    pub(super) async fn ask(&self, asked: AskForBrowser) -> Result<BrowserAllowed> {
        let attached = self.0.get();
        let attached =
            attached.ok_or_else(|| Error::Invalid("no browser was offered".to_owned()))?;
        attached.ask(asked.run, asked.wants).await
    }
}
