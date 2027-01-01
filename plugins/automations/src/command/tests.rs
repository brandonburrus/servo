use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use servo_agent_plugin_sdk::testing::FakeSession;
use servo_agent_plugin_sdk::{AutomationRun, QuestionHost, SessionId, SessionRef, Spawned};

use super::*;
use crate::desk::tests::Office;

const FILE: &str = "---\ndescription: Read the news\ncwd: ~/news\non:\n  - every: 2h\n---\nRead.\n";

/// An owner who answers each question with the same choice, or declines.
struct Owner {
    says: Option<&'static str>,
    asked: Mutex<Vec<QuestionRequest>>,
}

#[async_trait]
impl QuestionHost for Owner {
    async fn ask_question(&self, request: &QuestionRequest) -> Result<Asked> {
        self.asked.lock().expect("asked").push(request.clone());
        Ok(match self.says {
            Some(choice) => Asked::Answered(QuestionReply::AnsweredChoices {
                choices: vec![choice.to_owned()],
                context: None,
            }),
            None => Asked::Declined,
        })
    }
}

/// The session that the command runs in.
struct Hosting {
    inner: FakeSession,
    cwd: PathBuf,
    denied: Vec<PathBuf>,
    automation: bool,
}

impl SessionRef for Hosting {
    fn id(&self) -> SessionId {
        SessionId::new("mine")
    }
    fn depth(&self) -> u8 {
        self.inner.depth()
    }
    fn cwd(&self) -> Option<PathBuf> {
        Some(self.cwd.clone())
    }
    fn read_denied(&self) -> Option<Vec<PathBuf>> {
        Some(self.denied.clone())
    }
    fn automation(&self) -> Option<AutomationRun> {
        self.automation.then(|| AutomationRun::new("other"))
    }
}

#[async_trait]
impl SessionOps for Hosting {
    async fn spawn(&self, spec: servo_agent_plugin_sdk::ChildSpec) -> Result<Spawned> {
        self.inner.spawn(spec).await
    }
}

struct Desk {
    office: Office,
    owner: Arc<Owner>,
    depth: u8,
    denied: Vec<PathBuf>,
    automation: bool,
}

impl Desk {
    fn new(says: Option<&'static str>) -> Self {
        let office = Office::new();
        std::fs::write(office.host.home.join("news.md"), FILE).expect("written");
        Self {
            office,
            owner: Arc::new(Owner {
                says,
                asked: Mutex::default(),
            }),
            depth: 0,
            denied: Vec::new(),
            automation: false,
        }
    }

    fn asked(&self) -> usize {
        self.owner.asked.lock().expect("asked").len()
    }

    /// Run the command, and give its exit code with what it printed.
    async fn run(&self, line: &str) -> (i32, String) {
        let home = self.office.host.home.clone();
        let command = AutomationCommand::new(Automations {
            desk: self.office.desk.clone(),
        });
        let argv = line.split_whitespace().map(str::to_owned).collect();
        let mut invocation = Invocation::new(argv, home.clone());
        invocation.session = Some(Arc::new(Hosting {
            inner: FakeSession::new(|_| unreachable!("nothing asks for a snapshot"))
                .at_depth(self.depth),
            cwd: home,
            denied: self.denied.clone(),
            automation: self.automation,
        }));
        let (mut read, write) = tokio::io::duplex(64 * 1024);
        let (mut read_error, error) = tokio::io::duplex(64 * 1024);
        let io = CommandIo::new(write, error).with_question_host(Arc::clone(&self.owner) as _);
        let code = command.invoke(invocation, io).await.expect("it ran");
        let mut said = String::new();
        let read = tokio::io::AsyncReadExt::read_to_string(&mut read, &mut said);
        read.await.expect("its output");
        let read = tokio::io::AsyncReadExt::read_to_string(&mut read_error, &mut said);
        read.await.expect("its errors");
        (code, said)
    }
}

#[tokio::test]
async fn the_owner_can_turn_a_proposal_on() {
    let desk = Desk::new(Some(ON));
    let (code, said) = desk.run("propose news.md").await;
    assert_eq!(code, 0, "{said}");
    assert!(
        said.starts_with("The user turned news on. It runs next "),
        "{said}"
    );
    assert!(desk.office.entry().on);
    let asked = desk.owner.asked.lock().expect("asked")[0].clone();
    let asked = asked.validate().expect("a question that can be asked");
    assert_eq!(asked.choices, [ON, SAVE, NO]);
    assert_eq!(
        asked.page.expect("a page").path,
        ["Proposed automation", "news"]
    );

    let (code, said) = desk.run("ls").await;
    assert_eq!(code, 0);
    assert!(said.contains("news  on"), "{said}");
    let (code, said) = desk.run("show news --json").await;
    assert_eq!(code, 0);
    assert!(said.contains("\"task\": \"Read.\""), "{said}");
}

