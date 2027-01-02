use std::fs;
use std::sync::atomic::Ordering;

use servo_agent_plugin_sdk::{
    BrowserSheets, HookOutcome, PageAnswer, PageContent, SessionId, SlashCommand as _,
    WorktreeChoice,
};

use super::super::tests::{Manager, Said, Session, tree, worktree};
use super::*;
use crate::git::testing::{commit, run as git_run};

/// A repository with four worktrees beside its main checkout: `tests` where another session
/// works, `yen` with a commit and a changed file, `spare` with nothing, and one that Servo
/// did not make.
struct Shop {
    _temp: tempfile::TempDir,
    repo: PathBuf,
    root: PathBuf,
    paths: Vec<PathBuf>,
}

fn shop() -> Shop {
    let (temp, repo, root) = tree();
    let made = ["tests", "yen", "spare"].map(|name| {
        let created = git::add(&repo, &root, Some(name), "agents").expect("a worktree");
        created.path
    });
    commit(&made[1], "yen.rs", "yen\n", "Add yen");
    fs::write(made[1].join("notes.txt"), "by hand\n").expect("a file");
    fs::write(repo.join("README"), "changed\n").expect("a file");
    let release = repo.with_file_name("release");
    let path = release.display().to_string();
    git_run(
        &repo,
        &["worktree", "add", "--quiet", "-b", "release", &path],
    );
    let mut paths = made.to_vec();
    paths.push(release);
    Shop {
        _temp: temp,
        repo,
        root,
        paths,
    }
}

impl Shop {
    fn manager(&self) -> Manager {
        Manager::new(&self.root)
            .holding("me", &self.repo, 1)
            .called("me", "Fix the discount")
            .holding("other", &self.paths[0], 4242)
            .called("other", "Test the limit")
    }

    /// `/worktree`, where the person does each of `does` and answers with `answers`.
    async fn look(
        &self,
        said: &Said,
        does: &[(&'static str, &'static str)],
        answers: Vec<PageAnswer>,
    ) {
        said.board.does.lock().unwrap().extend(does);
        said.board.answers.lock().unwrap().extend(answers);
        let session = Session::at("me", &self.repo);
        let command = worktree(&self.root);
        let run = command.run("", said, session);
        run.await.expect("the command answers");
    }
}

fn typed(text: &str) -> PageAnswer {
    PageAnswer::Typed(text.to_owned())
}

const REMOVES: PageAnswer = PageAnswer::Chosen(1);

/// The rows of the page shown last, each with its sign and the actions it has.
fn rows(said: &Said) -> Vec<String> {
    let shown = said.board.shown.lock().unwrap();
    let PageContent::Browser { browser, .. } = &shown.last().expect("a page").content else {
        panic!("not a list");
    };
    let rows = browser.rows.iter().map(|row| {
        let actions = row.actions.iter().map(|action| action.label.as_str());
        let actions: Vec<&str> = actions.collect();
        match row.kind {
            BrowserRowKind::Label => format!("# {}", row.text),
            _ => format!("{}{} [{}]", row.mark.text, row.text, actions.join(", ")),
        }
    });
    rows.collect()
}

fn sheets(said: &Said) -> BrowserSheets {
    let shown = said.board.shown.lock().unwrap();
    match &shown.last().expect("a page").content {
        PageContent::Browser { sheets, .. } => sheets.clone(),
        _ => panic!("not a list"),
    }
}

fn text(parts: &[PagePart]) -> String {
    let said = parts.iter().map(|part| match part {
        PagePart::Text { text, .. } | PagePart::Note { text } => text.clone(),
        PagePart::Heading { text, tone, .. } if *tone == Role::Alert => format!("! {text}"),
        PagePart::Heading { text, .. } => format!("# {text}"),
        PagePart::Field { name, value, .. } => format!("{name}: {value}"),
        other => format!("{other:?}"),
    });
    said.collect::<Vec<_>>().join("\n")
}

fn told(said: &Said) -> String {
    said.board.told.lock().unwrap().join("\n")
}

/// The title and the text of the question asked last.
fn asked(said: &Said) -> (String, String) {
    let asked = said.board.asked.lock().unwrap();
    let last = asked.last().expect("a question");
    (last.title.clone(), text(&last.text))
}

#[tokio::test]
async fn the_worktrees_are_grouped_by_who_is_in_them() {
    let shop = shop();
    let said = Said::new(shop.manager());
    shop.look(&said, &[], vec![]).await;
    assert_eq!(
        rows(&said),
        [
            "# You are here",
            "●main []",
            "# In use",
            "⋯tests [Go to its session]",
            "# Free",
            "release [Start a session here]",
            "spare [Start a session here, Remove]",
            "yen [Start a session here, Remove]",
        ]
    );
    assert_eq!(said.text(), "", "the page is all it shows");
}

