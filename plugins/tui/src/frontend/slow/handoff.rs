//! Handing the work of a session to a new one, an agent, or a workflow.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use crossterm::event::{KeyCode, KeyModifiers};
use servo_agent_plugin_sdk::{
    CommandActivity, Error, FrontendServices, HelpEntry, HelpSection, PermissionMode, Result,
    SessionHandle, SessionRef as _, SlashCommand, SlashCommandEntry, SlashCommandOptions,
    TakesHandoff,
};

use super::desk::Desk;
use super::host::{Call, HANDOFF};

/// The line over the message, which is there once it can be read.
const READ_IT: &str = "Read it, change it, then send it";

/// A command that starts something: what it was given, and what it is to answer.
struct Starts {
    name: &'static str,
    who: HelpEntry,
    given: Arc<Mutex<Vec<String>>>,
    refuses: bool,
}

#[async_trait]
impl SlashCommand for Starts {
    fn name(&self) -> &str {
        self.name
    }

    fn summary(&self) -> &str {
        "Starts what it is told to"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Starting it")
    }

    fn help_section(&self) -> Option<HelpSection> {
        Some(HelpSection::new("Who", "Who there is").with_entries(vec![self.who.clone()]))
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        self.given
            .lock()
            .expect("not poisoned")
            .push(args.to_owned());
        if self.refuses {
            return Err(Error::Invalid("the limit of agents is reached".to_owned()));
        }
        services.print("it has begun");
        services.done();
        Ok(())
    }
}

/// A surface with an agent and a workflow, and what the commands for them are given.
async fn with_takers(inputs: &[&str], refuses: bool) -> (Desk, Arc<Mutex<Vec<String>>>) {
    let desk = Desk::opening();
    let given = Arc::<Mutex<Vec<String>>>::default();
    let inputs = inputs.iter().map(|name| (*name).to_owned()).collect();
    let agent = HelpEntry::new("reviewer", "Reads a change")
        .with_insert("/agents start --agent reviewer ")
        .with_handoff(TakesHandoff::new("Read only"));
    let workflow = HelpEntry::new("port", "Ports a file")
        .with_handoff(TakesHandoff::new("2 steps").with_inputs(inputs));
    for (name, who) in [("agents", agent), ("workflows", workflow)] {
        let given = Arc::clone(&given);
        let command = Starts {
            name,
            who,
            given,
            refuses,
        };
        let entry = SlashCommandEntry::new(Arc::new(command), SlashCommandOptions::new());
        let mut commands = desk.host.commands.lock().expect("not poisoned");
        commands.push(Arc::new(entry));
    }
    (desk.opened().await, given)
}

/// Wait for the message, and until it takes a key.
async fn can_be_sent(desk: &Desk) {
    desk.shows(READ_IT).await;
    desk.until("a message that takes keys", |desk| {
        desk.shared.app().modal_takes_keys()
    })
    .await;
    desk.shared.app().read_the_box();
}

/// A command that still waits for the person holds its thread, and the test with it.
async fn goes_back(desk: &Desk) {
    desk.press(KeyCode::Esc);
    desk.until("the conversation", |desk| {
        desk.shared.app().handing_off().is_none()
    })
    .await;
}

/// The words of the first prompt that the session at `index` was sent.
async fn first_prompt(desk: &Desk, index: usize) -> servo_agent_plugin_sdk::Input {
    desk.until("a prompt", |desk| {
        desk.host.did().iter().any(|did| did.starts_with("send "))
    })
    .await;
    let session = desk.host.session(index);
    let sent = session.sent.lock().expect("not poisoned");
    sent.first().cloned().expect("it was sent a prompt")
}

