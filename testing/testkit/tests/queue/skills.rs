//! The skills a person named in a message, loaded when its turn starts.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, CreateOpts, Error, EventPayload, FrontendServices, Input, QueueId,
    RegisteredHook, Result, SessionHandle, SlashCommand, SlashCommandEntry, SlashCommandOptions,
    TurnReason, UserMessageAnswer, UserMessageHook, UserMessageInput,
};
use tokio::sync::Notify;

use super::names::{Workspace, block, warnings};
use super::{Disk, Opened, held, messages, picture, says};

/// What a skill does when it is loaded.
#[derive(Clone)]
pub(super) enum Does {
    Loads,
    LoadsTwice,
    Fails,
    Panics,
    SaysNothing,
    /// Answers nothing until it is told to.
    Waits(Arc<Notify>, Arc<Notify>),
    Asks,
    /// Sends a message to the session it is loaded for, and waits for it.
    Sends,
    Opens,
}

struct Skill {
    name: &'static str,
    does: Does,
    loaded: Arc<AtomicU32>,
}

#[async_trait]
impl SlashCommand for Skill {
    fn name(&self) -> &str {
        self.name
    }

    fn aliases(&self) -> Vec<&str> {
        match self.name {
            "review" => vec!["rv"],
            _ => Vec::new(),
        }
    }

    fn summary(&self) -> &str {
        "Does one thing well"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        assert_eq!(args, "", "the message is the argument of all its skills");
        self.loaded.fetch_add(1, Ordering::SeqCst);
        services.print("loading");
        match &self.does {
            Does::Loads => {}
            Does::LoadsTwice => services.submit(format!("<{} again>", self.name))?,
            Does::Fails => return Err(Error::Invalid("the file is gone".to_owned())),
            Does::Panics => panic!("the file bit"),
            Does::SaysNothing => return Ok(()),
            Does::Waits(reached, goes_on) => {
                reached.notify_one();
                goes_on.notified().await;
            }
            Does::Asks => drop(services.ask("which one?").await?),
            Does::Sends => drop(session.send("again".into()).await?),
            Does::Opens => drop(services.sessions().create(CreateOpts::none()).await?),
        }
        services.submit(format!("<{}>", self.name))
    }
}