#[tokio::test]
async fn a_worktree_says_who_is_in_it_and_what_only_it_has() {
    let shop = shop();
    let said = Said::new(shop.manager());
    shop.look(&said, &[], vec![]).await;
    let sheets = sheets(&said);
    let details = |row| text(&sheets.read(row, Sheet::Details));
    let path = |at: usize| shop.paths[at].display().to_string();
    assert_eq!(
        details(1),
        format!(
            "{}\n\nSession: Fix the discount (this one)\nCommits: this is the main checkout\n\
             Created: by you\n# Not committed\nREADME",
            shop.repo.display()
        )
    );
    assert_eq!(
        details(3),
        format!(
            "{}\n\nSession: Test the limit\nCommits: none that main does not have\n\
             Created: by Servo\n# Not committed\nNothing.",
            path(0)
        )
    );
    assert_eq!(
        details(5),
        format!(
            "{}\n\nSession: none is using it\nCommits: none that main does not have\n\
             Created: by you\n# Not committed\nNothing.",
            path(3)
        )
    );
    assert_eq!(
        details(7),
        format!(
            "{}\n\nSession: none is using it\nCommits: 1 that main does not have\n\
             Created: by Servo\n# Not committed\nnotes.txt",
            path(1)
        )
    );
    assert_eq!(details(0), "", "a heading");
    assert_eq!(details(99), "", "no row");
    assert_eq!(sheets.find("THE LIMIT"), [3], "by its session");
    assert_eq!(sheets.find("agents/"), [3, 6, 7], "by its branch");
    assert_eq!(sheets.find("nothing like it"), Vec::<usize>::new());
}

#[tokio::test]
async fn a_worktree_on_no_branch_and_one_that_is_locked_say_so() {
    let shop = shop();
    let spare = shop.paths[2].display().to_string();
    git_run(&shop.paths[1], &["switch", "--quiet", "--detach"]);
    git_run(
        &shop.repo,
        &["worktree", "lock", "--reason", "on a disk", &spare],
    );
    let said = Said::new(shop.manager());
    shop.look(&said, &[(REMOVE, "spare")], vec![]).await;
    let sheets = sheets(&said);
    let rows = rows(&said);
    let detached = rows.iter().position(|row| row.contains("no branch, at"));
    let locked = rows.iter().position(|row| row.contains("spare"));
    let details = |row: Option<usize>| text(&sheets.read(row.expect("a row"), Sheet::Details));
    assert!(details(detached).contains("Commits: 1 that main does not have"));
    assert!(details(locked).contains("Locked: on a disk"));
    assert!(
        told(&said).contains("is locked (on a disk)"),
        "{}",
        told(&said)
    );
    assert!(said.board.asked.lock().unwrap().is_empty());
}

/// A run that is not saved is in its worktree, but no session can be opened from it, and an
/// agent is not who a person wants to talk to.
#[tokio::test]
async fn only_a_session_that_can_be_opened_can_be_gone_to() {
    let shop = shop();
    let said = Said::new(
        Manager::new(&shop.root)
            .holding("me", &shop.repo, 1)
            .holding_unsaved("run", &shop.paths[2], 7),
    );
    shop.look(&said, &[(GO, "spare")], vec![]).await;
    assert!(
        rows(&said).contains(&"⋯spare []".to_owned()),
        "{:?}",
        rows(&said)
    );
    let details = text(&sheets(&said).read(3, Sheet::Details));
    assert!(details.contains("Session: session run"), "{details}");
    assert!(said.switched.lock().unwrap().is_empty());

    let held = |id: &str, agent| Holder {
        id: id.to_owned(),
        pid: 1,
        cwd: PathBuf::new(),
        title: None,
        me: false,
        agent,
        saved: true,
    };
    let tree = Tree {
        entry: git::list(&shop.repo).expect("worktrees").remove(0),
        made: false,
        here: false,
        held: vec![held("agent", true), held("person", false)],
    };
    assert_eq!(tree.to().map(|held| held.id.as_str()), Some("person"));
}

/// The worktree of an agent can be inside the one it works for.
#[tokio::test]
async fn a_session_is_in_the_nearest_worktree_only() {
    let (_temp, repo, _) = tree();
    let root = repo.join("trees");
    let inner = git::add(&repo, &root, Some("inner"), "agents").expect("a worktree");
    let manager = Manager::new(&root)
        .holding("me", &repo, 1)
        .holding("other", &inner.path, 2);
    let said = Said::new(manager);
    let session = Session::at("me", &repo);
    worktree(&root)
        .run("", &said, session)
        .await
        .expect("a page");
    let details = |row| text(&sheets(&said).read(row, Sheet::Details));
    assert!(!details(1).contains("other"), "{}", details(1));
    assert!(details(3).contains("other"), "{}", details(3));
}