#[tokio::test(start_paused = true)]
async fn a_new_session_begins_with_the_message_that_was_edited() {
    let desk = Desk::open().await;
    *desk.session().mode.lock().expect("not poisoned") = PermissionMode::Manual;
    desk.sends("/handoff build the refund page");
    can_be_sent(&desk).await;
    assert_eq!(
        desk.host.did(),
        ["write \"build the refund page\" to a new session"]
    );
    assert_eq!(desk.host.created.lock().expect("not poisoned").len(), 1);
    desk.writes("Read @src/b.rs. ");
    desk.press(KeyCode::Enter);

    let input = first_prompt(&desk, 1).await;
    assert_eq!(input.text, format!("Read @src/b.rs. {HANDOFF}"));
    assert_eq!(input.typed.as_deref(), Some("build the refund page"));
    // What the model wrote names nothing.
    assert_eq!(input.expand, vec![5..15; 1]);
    let created = desk.host.created.lock().expect("not poisoned").clone();
    let from = created[1].handed_off_from.as_ref();
    assert_eq!(from.map(|id| id.as_str()), Some("session-0"));
    assert_eq!(created[1].cwd, desk.session().cwd());
    let session = desk.host.session(1);
    let mode = *session.mode.lock().expect("not poisoned");
    assert_eq!(mode, PermissionMode::Manual);
    desk.shows("Finish the refund flow.").await;
    assert!(!desk.screen().contains(READ_IT), "{}", desk.screen());
}

/// The line that goes on being typed while the model writes stays in the session it was
/// typed in.
#[tokio::test(start_paused = true)]
async fn going_back_sends_nothing_and_keeps_the_line() {
    let desk = Desk::stuck_on(Call::Handoff).await;
    desk.until("what it does", |desk| {
        desk.shared.app().activity.as_deref() == Some("Writing the handoff")
    })
    .await;
    desk.stays_up_during(Call::Handoff).await;
    desk.gates.let_go(Call::Handoff);
    can_be_sent(&desk).await;
    assert!(!desk.shared.app().input.text().contains("still here"));
    desk.press(KeyCode::Esc);
    desk.until("the conversation", |desk| !desk.screen().contains(READ_IT))
        .await;
    desk.settles().await;
    desk.keeps_what_was_typed();
    assert_eq!(desk.host.did(), ["write \"\" to a new session"]);
}

#[tokio::test(start_paused = true)]
async fn writing_it_can_be_stopped() {
    let desk = Desk::stuck_on(Call::Handoff).await;
    desk.press(KeyCode::Esc);
    desk.says_once("/handoff was cancelled; nothing was changed")
        .await;
    assert!(!desk.screen().contains(READ_IT), "{}", desk.screen());
}

#[tokio::test(start_paused = true)]
async fn a_model_that_fails_leaves_the_person_where_they_were() {
    let desk = Desk::stuck_on(Call::Handoff).await;
    desk.gates
        .refuse(Call::Handoff, "the provider is overloaded");
    desk.shows("The handoff was not written").await;
    let screen = desk.screen();
    assert!(screen.contains("the provider is overloaded"), "{screen}");
    assert!(
        screen.contains("You are still in the same session"),
        "{screen}"
    );
    desk.settles().await;
    assert_eq!(desk.host.created.lock().expect("not poisoned").len(), 1);
}

/// The message is not lost with the session that could not be started.
#[tokio::test(start_paused = true)]
async fn a_session_that_does_not_start_gives_the_message_back() {
    let desk = Desk::open().await;
    desk.sends("/handoff");
    can_be_sent(&desk).await;
    desk.gates.hold(Call::Open);
    desk.gates.refuse(Call::Open, "the disk is full");
    desk.writes("Now: ");
    desk.press(KeyCode::Enter);
    desk.shows("It was not sent: ").await;
    assert!(
        desk.screen().contains("the disk is full"),
        "{}",
        desk.screen()
    );
    can_be_sent(&desk).await;
    assert!(desk.shared.app().input.text().starts_with("Now: Finish"));
    desk.gates.hold(Call::Open);
    desk.gates.let_go(Call::Open);
    desk.press(KeyCode::Enter);
    let input = first_prompt(&desk, 1).await;
    assert!(input.text.starts_with("Now: Finish"), "{}", input.text);
}