/// `disk` with the skills `named`, and a command that is none.
pub(super) fn with(disk: Disk, named: &[(&'static str, Does)]) -> (Disk, Arc<AtomicU32>) {
    let loaded = Arc::new(AtomicU32::new(0));
    let skills = named.iter().map(|(name, does)| {
        let skill = Skill {
            name,
            does: does.clone(),
            loaded: Arc::clone(&loaded),
        };
        let options = SlashCommandOptions::default().with_kind("Skill");
        Arc::new(SlashCommandEntry::new(Arc::new(skill), options))
    });
    let command = Skill {
        name: "model",
        does: Does::Loads,
        loaded: Arc::clone(&loaded),
    };
    let mut commands: Vec<_> = skills.collect();
    commands.push(Arc::new(SlashCommandEntry::ordinary(Arc::new(command))));
    (Disk { commands, ..disk }, loaded)
}

/// A message in which every word that begins with `/` or `@` was typed.
pub(super) fn naming(text: &str) -> Input {
    let begins = |(at, _): &(usize, char)| *at == 0 || text[..*at].ends_with(' ');
    let found = text
        .char_indices()
        .filter(|(_, ch)| matches!(ch, '/' | '@'));
    let names = found.filter(begins).map(|(at, _)| {
        let word = text[at..].split(' ').next().unwrap_or_default();
        at..at + word.len()
    });
    Input::new(text).with_expand(names.collect())
}

#[tokio::test]
async fn a_message_carries_the_skills_it_names_before_its_words() {
    let workspace = Workspace::new();
    let named = [("review", Does::Loads), ("audit", Does::LoadsTwice)];
    let (disk, loaded) = with(workspace.disk(), &named);
    let open = disk.open(Vec::new(), [says("done")]);
    let line = " do a /REVIEW and an /audit or /rv of @a.txt ";
    open.send(naming(line)).await;
    open.idle().await;
    let log = open.stop().await;
    let read = format!(
        "- read: <review>\n\n<audit again>\n\n<audit>\n\nARGUMENTS: {}{}",
        line.trim(),
        block("a.txt", "alpha")
    );
    assert_eq!(messages(&log), [read]);
    assert_eq!(warnings(&log), []);
    assert_eq!(loaded.load(Ordering::SeqCst), 2, "each once");
}

#[tokio::test]
async fn a_file_goes_along_with_the_skills_and_names_beside_it() {
    let workspace = Workspace::new();
    let (disk, _) = with(workspace.disk(), &[("review", Does::Loads)]);
    let open = disk.open(Vec::new(), [says("done")]);
    let line = "/review this and @a.txt";
    open.send(naming(line).with_attachments(vec![picture()]))
        .await;
    open.idle().await;
    let log = open.stop().await;
    let read = format!(
        "- read: <review>\n\nARGUMENTS: {line}{} +shot.png",
        block("a.txt", "alpha")
    );
    assert_eq!(messages(&log), [read]);
    assert_eq!(warnings(&log), []);
}

/// A program that sends text, and a paste, name nothing whatever they look like.
#[tokio::test]
async fn a_message_that_marks_no_skill_loads_none() {
    let (disk, loaded) = with(Disk::default(), &[("review", Does::Loads)]);
    let open = disk.open(Vec::new(), [says("done")]);
    open.send("do a /review").await;
    open.idle().await;
    assert_eq!(messages(&open.stop().await), ["- read: do a /review"]);
    assert_eq!(loaded.load(Ordering::SeqCst), 0);
}

/// Said to whoever sends it, who has it still.
#[tokio::test]
async fn a_name_that_is_no_skill_refuses_the_message() {
    let (disk, _) = with(Disk::default(), &[("review", Does::Loads)]);
    let open = disk.open(Vec::new(), [says("done")]);
    for (line, name) in [
        ("do a /revue", "/revue"),
        ("pick a /model", "/model"),
        ("in /etc/hosts", "/etc/hosts"),
    ] {
        let sent = open.session.send(naming(line)).await.map(drop);
        let steered = open.session.steer(naming(line)).await.map(drop);
        for refused in [sent, steered] {
            let refused = refused.expect_err("it is refused");
            assert_eq!(refused, Error::Invalid(format!("there is no {name} skill")));
        }
    }
    assert!(!open.session.activity().busy, "nothing is left to wait for");
    assert!(messages(&open.stop().await).is_empty());
}

#[tokio::test]
async fn a_message_that_waits_loads_its_skills_when_its_turn_starts() {
    let (disk, loaded) = with(Disk::default(), &[("review", Does::Loads)]);
    let gate = Arc::new(Notify::new());
    let open = disk.open(Vec::new(), [held(&gate), says("done"), says("two")]);
    open.send("one").await;
    open.send(naming("do a /review")).await;
    assert_eq!(open.lists().await.0, ["queue_1: do a /review"]);
    assert_eq!(loaded.load(Ordering::SeqCst), 0);
    gate.notify_one();
    open.idle().await;
    assert_eq!(
        messages(&open.stop().await)[1..],
        [
            "queue_1 queued: do a /review",
            "queue_1 read: <review>\n\nARGUMENTS: do a /review"
        ]
    );
}

/// Half a prompt is not sent under a line that asked for more, so the message is not,
/// and the one behind it goes on.
#[tokio::test]
async fn a_skill_that_cannot_be_loaded_keeps_the_message_from_the_model() {
    for (does, why) in [
        (Does::Fails, "the file is gone"),
        (Does::Panics, "it panicked: the file bit"),
        (Does::SaysNothing, "it has nothing for the model"),
        (Does::Asks, "a skill named in a message cannot ask"),
        (Does::Sends, "is running the command that asked"),
        (Does::Opens, "a skill named in a message cannot open"),
    ] {
        let named = [("audit", Does::Loads), ("review", does)];
        let (disk, _) = with(Disk::default(), &named);
        let gate = Arc::new(Notify::new());
        let open = disk.open(Vec::new(), [held(&gate), says("done"), says("three")]);
        open.send("one").await;
        open.send(naming("an /audit and a /review")).await;
        open.send("three").await;
        gate.notify_one();
        open.idle().await;
        let log = open.stop().await;
        assert_eq!(
            messages(&log)[3..],
            ["queue_1 refused", "queue_2 read: three"],
            "{why}"
        );
        let warned = warnings(&log);
        let [(code, said)] = &warned[..] else {
            panic!("one warning: {warned:?}");
        };
        assert_eq!(code, "skill_not_loaded");
        let starts = "the message was not sent, because /review could not be loaded: ";
        let said = said.strip_prefix(starts).expect("it names the skill");
        assert!(said.contains(why), "{said}");
        let ended = log.iter().filter_map(|event| match &event.payload {
            EventPayload::TurnFinished {
                reason, stopped_by, ..
            } => Some((*reason, stopped_by.clone())),
            _ => None,
        });
        let ended: Vec<_> = ended.collect();
        assert_eq!(ended[1], (TurnReason::Stopped, None));
    }
}

/// One whose turn starts at once waited nowhere, and its sender hears that it was taken.
#[tokio::test]
async fn a_skill_that_fails_at_once_ends_the_turn_it_was_for() {
    let (disk, _) = with(Disk::default(), &[("review", Does::Fails)]);
    let open = disk.open(Vec::new(), [says("done")]);
    open.send(naming("do a /review")).await;
    let ended = open.session.wait_idle().await.expect("the turn ended");
    assert_eq!(ended.reason, TurnReason::Stopped);
    assert_eq!(open.model.script.attempts(), 0);
    let log = open.stop().await;
    assert!(messages(&log).is_empty());
    assert_eq!(warnings(&log).len(), 1);
}

#[tokio::test]
async fn a_steered_message_loads_its_skills_in_the_running_turn() {
    let named = [("review", Does::Loads), ("audit", Does::Fails)];
    let (disk, _) = with(Disk::default(), &named);
    let gate = Arc::new(Notify::new());
    let open = disk.open(Vec::new(), [held(&gate), says("done")]);
    open.send("one").await;
    open.asked(1).await;
    open.steer(naming("then /audit")).await;
    open.steer(naming("and /review")).await;
    gate.notify_one();
    open.idle().await;
    let log = open.stop().await;
    assert_eq!(
        messages(&log)[3..],
        [
            "queue_1 refused",
            "queue_2 read: <review>\n\nARGUMENTS: and /review"
        ],
        "the turn goes on without the first"
    );
    assert_eq!(warnings(&log).len(), 1);
    let refused = |payload: &EventPayload| matches!(payload, EventPayload::SteerRefused { .. });
    assert_eq!(log.iter().filter(|e| refused(&e.payload)).count(), 1);
}

/// `Esc` while a skill is loaded is a word on the message, as while the key is fetched.
#[tokio::test]
async fn a_message_interrupted_while_a_skill_is_loaded_says_so() {
    let reached = Arc::new(Notify::new());
    let waits = Does::Waits(Arc::clone(&reached), Arc::default());
    let (disk, _) = with(Disk::default(), &[("review", waits)]);
    let gate = Arc::new(Notify::new());
    let open = disk.open(Vec::new(), [held(&gate), says("done")]);
    open.send("one").await;
    open.send(naming("do a /review")).await;
    gate.notify_one();
    reached.notified().await;
    open.session.interrupt().await.expect("a turn is running");
    open.idle().await;
    let log = messages(&open.stop().await);
    assert_eq!(log[2..], ["queue_1 interrupted"]);
}

/// The interrupt is of the turn, and the message has one of its own then.
#[tokio::test]
async fn a_steered_message_interrupted_while_a_skill_is_loaded_is_loaded_again() {
    let (reached, goes_on) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let waits = Does::Waits(Arc::clone(&reached), Arc::clone(&goes_on));
    let (disk, loaded) = with(Disk::default(), &[("review", waits)]);
    let gate = Arc::new(Notify::new());
    let open: Opened = disk.open(Vec::new(), [held(&gate), says("done")]);
    open.send("one").await;
    open.asked(1).await;
    open.steer(naming("and /review")).await;
    gate.notify_one();
    reached.notified().await;
    open.session.interrupt().await.expect("a turn is running");
    reached.notified().await;
    goes_on.notify_one();
    open.idle().await;
    let log = messages(&open.stop().await);
    let read = "queue_1 read: <review>\n\nARGUMENTS: and /review";
    assert_eq!(log[1..], ["queue_1 steering: and /review", read]);
    assert_eq!(loaded.load(Ordering::SeqCst), 2);
}

/// The model's key can be read only once, so a message is taken back as it was typed even
/// when a skill it names is gone by then.
#[tokio::test]
async fn an_unsent_message_whose_skill_is_gone_can_be_edited() {
    let (disk, _) = with(Disk::default(), &[("review", Does::Loads)]);
    let open = disk.open(Vec::new(), [held(&Arc::default())]);
    open.send("one").await;
    open.send(naming("do a /review")).await;
    let log = open.stop().await;
    let open = Disk::default().open(log, []);
    let id = QueueId::new("queue_1");
    let refused = open.session.send_unsent(&id).await.expect_err("it is gone");
    assert_eq!(refused.message(), "there is no /review skill");
    let taken = open.session.take_queued(&id).await;
    assert_eq!(taken.expect("it is unsent"), naming("do a /review"));
}

/// Keeps what it was shown.
#[derive(Default)]
struct Shown(Mutex<Vec<String>>);

#[async_trait]
impl UserMessageHook for Shown {
    async fn call(
        &self,
        input: UserMessageInput,
        _: &servo_agent_plugin_sdk::SessionCtx,
    ) -> Result<UserMessageAnswer> {
        self.0.lock().unwrap().push(input.input);
        Ok(UserMessageAnswer::unchanged())
    }
}

#[tokio::test]
async fn a_hook_is_shown_the_skills_with_the_message() {
    let shown = Arc::new(Shown::default());
    let hook = RegisteredHook::user_message("shown", Arc::clone(&shown) as _);
    let disk = Disk {
        hooks: vec![hook],
        ..Disk::default()
    };
    let (disk, _) = with(disk, &[("review", Does::Loads)]);
    let open = disk.open(Vec::new(), [says("done")]);
    open.send(naming("do a /review")).await;
    open.idle().await;
    let read = "<review>\n\nARGUMENTS: do a /review";
    assert_eq!(*shown.0.lock().unwrap(), [read]);
}
