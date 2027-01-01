use std::sync::Arc;

use servo_agent_plugin_sdk::{ModelOffers, ModelPick, ReasoningInfo, SessionRef as _};

use crate::builtins;
use crate::config::tests::{ConfigCall, ConfigManager};
use crate::testing::{Fake, Said, does_its_work, named};
use servo_agent_plugin_sdk::PriceTable;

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

/// Where there is no list to choose from, `/model` still answers. It is the session's
/// fact and not the log's, so a session that has sent no turn yet names the model it
/// would ask.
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

/// A session on `a/one` with `low` and `high` effort, and a surface where the person
/// picks `pick`.
fn choosing(pick: Option<ModelPick>, config: Arc<ConfigManager>) -> (Arc<Fake>, Said) {
    let mut session =
        Arc::into_inner(Fake::effort(Some("low"), &["low", "high"])).expect("nobody else has it");
    session.current = Some(("a".to_owned(), "one".to_owned()));
    session.offers =
        Some(ModelOffers::new("a/one", Vec::new()).with_default(Some("a/one".to_owned())));
    let mut surface = Said::config(config);
    surface.picks = Some(pick);
    (Arc::new(session), surface)
}

async fn chosen(pick: ModelPick) -> (Arc<Fake>, Vec<String>, Vec<ConfigCall>) {
    let config = Arc::new(ConfigManager::new());
    let (session, surface) = choosing(Some(pick), config.clone());
    assert!(does_its_work("model", "", &surface, session.clone()).await);
    (session, surface.said(), config.calls())
}

#[tokio::test]
async fn a_chosen_model_is_switched_to_with_its_effort() {
    let pick = ModelPick::new("b/two").with_effort(Some("high".to_owned()));
    let (session, said, calls) = chosen(pick).await;
    assert_eq!(session.switches(), ["b/two"]);
    assert_eq!(session.reasoning().effort.as_deref(), Some("high"));
    assert_eq!(said, ["The model is now b/two, with high effort"]);
    assert!(calls.is_empty(), "{calls:?}");
}

#[tokio::test]
async fn keeping_the_model_switches_nothing_and_can_change_the_effort() {
    let pick = ModelPick::new("a/one").with_effort(Some("low".to_owned()));
    let (session, said, _) = chosen(pick).await;
    assert!(session.switches().is_empty());
    assert!(session.efforts.lock().unwrap().is_empty());
    assert_eq!(said, ["The model is still a/one, with low effort"]);

    let (session, said, _) = chosen(ModelPick::new("a/one")).await;
    assert_eq!(*session.efforts.lock().unwrap(), [None]);
    assert_eq!(said, ["The model is still a/one"]);
}

#[tokio::test]
async fn saving_the_default_writes_only_what_differs() {
    let pick = ModelPick::new("b/two-1.5")
        .with_effort(Some("high".to_owned()))
        .with_save_default(true);
    let (_, said, calls) = chosen(pick).await;
    assert_eq!(
        said,
        ["The model is now b/two-1.5, with high effort. New sessions start on it too"]
    );
    let effort = "providers.\"b\".models.\"two-1.5\".default_reasoning_effort".to_owned();
    assert_eq!(
        calls,
        [
            ConfigCall::Get(effort.clone()),
            ConfigCall::Set(effort, "high".to_owned()),
            ConfigCall::Set("model.default".to_owned(), "b/two-1.5".to_owned()),
        ]
    );

    // It is the default already, and leaves its effort to the model from now on.
    let mut config = ConfigManager::new();
    config.value = Some("high".into());
    let config = Arc::new(config);
    let pick = ModelPick::new("a/one").with_save_default(true);
    let (session, surface) = choosing(Some(pick), config.clone());
    assert!(does_its_work("model", "", &surface, session).await);
    let effort = "providers.\"a\".models.\"one\".default_reasoning_effort".to_owned();
    assert_eq!(
        config.calls(),
        [ConfigCall::Get(effort.clone()), ConfigCall::Unset(effort)]
    );
}

#[tokio::test]
async fn a_default_that_cannot_be_saved_leaves_the_switch_made_and_says_so() {
    let mut config = ConfigManager::new();
    config.refusal = Some("the file is locked".to_owned());
    let pick = ModelPick::new("b/two")
        .with_effort(Some("low".to_owned()))
        .with_save_default(true);
    let (session, surface) = choosing(Some(pick), Arc::new(config));
    does_its_work("model", "", &surface, session.clone()).await;
    assert_eq!(session.switches(), ["b/two"]);
    let said = surface.said();
    assert!(
        said[0].starts_with("The model is now b/two, with low effort, but it could not be saved")
            && said[0].contains("the file is locked"),
        "{said:?}"
    );
}

#[tokio::test]
async fn choosing_nothing_changes_nothing_and_a_refused_switch_is_said() {
    let (session, surface) = choosing(None, Arc::new(ConfigManager::new()));
    assert!(!does_its_work("model", "", &surface, session.clone()).await);
    assert!(session.switches().is_empty() && surface.said().is_empty());

    let mut refusing = Arc::into_inner(Fake::refusing()).expect("nobody else has it");
    refusing.offers = Some(ModelOffers::default());
    refusing.reasoning = std::sync::Mutex::new(ReasoningInfo::default());
    let mut surface = Said::new();
    surface.picks = Some(Some(ModelPick::new("b/two")));
    assert!(!does_its_work("model", "", &surface, Arc::new(refusing)).await);
    assert!(surface.said()[0].contains("could not be switched to b/two"));
}

struct Names;

impl servo_agent_plugin_sdk::SessionSurfaces for Names {
    fn model_names(&self, _: &std::path::Path) -> servo_agent_plugin_sdk::ModelNames {
        servo_agent_plugin_sdk::ModelNames::default().with_model("b/two", "Two 2.0", true)
    }
}

/// What a model is called and not its ID, where the surface knows it.
#[tokio::test]
async fn a_chosen_model_is_said_by_its_name() {
    let config = Arc::new(ConfigManager::new());
    let (session, mut surface) = choosing(Some(ModelPick::new("b/two")), config);
    surface.surfaces = Some(Arc::new(Names));
    assert!(does_its_work("model", "", &surface, session.clone()).await);
    assert!(does_its_work("model", "a/one", &surface, session.clone()).await);
    assert!(does_its_work("model", "b/two", &surface, session.clone()).await);
    assert_eq!(session.switches(), ["b/two", "a/one", "b/two"]);
    let said = surface.said();
    assert_eq!(said[0], "The model is now Two 2.0");
    assert_eq!(said[1], "The model is now a/one");
    assert_eq!(said[2], "The model is now Two 2.0");
}