/// It would go on with more allowed than the session that it comes from.
#[tokio::test(start_paused = true)]
async fn a_session_that_does_not_take_the_mode_is_not_gone_on_in() {
    let desk = Desk::open().await;
    *desk.session().mode.lock().expect("not poisoned") = PermissionMode::Manual;
    desk.sends("/handoff");
    can_be_sent(&desk).await;
    desk.gates.hold(Call::PermissionMode);
    desk.gates.refuse(Call::PermissionMode, "the mode is fixed");
    desk.press(KeyCode::Enter);
    desk.shows("It was not sent: ").await;
    desk.settles().await;
    let did = desk.host.did();
    assert!(did.contains(&"close session-1".to_owned()), "{did:?}");
    assert!(!did.iter().any(|did| did.starts_with("send ")), "{did:?}");
    goes_back(&desk).await;
}

#[tokio::test(start_paused = true)]
async fn an_agent_gets_it_as_its_task_and_the_person_stays() {
    let (desk, given) = with_takers(&["task"], false).await;
    desk.sends("/handoff @reviewer look at the tests");
    can_be_sent(&desk).await;
    assert_eq!(desk.host.did(), ["write \"look at the tests\" to reviewer"]);
    assert!(desk.screen().contains("To @reviewer"), "{}", desk.screen());
    desk.press(KeyCode::Enter);
    desk.shows("it has begun").await;
    let given = given.lock().expect("not poisoned").clone();
    assert_eq!(given, [format!("start --agent reviewer -- {HANDOFF}")]);
    desk.settles().await;
    assert_eq!(desk.host.created.lock().expect("not poisoned").len(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_agent_that_does_not_start_gives_the_message_back() {
    let (desk, _given) = with_takers(&["task"], true).await;
    desk.sends("/handoff @reviewer");
    can_be_sent(&desk).await;
    desk.press(KeyCode::Enter);
    desk.shows("the limit of agents is reached").await;
    desk.shows(READ_IT).await;
    assert_eq!(desk.shared.app().input.text(), HANDOFF);
    goes_back(&desk).await;
}

#[tokio::test(start_paused = true)]
async fn a_workflow_gets_it_as_the_input_that_the_person_picks() {
    let (desk, given) = with_takers(&["from", "to"], false).await;
    desk.sends("/handoff /port");
    can_be_sent(&desk).await;
    desk.press(KeyCode::Enter);
    desk.shows("The message becomes the input").await;
    desk.until("a list", |desk| desk.shared.app().modal_takes_keys())
        .await;
    desk.shared.app().read_the_box();
    // Going back from there is going back to the message.
    desk.press(KeyCode::Esc);
    can_be_sent(&desk).await;
    desk.press(KeyCode::Enter);
    desk.shows("The message becomes the input").await;
    desk.until("a list", |desk| desk.shared.app().modal_takes_keys())
        .await;
    desk.shared.app().read_the_box();
    desk.press(KeyCode::Down);
    desk.press(KeyCode::Enter);
    desk.shows("it has begun").await;
    let given = given.lock().expect("not poisoned").clone();
    assert_eq!(given, [format!("start port to=\"{HANDOFF}\"")]);
}

#[tokio::test(start_paused = true)]
async fn a_name_that_nobody_has_is_refused_before_anything_is_written() {
    let desk = Desk::open().await;
    desk.sends("/handoff @nobody");
    desk.shows("there is no agent called nobody").await;
    assert!(desk.host.did().is_empty());
}

/// Whoever it can go to is offered as the line is typed.
#[tokio::test(start_paused = true)]
async fn the_names_are_offered_on_the_line() {
    let (desk, _given) = with_takers(&["task"], false).await;
    desk.writes("/handoff ");
    desk.shows("@reviewer").await;
    desk.shows("/port").await;
    desk.chord(KeyModifiers::NONE, KeyCode::Char('/'));
    desk.until("only the workflow", |desk| {
        let screen = desk.screen();
        screen.contains("/port") && !screen.contains("@reviewer")
    })
    .await;
}