#[tokio::test]
async fn the_owner_can_save_it_for_later_or_say_no() {
    let desk = Desk::new(Some(SAVE));
    let (code, said) = desk.run("propose news.md").await;
    assert_eq!(code, 0);
    // They have just seen all of it, and are not to be shown the same page again.
    assert!(said.contains("do not ask them again"), "{said}");
    assert!(desk.office.desk.store.file("news").exists());
    for says in [Some(NO), None] {
        let desk = Desk::new(says);
        let (code, said) = desk.run("propose news.md").await;
        assert_eq!(code, 1);
        assert!(said.contains("the user said no"), "{said}");
        assert!(!desk.office.desk.store.file("news").exists());
    }
}

#[tokio::test]
async fn an_agent_and_a_run_of_an_automation_cannot_propose() {
    let mut desk = Desk::new(Some(ON));
    desk.depth = 1;
    let (code, said) = desk.run("propose news.md").await;
    assert_eq!(
        (code, said.contains("an agent cannot")),
        (2, true),
        "{said}"
    );
    desk.depth = 0;
    desk.automation = true;
    let (code, said) = desk.run("propose news.md").await;
    assert_eq!((code, said.contains("a run of an")), (2, true), "{said}");
    assert_eq!(desk.asked(), 0);
}

#[tokio::test]
async fn a_file_that_cannot_be_proposed_is_refused_without_asking() {
    let mut desk = Desk::new(Some(ON));
    let home = desk.office.host.home.clone();
    std::fs::write(home.join("news.txt"), FILE).expect("written");
    std::fs::write(home.join("Upper.md"), FILE).expect("written");
    std::fs::write(home.join("bytes.md"), [0xff, 0xfe]).expect("written");
    std::fs::write(home.join("plain.md"), "hello").expect("written");
    let closed = home.join("closed");
    std::fs::create_dir(&closed).expect("a folder");
    std::fs::write(closed.join("keys.md"), "secret").expect("written");
    desk.denied = vec![std::fs::canonicalize(&closed).expect("a path")];
    #[cfg(unix)]
    std::os::unix::fs::symlink(home.join("news.md"), home.join("link.md")).expect("a link");
    let refused = [
        ("news.txt", "must end in .md"),
        ("Upper.md", "lowercase"),
        ("gone.md", "could not be read"),
        ("bytes.md", "is not text"),
        ("plain.md", "must begin with"),
        ("closed/keys.md", "is closed to this session"),
        #[cfg(unix)]
        ("link.md", "is a link"),
    ];
    for (file, why) in refused {
        let (code, said) = desk.run(&format!("propose {file}")).await;
        assert_eq!(code, 2, "{file}: {said}");
        assert!(said.contains(why), "{file}: {said}");
        assert!(!said.contains("secret"), "{said}");
    }
    assert_eq!(desk.asked(), 0);
}

/// The folders of the sessions are closed, and among them is where a model is told to write.
#[tokio::test]
async fn a_file_in_the_sessions_own_temporary_folder_can_be_proposed() {
    let mut desk = Desk::new(Some(ON));
    let automations = Automations {
        desk: desk.office.desk.clone(),
    };
    let own = automations.scratch(&SessionId::new("mine"));
    let other = automations.scratch(&SessionId::new("other"));
    for folder in [&own, &other] {
        std::fs::create_dir_all(folder).expect("a folder");
        std::fs::write(folder.join("news.md"), FILE).expect("written");
    }
    let sessions = other.ancestors().nth(2).expect("the sessions");
    desk.denied = vec![std::fs::canonicalize(sessions).expect("a path")];
    let propose = |folder: &std::path::Path| format!("propose {}/news.md", folder.display());
    let (code, said) = desk.run(&propose(&other)).await;
    assert_eq!((code, desk.asked()), (2, 0), "{said}");
    let (code, said) = desk.run(&propose(&own)).await;
    assert_eq!((code, desk.asked()), (0, 1), "{said}");
    // What is closed in it stays so.
    desk.denied
        .push(std::fs::canonicalize(&own).expect("a path").join("news.md"));
    let (code, said) = desk.run(&propose(&own)).await;
    assert_eq!((code, desk.asked()), (2, 1), "{said}");
}

#[tokio::test]
async fn what_only_the_owner_can_do_is_refused() {
    let desk = Desk::new(Some(ON));
    for line in [
        "disable news",
        "enable",
        "",
        "ls --all",
        "propose",
        "show other",
        "show ../x",
    ] {
        let (code, said) = desk.run(line).await;
        assert_eq!(code, 2, "{line}: {said}");
    }
    let (_, said) = desk.run("disable news").await;
    assert!(said.contains("only the user can"), "{said}");
}

