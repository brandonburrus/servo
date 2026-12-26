use crate::builtins;
use crate::testing::{Fake, Said, does_its_work, named};
use servo_agent_sdk::PriceTable;

/// Switching the model is asked of the session, and asked of it only when it
/// has nothing in flight: `set_model` between turns is the one that does not
/// wait for the turn, so a command running mid-turn says why instead of
/// freezing the screen until the reply is done.
#[tokio::test]
async fn asking_for_a_model_waits_for_the_turn_to_end() {
    let busy = Fake::mid_turn();
    let surface = Said::new();
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "model").expect("`/model` is a command");
    command
        .run("gpt-5", &surface, busy.clone())
        .await
        .expect("a busy session is not an error");

    assert!(
        busy.switches().is_empty(),
        "the session was asked mid-turn: {:?}",
        busy.switches()
    );
    assert!(
        surface
            .said()
            .iter()
            .any(|said| said.contains("running a turn")),
        "the surface did not say why: {:?}",
        surface.said()
    );
}

/// Asked for nothing, `/model` answers instead of prompting: which model a
/// session runs is a fact about it, and the place to read that fact is not a
/// menu that changes it. It is the session's fact and not the log's, so a
/// session that has sent no turn yet still names the model it would ask.
#[tokio::test]
async fn a_bare_model_command_says_which_model_is_set() {
    let idle = Fake::showing("anthropic", "claude-sonnet-5");
    let surface = Said::new();
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "model").expect("`/model` is a command");
    command
        .run("", &surface, idle.clone())
        .await
        .expect("reading the model is not an error");

    assert_eq!(
        idle.switches(),
        Vec::<String>::new(),
        "reading does not switch"
    );
    assert_eq!(
        surface.said(),
        vec!["Model is currently set to anthropic/claude-sonnet-5".to_owned()]
    );
}

/// A session that cannot say which model it would ask says that, rather than
/// naming an empty one.
#[tokio::test]
async fn a_bare_model_command_with_nothing_to_name_says_so() {
    let surface = Said::new();
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "model").expect("`/model` is a command");
    command
        .run("", &surface, Fake::ready())
        .await
        .expect("a fresh session is not an error");

    assert_eq!(
        surface.said(),
        vec!["No model is known for this session".to_owned()]
    );
}

/// An idle session is asked for the model the command was given, and the
/// surface says which one it ended up on.
#[tokio::test]
async fn an_idle_session_is_switched_to_the_model_it_was_told() {
    let idle = Fake::ready();
    let surface = Said::new();
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "model").expect("`/model` is a command");
    command
        .run("gpt-5", &surface, idle.clone())
        .await
        .expect("switching an idle session is not an error");

    assert_eq!(idle.switches(), vec!["gpt-5".to_owned()]);
    assert!(
        surface.said().iter().any(|said| said.contains("gpt-5")),
        "the surface did not say what it switched to: {:?}",
        surface.said()
    );
}

/// A bare `/model` answers rather than offering a menu: the model in use is a
/// fact about the session, and the command that changes it is the one given a
/// name. A session that will not take a model says why instead of the surface
/// claiming it did.
#[tokio::test]
async fn a_model_that_was_not_taken_is_said_rather_than_claimed() {
    let refusing = Fake::refusing();
    let surface = Said::new();
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "model").expect("`/model` is a command");
    command
        .run("a/one", &surface, refusing.clone())
        .await
        .expect("a session that will not switch is not an error");
    assert_eq!(refusing.switches(), vec!["a/one".to_owned()]);
    let said = surface.said();
    assert_eq!(said.len(), 1, "one line was said: {said:?}");
    assert!(
        said[0].contains("could not be switched to a/one"),
        "it names what was asked for: {said:?}"
    );
    assert!(
        said[0].contains("model.changed"),
        "it quotes the reason the session gave: {said:?}"
    );
}

/// The line that says which model is asked, or is asked now, is all there is to see of
/// either.
#[tokio::test]
async fn a_model_that_was_named_or_switched_to_is_work_done() {
    for args in ["", "gpt-5"] {
        let surface = Said::new();
        assert!(
            does_its_work("model", args, &surface, Fake::ready()).await,
            "/model {args}: {:?}",
            surface.said()
        );
    }
}

#[tokio::test]
async fn a_switch_that_was_not_made_is_not_work_done() {
    for session in [Fake::mid_turn(), Fake::refusing()] {
        let surface = Said::new();
        assert!(
            !does_its_work("model", "gpt-5", &surface, session).await,
            "{:?}",
            surface.said()
        );
    }
}
