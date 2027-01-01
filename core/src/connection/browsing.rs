//! The browser that a client has for the commands of the session.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::connection::{
    AskForBrowser, BrowserAllowed, BrowserDone, CancelBrowser, OfferBrowser, RunBrowser,
};
use servo_agent_plugin_sdk::{
    BrowserAttached, BrowserSurface, EmptyResult, Error, FrontendHost, Result,
};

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
pub(super) struct Offer(Mutex<Option<BrowserAttached>>);

impl Offer {
    /// Have the session's commands use the browser of the client behind `link`, or no longer.
    pub(super) fn make(
        &self,
        offer: &OfferBrowser,
        frontend: &FrontendHost,
        link: Arc<Link>,
    ) -> Result<EmptyResult> {
        let browser = frontend
            .browser()
            .ok_or_else(|| Error::Invalid("this session takes no browser".to_owned()))?;
        // Another offer of the same client that came first stays.
        let mut held = self.held();
        if offer.is_withdrawn {
            *held = None;
        } else {
            held.get_or_insert_with(|| browser.attach(link));
        }
        Ok(EmptyResult::default())
    }

    /// Whether a run may do what it wants.
    pub(super) async fn ask(&self, asked: AskForBrowser) -> Result<BrowserAllowed> {
        let answer = self
            .held()
            .as_ref()
            .map(|it| it.ask(asked.run, asked.wants));
        answer
            .ok_or_else(|| Error::Invalid("no browser was offered".to_owned()))?
            .await
    }

    fn held(&self) -> MutexGuard<'_, Option<BrowserAttached>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