#[tokio::test]
async fn enter_goes_to_the_session_or_starts_one() {
    let shop = shop();
    let said = Said::new(shop.manager());
    shop.look(&said, &[(GO, "tests")], vec![]).await;
    assert_eq!(*said.switched.lock().unwrap(), [SessionId::new("other")]);
    assert!(said.manager.created.lock().unwrap().is_empty());

    let said = Said::new(shop.manager());
    shop.look(&said, &[(START, "yen")], vec![]).await;
    let created = said.manager.created.lock().unwrap();
    assert_eq!(created[0].cwd.as_deref(), Some(shop.paths[1].as_path()));
    assert_eq!(created[0].worktree, WorktreeChoice::Off);
    assert!(said.text().contains("Opened a new session in"));
}

#[tokio::test]
async fn a_new_worktree_is_named_on_the_page_until_the_name_can_be_used() {
    let shop = shop();
    git_run(&shop.repo, &["branch", "agents/taken"]);
    let said = Said::new(shop.manager());
    let answers = ["Not Good", "", "yen", "taken", " fix "].map(typed);
    shop.look(&said, &[(NEW, "main")], answers.to_vec()).await;

    let asked = said.board.asked.lock().unwrap();
    let errors: Vec<_> = asked.iter().map(|asked| asked.error.as_deref()).collect();
    assert_eq!(errors[0], None);
    let why = "It must start with a lowercase letter or a digit";
    assert_eq!(errors[1], Some(why));
    assert_eq!(errors[2], Some("It needs a name"));
    assert_eq!(errors[3], Some("There is already one with that name"));
    assert_eq!(errors[4], Some("There is already one with that name"));
    let field = |at: usize| asked[at].field.as_ref().map(|field| field.text.clone());
    assert!(field(0).is_some_and(|name| git::validate_name(&name).is_ok()));
    assert_eq!(
        field(1).as_deref(),
        Some("Not Good"),
        "what was typed stays"
    );
    assert_eq!(asked[0].verb.as_deref(), Some("Create"));

    let created = said.manager.created.lock().unwrap();
    assert_eq!(created.len(), 1);
    assert_eq!(
        created[0].worktree,
        WorktreeChoice::New(Some("fix".to_owned()))
    );
}

