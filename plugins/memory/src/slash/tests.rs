use std::sync::Mutex;

use servo_agent_sdk::testing::FakeSession;
use servo_agent_sdk::{
    CommandDoc, CreateOpts, EndReason, Error, ForkOpts, Forked, Listing, OpenPage, Opened, Page,
    PickItem, ResumeOpts, SessionSnapshot, Sessions, Switched,
};

use super::*;
use crate::page::tests::{Person, memory, note, rows, save};
use crate::store::{Key, Scope};

/// A surface whose person does what a test says on the page.
#[derive(Default)]
struct Surface {
    person: Option<Person>,
    said: Mutex<Vec<String>>,
}

struct NoSessions;

#[async_trait]
impl Sessions for NoSessions {
    async fn create(&self, _: CreateOpts) -> Result<Opened> {
        Err(Error::Invalid("none".to_owned()))
    }

    async fn resume(&self, _: ResumeOpts) -> Result<Opened> {
        Err(Error::Invalid("none".to_owned()))
    }

    async fn list(&self, _: ListFilter) -> Result<Listing> {
        Err(Error::Invalid("none".to_owned()))
    }

    fn models(&self) -> Vec<String> {
        Vec::new()
    }

    async fn close(&self, _: Arc<dyn SessionHandle>, _: EndReason) -> Result<()> {
        Ok(())
    }

    async fn fork(&self, _: ForkOpts) -> Result<Forked> {
        Err(Error::Invalid("none".to_owned()))
    }
}

#[async_trait]
impl FrontendServices for Surface {
    fn print(&self, markdown: &str) {
        self.said.lock().unwrap().push(markdown.to_owned());
    }

    async fn ask(&self, _: &str) -> Result<String> {
        Ok(String::new())
    }

    async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
        Ok(None)
    }

    async fn open_page(&self, page: Page) -> Result<Box<dyn OpenPage>> {
        let person = self.person.clone();
        let person = person.ok_or_else(|| Error::Invalid("no pages".to_owned()))?;
        self.said.lock().unwrap().extend(rows(&page));
        Ok(Box::new(person))
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        Arc::new(NoSessions)
    }

    async fn switch_to(&self, to: SwitchTo) -> Result<Switched> {
        let SwitchTo::Stored(stored) = to else {
            return Err(Error::Invalid("it opens a stored one".to_owned()));
        };
        self.said.lock().unwrap().push(format!("to {}", stored.id));
        Ok(Switched::new(stored.id.as_str().into()))
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    fn quit(&self) {}
}

async fn ran(slash: &MemorySlash, args: &str, person: Option<Person>) -> Vec<String> {
    let surface = Surface {
        person,
        said: Mutex::default(),
    };
    let session = Arc::new(FakeSession::new(|_| SessionSnapshot::default()));
    slash.run(args, &surface, session).await.unwrap();
    surface.said.into_inner().unwrap()
}

#[tokio::test]
async fn it_shows_the_page_and_opens_the_session_of_a_note() {
    let home = tempfile::tempdir().unwrap();
    let memory = memory(&home);
    let key = Key::new(Scope::Project, "port");
    save(&memory, &key, note("Staging is on port 8443", ""));
    let slash = MemorySlash::On(Arc::clone(&memory));
    let printed = ran(&slash, "", None).await;
    assert_eq!(printed, ["This project:\n- port: Staging is on port 8443"]);
    assert_eq!(ran(&slash, "", Some(Person::default())).await.len(), 2);
    let opens = Person::default().does("open", "is:port");
    assert_eq!(
        ran(&slash, "", Some(opens)).await.last().unwrap(),
        "to sess_1"
    );
    let taken = ran(&slash, "show port", None).await;
    assert_eq!(
        taken,
        ["/memory takes nothing more; press / there to search"]
    );

    let broken = home.path().join("plugins/memory/everywhere");
    std::fs::create_dir_all(&broken).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", broken.join("changes.jsonl")).unwrap();
    let said = ran(&slash, "", None).await;
    assert!(said[0].contains("could not be read"), "{said:?}");
}

#[tokio::test]
async fn it_says_why_there_is_none_in_a_project_that_was_refused() {
    let said = ran(&MemorySlash::Refused, "", None).await;
    assert!(said[0].contains("servo trust grant"), "{said:?}");
    let slash = MemorySlash::Refused;
    assert_eq!((slash.name(), slash.usage()), ("memory", ""));
    assert!(!slash.summary().is_empty() && slash.details().contains("memory.approve"));
}
