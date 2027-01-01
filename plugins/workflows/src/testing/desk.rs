//! A surface with a person at it, for what slash commands show and ask.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::{PickItem, SessionId};
use servo_agent_plugin_sdk::{
    CommandDoc, Error, FilledInputs, FrontendServices, InputForm, OpenPage, Page, PageAct,
    PageAnswer, PageQuestion, Result, Sessions, SwitchTo, Switched,
};
use tokio::sync::mpsc;

/// What the person saw, and what they do.
#[derive(Default)]
pub(crate) struct Seen {
    pub(crate) printed: Mutex<Vec<String>>,
    /// What went into the prompt.
    pub(crate) filled: Mutex<Vec<String>>,
    pub(crate) pages: Mutex<Vec<Page>>,
    pub(crate) questions: Mutex<Vec<PageQuestion>>,
    pub(crate) said: Mutex<Vec<String>>,
    pub(crate) agents: Mutex<Vec<SessionId>>,
    pub(crate) forms: Mutex<Vec<InputForm>>,
    /// How they answer each question on a page.
    pub(crate) answer: Mutex<Option<PageAnswer>>,
    /// How they fill in each form. Without one the surface has no forms.
    pub(crate) fills: Mutex<VecDeque<FilledInputs>>,
}

/// The surface.
pub(crate) struct Desk {
    pub(crate) seen: Arc<Seen>,
    /// What the person does on a page. Without this the surface has no pages.
    acts: Mutex<Option<mpsc::UnboundedReceiver<PageAct>>>,
}

impl Desk {
    /// One that shows text and nothing else.
    pub(crate) fn plain() -> Self {
        Self {
            seen: Arc::default(),
            acts: Mutex::default(),
        }
    }

    /// One with pages, whose person does what is sent and closes the page after that.
    pub(crate) fn new() -> (Self, mpsc::UnboundedSender<PageAct>) {
        let (acts, heard) = mpsc::unbounded_channel();
        let desk = Self {
            seen: Arc::default(),
            acts: Mutex::new(Some(heard)),
        };
        (desk, acts)
    }
}

#[async_trait]
impl FrontendServices for Desk {
    fn print(&self, markdown: &str) {
        let mut printed = self.seen.printed.lock().expect("a lock");
        printed.push(markdown.to_owned());
    }

    fn fill_prompt(&self, text: &str) -> Result<()> {
        let mut filled = self.seen.filled.lock().expect("a lock");
        filled.push(text.to_owned());
        Ok(())
    }

    async fn ask(&self, _question: &str) -> Result<String> {
        Err(Error::Invalid("nobody answers".to_owned()))
    }

    async fn pick(&self, _title: &str, _items: Vec<PickItem>) -> Result<Option<usize>> {
        Ok(None)
    }

    async fn fill_in(&self, form: InputForm) -> Result<FilledInputs> {
        self.seen.forms.lock().expect("a lock").push(form);
        let filled = self.seen.fills.lock().expect("a lock").pop_front();
        filled.ok_or_else(|| Error::Invalid("this surface cannot show a form".to_owned()))
    }

    async fn page(&self, page: Page) -> Result<()> {
        self.seen.pages.lock().expect("a lock").push(page);
        Ok(())
    }

    async fn show_agent(&self, agent: &SessionId) -> Result<()> {
        self.seen.agents.lock().expect("a lock").push(agent.clone());
        Ok(())
    }

    async fn open_page(&self, page: Page) -> Result<Box<dyn OpenPage>> {
        let acts = self.acts.lock().expect("a lock").take();
        let acts = acts.ok_or_else(|| Error::Invalid("no pages here".to_owned()))?;
        self.seen.pages.lock().expect("a lock").push(page);
        Ok(Box::new(Up {
            seen: Arc::clone(&self.seen),
            acts: tokio::sync::Mutex::new(acts),
        }))
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        panic!("no command here opens a session")
    }

    async fn switch_to(&self, _to: SwitchTo) -> Result<Switched> {
        Err(Error::Invalid("there is one session".to_owned()))
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    fn quit(&self) {}
}

struct Up {
    seen: Arc<Seen>,
    acts: tokio::sync::Mutex<mpsc::UnboundedReceiver<PageAct>>,
}

#[async_trait]
impl OpenPage for Up {
    async fn next(&self) -> Option<PageAct> {
        self.acts.lock().await.recv().await
    }

    async fn ask(&self, question: PageQuestion) -> Option<PageAnswer> {
        self.seen.questions.lock().expect("a lock").push(question);
        self.seen.answer.lock().expect("a lock").clone()
    }

    fn show(&self, page: Page) {
        self.seen.pages.lock().expect("a lock").push(page);
    }

    fn say(&self, text: &str) {
        self.seen.said.lock().expect("a lock").push(text.to_owned());
    }
}