#[tokio::test]
async fn leaving_the_name_creates_nothing_and_stays_on_the_page() {
    let shop = shop();
    let said = Said::new(shop.manager());
    shop.look(&said, &[(NEW, "main"), (GO, "tests")], vec![])
        .await;
    assert!(said.manager.created.lock().unwrap().is_empty());
    assert_eq!(said.switched.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn removing_says_what_is_lost_and_takes_only_that() {
    let shop = shop();
    let said = Said::new(shop.manager());
    shop.look(&said, &[(REMOVE, "yen")], vec![REMOVES]).await;
    let (title, lost) = asked(&said);
    assert_eq!(title, "Remove agents/yen?");
    assert_eq!(
        lost,
        "! These were never committed, and are deleted\nnotes.txt\n\n\
         Its branch has 1 commit that main does not have, so the branch is kept."
    );
    assert_eq!(said.board.asked.lock().unwrap()[0].start, 0, "on Keep");
    assert!(!shop.paths[1].exists());
    assert!(told(&said).contains("Removed"), "{}", told(&said));
    assert!(!rows(&said).iter().any(|row| row.contains("yen")));
    assert_eq!(*said.manager.forced.lock().unwrap(), [true]);
    assert!(said.done.load(Ordering::SeqCst));

    let said = Said::new(shop.manager());
    shop.look(&said, &[(REMOVE, "spare")], vec![REMOVES]).await;
    assert_eq!(
        asked(&said).1,
        "Everything in it is committed.\nIts branch is deleted with it."
    );
    assert_eq!(*said.manager.forced.lock().unwrap(), [false]);
}

#[tokio::test]
async fn a_worktree_is_kept_unless_the_person_says_remove() {
    let shop = shop();
    for answers in [vec![], vec![PageAnswer::Chosen(0)]] {
        let said = Said::new(shop.manager());
        shop.look(&said, &[(REMOVE, "yen")], answers).await;
        assert!(shop.paths[1].exists());
        assert_eq!(told(&said), "");
        assert!(!said.done.load(Ordering::SeqCst));
    }
}

#[tokio::test]
async fn commits_on_no_branch_are_said_to_be_lost() {
    let shop = shop();
    git_run(&shop.paths[2], &["switch", "--quiet", "--detach"]);
    commit(&shop.paths[2], "lost.rs", "lost\n", "Lost");
    let entries = git::list(&shop.repo).expect("worktrees");
    let entry = entries.iter().find(|entry| entry.path == shop.paths[2]);
    let head = entry
        .and_then(|entry| entry.head.clone())
        .expect("a commit");
    let name: &'static str = format!("no branch, at {}", &head[..7]).leak();
    let said = Said::new(shop.manager());
    shop.look(&said, &[(REMOVE, name)], vec![]).await;
    let (title, lost) = asked(&said);
    assert_eq!(title, "Remove spare?");
    assert!(
        lost.contains("! It is on no branch, so 1 commit that main does not have is lost"),
        "{lost}"
    );
}

/// What the person agreed to was the file they saw.
#[tokio::test]
async fn work_that_came_in_while_the_question_was_up_is_kept() {
    let shop = shop();
    let said = Said::new(shop.manager());
    let file = shop.paths[1].join("more.txt");
    *said.board.meanwhile.lock().unwrap() =
        Some(Box::new(move || fs::write(file, "more\n").expect("a file")));
    shop.look(&said, &[(REMOVE, "yen")], vec![REMOVES]).await;
    assert!(shop.paths[1].join("more.txt").exists());
    assert!(
        told(&said).contains("changed after you confirmed"),
        "{}",
        told(&said)
    );
}

#[tokio::test]
async fn a_hook_can_keep_a_worktree_and_is_quoted() {
    let shop = shop();
    let said = Said::new(shop.manager());
    said.board.does.lock().unwrap().push_back((REMOVE, "spare"));
    said.board.answers.lock().unwrap().push_back(REMOVES);
    let reason = "ask the team first".to_owned();
    let session = Session::hooking("me", &shop.repo, HookOutcome::Block { reason });
    worktree(&shop.root)
        .run("", &said, session)
        .await
        .expect("a page");
    assert!(shop.paths[2].exists());
    assert!(
        told(&said).contains("ask the team first"),
        "{}",
        told(&said)
    );
}

#[tokio::test]
async fn a_worktree_that_somebody_went_into_or_removed_since_is_not_asked_about() {
    let shop = shop();
    git_run(
        &shop.repo,
        &["worktree", "remove", &shop.paths[2].display().to_string()],
    );
    let said = Said::new(shop.manager());
    let page = worktree(&shop.root);
    let services: &dyn servo_agent_plugin_sdk::FrontendServices = &said;
    let up = services
        .open_page(Page::parts("", vec![]))
        .await
        .expect("a page");
    let session = Session::at("me", &shop.repo);
    let gone = page.discard(services, &session, &shop.paths[2], &shop.repo, &*up);
    assert_eq!(
        gone.await.expect("an answer").as_deref(),
        Some("It is gone already")
    );
    let held = page.discard(services, &session, &shop.paths[0], &shop.repo, &*up);
    let why = held.await.expect("an answer").expect("a reason");
    assert!(
        why.contains("Session other (process 4242) is open"),
        "{why}"
    );
    assert!(said.board.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn automatic_worktrees_are_turned_on_and_off_on_the_page() {
    let shop = shop();
    let said = Said::new(shop.manager());
    let label = |said: &Said| {
        let shown = said.board.shown.lock().unwrap();
        let labels = shown.iter().map(|page| match &page.content {
            PageContent::Browser { browser, .. } => browser.actions[1].label.clone(),
            _ => String::new(),
        });
        labels.collect::<Vec<_>>()
    };
    shop.look(&said, &[(AUTO, "main"), (AUTO, "main")], vec![])
        .await;
    assert_eq!(
        label(&said),
        ["Automatic: off", "Automatic: on", "Automatic: off"]
    );
    let written = said.manager.written.lock().unwrap().clone();
    let auto = |value: &str| ("worktree.auto".to_owned(), value.to_owned());
    assert_eq!(written, [auto("true"), auto("false")]);
    assert!(told(&said).contains("Each new session now gets a worktree of its own"));
    assert!(told(&said).contains("New sessions stay in the folder"));

    let mut manager = shop.manager();
    manager.cannot_write = true;
    let said = Said::new(manager);
    shop.look(&said, &[(AUTO, "main")], vec![]).await;
    assert!(told(&said).contains("read only"), "{}", told(&said));
}

/// A session that has been told nothing is not among the open ones, and the page would
/// otherwise name only the other one where it says "You are here".
#[tokio::test]
async fn a_session_that_has_said_nothing_is_still_named_where_it_is() {
    let shop = shop();
    let manager = Manager::new(&shop.root)
        .holding("other", &shop.repo, 4242)
        .called("other", "Test the limit");
    let said = Said::new(manager);
    shop.look(&said, &[], vec![]).await;
    let details = text(&sheets(&said).read(1, Sheet::Details));
    assert!(
        details.contains("Session: this one\nSession: Test the limit\n"),
        "{details}"
    );
}