#[tokio::test]
async fn it_only_acts_through_the_owner() {
    let command = AutomationCommand::new(Automations {
        desk: Office::new().desk,
    });
    assert!(command.honors_read_only());
    assert_eq!(command.effect(&[]).await, CommandEffect::Session);
    let help = command.spec();
    for name in ["propose", "ls", "show"] {
        let line = [name.to_owned(), "--help".to_owned()];
        assert!(help.subcommand_help(&line).is_some(), "{name}");
    }
}

#[tokio::test]
async fn the_owner_is_asked_to_turn_on_what_is_saved() {
    let desk = Desk::new(Some(TURN_ON));
    let (code, said) = desk.run("enable news").await;
    assert_eq!(code, 2, "{said}");
    assert_eq!(desk.asked(), 0);
    let file = desk.office.desk.store.file("news");
    std::fs::create_dir_all(file.parent().expect("a folder")).expect("made");
    std::fs::write(&file, FILE).expect("written");
    let (code, said) = desk.run("enable news").await;
    assert_eq!(code, 0, "{said}");
    assert!(said.starts_with("The user turned news on."), "{said}");
    assert!(desk.office.entry().on);
    let asked = desk.owner.asked.lock().expect("asked")[0].clone();
    let asked = asked.validate().expect("a question that can be asked");
    assert_eq!(asked.choices, [TURN_ON, NO]);
    assert_eq!(
        asked.page.expect("a page").path,
        ["Turn on automation", "news"]
    );

    let (code, said) = desk.run("enable news").await;
    assert_eq!((code, said.contains("is on already")), (2, true), "{said}");
    assert_eq!(desk.asked(), 1);
}

const CHECKED: &str = "---\ndescription: Tell me when a price falls\ncwd: ~/news\non:\n  - check: \
     prices.py\n    every: 15m\n---\nCompare it.\n";
const SCRIPT: &str = "#!/usr/bin/env python3\nprint()\n";

#[tokio::test]
async fn a_script_is_proposed_with_the_file_that_names_it() {
    let desk = Desk::new(Some(ON));
    let home = desk.office.host.home.clone();
    std::fs::write(home.join("news.md"), CHECKED).expect("written");
    let refused = |why: &'static str| {
        let desk = &desk;
        async move {
            let (code, said) = desk.run("propose news.md").await;
            assert_eq!((code, desk.asked()), (2, 0), "{said}");
            assert!(said.contains(why), "{said}");
        }
    };
    refused("prices.py could not be read").await;
    std::fs::write(home.join("prices.py"), "print()\n").expect("written");
    refused("must start with a line such as").await;
    std::fs::write(home.join("prices.py"), "#!/bin/sh\n").expect("written");
    refused("/bin/sh is not Python or Node").await;
    std::fs::write(home.join("prices.py"), "#".repeat(FILE_MAX + 1)).expect("written");
    refused("larger than 64 KiB").await;
    #[cfg(unix)]
    {
        std::fs::remove_file(home.join("prices.py")).expect("removed");
        std::fs::write(home.join("other.py"), SCRIPT).expect("written");
        std::os::unix::fs::symlink("other.py", home.join("prices.py")).expect("a link");
        refused("is a link").await;
        std::fs::remove_file(home.join("prices.py")).expect("removed");
    }
    std::fs::write(home.join("prices.py"), SCRIPT).expect("written");
    // The model could write what nothing holds.
    let loose = crate::desk::tests::python().with_confined(false);
    *desk.office.host.runner.lock().expect("runner") = Some(loose);
    refused("no sandbox would hold prices.py").await;
    *desk.office.host.runner.lock().expect("runner") = None;

    let (code, said) = desk.run("propose news.md").await;
    assert_eq!(code, 0, "{said}");
    let when = "It runs when prices.py finds something new.";
    assert!(said.ends_with(&format!("{when}\n")), "{said}");
    let saved = desk.office.desk.store.script("prices.py");
    assert_eq!(std::fs::read_to_string(saved).expect("saved"), SCRIPT);
    let approved = desk.office.entry().approved.expect("approved");
    assert_eq!(approved.scripts["prices.py"].text, SCRIPT);
    let (_, said) = desk.run("show news").await;
    assert!(said.contains("Script: prices.py\n  #!/usr/bin"), "{said}");
}

#[tokio::test]
async fn it_stays_off_when_the_owner_says_no_or_cannot_be_asked() {
    for (says, depth, automation, code) in [
        (Some(NO), 0, false, 1),
        (None, 0, false, 1),
        (Some(TURN_ON), 1, false, 2),
        (Some(TURN_ON), 0, true, 2),
    ] {
        let mut desk = Desk::new(says);
        (desk.depth, desk.automation) = (depth, automation);
        let file = desk.office.desk.store.file("news");
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("made");
        std::fs::write(&file, FILE).expect("written");
        let (got, said) = desk.run("enable news").await;
        assert_eq!(got, code, "{said}");
        let state = desk.office.state();
        assert!(!state.automations.get("news").is_some_and(|entry| entry.on));
    }
}
