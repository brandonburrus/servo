use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use servo_agent_plugin_sdk::{PickItem, Sessions, SwitchTo, Switched};

use super::*;
use crate::account::tests::{Safe, account};
use crate::api::tests::Server;
use crate::asker::Asker;
use crate::gh::Gh;
use crate::repository::Finder;
use crate::signing::tests::{Up, github, shop};

/// A terminal that opens `page` and keeps what is said.
struct Screen {
    page: Arc<Up>,
    said: Mutex<Vec<String>>,
}

impl Screen {
    fn taking(rows: &[&'static str]) -> Self {
        Self {
            page: Up::taking(rows),
            said: Mutex::default(),
        }
    }

    fn said(&self) -> Vec<String> {
        self.said.lock().unwrap().clone()
    }
}

struct Shared(Arc<Up>);

#[async_trait]
impl OpenPage for Shared {
    async fn next(&self) -> Option<servo_agent_plugin_sdk::PageAct> {
        None
    }

    async fn ask(
        &self,
        question: servo_agent_plugin_sdk::PageQuestion,
    ) -> Option<servo_agent_plugin_sdk::PageAnswer> {
        self.0.ask(question).await
    }

    fn show(&self, _: Page) {}

    fn say(&self, _: &str) {}
}

#[async_trait]
impl FrontendServices for Screen {
    fn print(&self, markdown: &str) {
        self.said.lock().unwrap().push(markdown.to_owned());
    }

    fn notice(&self, _: NoticeKind, message: &str) {
        self.print(message);
    }

    async fn ask(&self, _: &str) -> Result<String> {
        unreachable!("it asks on a page")
    }

    async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
        unreachable!("it asks on a page")
    }

    async fn open_page(&self, _: Page) -> Result<Box<dyn OpenPage>> {
        Ok(Box::new(Shared(Arc::clone(&self.page))))
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        unreachable!("nothing asks for the sessions")
    }

    async fn switch_to(&self, _: SwitchTo) -> Result<Switched> {
        unreachable!("nothing opens a session")
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    fn quit(&self) {}
}

/// `/github` in the project `you/shop`.
fn command(safe: &Arc<Safe>, server: &Server, home: &Path) -> GitHubSlash {
    let account = account(safe, server, home);
    let finder = Arc::new(Finder::new(home, Some(shop())));
    let asker = Asker::new(Gh::at(home.join("no-gh")), Some(account.clone()));
    GitHubSlash {
        reader: Some(Arc::new(Reader::new(finder, asker, home))),
        folder: home.to_owned(),
        account,
    }
}

#[tokio::test]
async fn whoever_signs_in_and_out_reads_what_happened() {
    let home = tempfile::tempdir().expect("a folder");
    let server = github(0, Arc::new(AtomicBool::new(true))).await;
    let safe = Arc::default();
    let slash = command(&safe, &server, home.path());

    let screen = Screen::taking(&["Sign in with a code"]);
    slash.page(&screen).await.expect("it signs in");
    assert_eq!(screen.said(), ["Signed in to GitHub as @you"]);
    assert!(screen.page.read()[0].contains("Signed in as   nobody"));

    let screen = Screen::taking(&["Sign out", "Stay signed in", "Sign out", "Sign out"]);
    slash.page(&screen).await.expect("it signs out");
    let asked = screen.page.read();
    assert!(
        asked[0].contains("you/shop  ✓ can read, push and merge"),
        "{asked:?}"
    );
    assert!(asked[1].starts_with("Sign out of GitHub?"), "{asked:?}");
    assert_eq!(asked.len(), 4, "the page is back after a no: {asked:?}");
    assert_eq!(
        screen.said(),
        [
            "Signed out of GitHub\nTo take the permission back on GitHub too: \
          https://github.com/settings/apps/authorizations"
        ]
    );
    let screen = Screen::taking(&[]);
    slash.sign_out(&screen).await.expect("there is nothing");
    let none = "Servo has no sign-in to GitHub on this computer";
    assert_eq!(screen.said(), [none]);
}

#[tokio::test]
async fn whoever_closes_it_changes_nothing() {
    let home = tempfile::tempdir().expect("a folder");
    let server = github(0, Arc::default()).await;
    let slash = command(&Arc::default(), &server, home.path());
    for rows in [&["Close"][..], &["Sign in with a code", "Cancel"][..]] {
        let screen = Screen::taking(rows);
        slash.page(&screen).await.expect("it is closed");
        assert!(screen.said().is_empty());
    }
}

#[tokio::test]
async fn it_works_without_a_project() {
    let home = tempfile::tempdir().expect("a folder");
    let server = github(0, Arc::default()).await;
    let mut slash = command(&Arc::default(), &server, home.path());
    slash.reader = None;
    let screen = Screen::taking(&["Sign in with a code"]);
    slash.page(&screen).await.expect("it signs in");
    assert_eq!(screen.said(), ["Signed in to GitHub as @you"]);
}
