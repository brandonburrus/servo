use servo_agent_plugin_sdk::{PriceTable, SessionRef};

use super::*;
use crate::builtins;
use crate::testing::{Fake, Manager, Said, does_its_work, named};

/// A bare `/effort` reports the level the next turn asks for and the levels
/// the model offers, so the person can choose without guessing.
#[tokio::test]
async fn a_bare_effort_command_says_the_level_and_the_levels() {
    let surface = Said::new();
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "effort").expect("`/effort` is a command");
    command
        .run("", &surface, Fake::effort(Some("high"), &["low", "high"]))
        .await
        .expect("reporting effort is not an error");
    let said = surface.said();
    assert_eq!(said.len(), 1, "one line was said: {said:?}");
    assert!(
        said[0].contains("currently set to high"),
        "it names the level in effect: {said:?}"
    );
    assert!(
        said[0].contains("low, high"),
        "it names every level the model supports: {said:?}"
    );
}

/// A model with no levels and no level in force says so plainly instead of
/// printing an empty list.
#[tokio::test]
async fn a_bare_effort_command_with_no_levels_says_so() {
    let surface = Said::new();
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "effort").expect("`/effort` is a command");
    command
        .run("", &surface, Fake::effort(None, &[]))
        .await
        .expect("reporting effort is not an error");
    assert_eq!(
        surface.said(),
        vec![
            "No reasoning effort is set. Nothing lists the levels this model takes, so any level \
             is sent as it is"
                .to_owned()
        ]
    );
}

/// Naming a supported level changes what the session asks for, and the
/// confirmation is the level in effect rather than a claim of the request.
#[tokio::test]
async fn a_supported_effort_is_set_and_reported() {
    let session = Fake::effort(None, &["low", "medium", "high"]);
    let surface = Said::new();
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "effort").expect("`/effort` is a command");
    command
        .run("medium", &surface, session.clone())
        .await
        .expect("a supported level is not an error");
    assert_eq!(session.efforts(), vec![Some("medium".to_owned())]);
    assert_eq!(session.reasoning().effort.as_deref(), Some("medium"));
    assert_eq!(
        surface.said(),
        vec!["The reasoning effort is now medium".to_owned()]
    );
}

/// A level the model does not offer is refused, says why, and leaves the
/// session's effort alone; the alias is the same command.
#[tokio::test]
async fn an_unsupported_effort_is_refused_and_leaves_the_session() {
    let session = Fake::effort(Some("low"), &["low", "high"]);
    let surface = Said::new();
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "thinking").expect("`/thinking` is an alias");
    command
        .run("max", &surface, session.clone())
        .await
        .expect("a refusal is said, not raised");
    assert_eq!(session.efforts(), vec![Some("max".to_owned())]);
    assert_eq!(
        session.reasoning().effort.as_deref(),
        Some("low"),
        "the session stayed on the level it had"
    );
    let said = surface.said();
    assert_eq!(said.len(), 1, "one line was said: {said:?}");
    assert!(
        said[0].contains("could not be set to max"),
        "it names what was asked for: {said:?}"
    );
    assert!(
        said[0].contains("not a reasoning effort this model supports"),
        "it quotes the reason the session gave: {said:?}"
    );
}

/// A turn in flight refuses `/effort` before asking the session, telling the
/// person to interrupt first instead of changing the level under the turn.
#[tokio::test]
async fn changing_effort_waits_for_the_turn_to_end() {
    let surface = Said::new();
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "effort").expect("`/effort` is a command");
    let busy = Fake::mid_turn();
    command
        .run("high", &surface, busy.clone())
        .await
        .expect("a running turn is said, not raised");
    assert_eq!(
            surface.said(),
            vec![
                "This session is running a turn; interrupt it with Esc, then change the reasoning effort"
                    .to_owned()
            ]
        );
    assert!(
        busy.efforts().is_empty(),
        "the running session was not asked"
    );
}

/// A bare `/effort` only reads state, so a turn in flight can still be
/// answered without waiting for it to end.
#[tokio::test]
async fn a_bare_effort_command_answers_while_a_turn_is_running() {
    let surface = Said::new();
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "effort").expect("`/effort` is a command");
    command
        .run("", &surface, Fake::mid_turn())
        .await
        .expect("reading effort is not an error");
    assert_eq!(
        surface.said(),
        vec![
            "No reasoning effort is set. Nothing lists the levels this model takes, so any level \
             is sent as it is"
                .to_owned()
        ]
    );
}

/// A session whose log will not take the change says why instead of the
/// surface claiming the level moved.
#[tokio::test]
async fn an_effort_the_session_will_not_take_is_said_rather_than_claimed() {
    let session = Fake::refusing_effort(&["low", "high"]);
    let surface = Said::new();
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "effort").expect("`/effort` is a command");
    command
        .run("high", &surface, session.clone())
        .await
        .expect("a session that will not change is not an error");
    assert_eq!(session.efforts(), vec![Some("high".to_owned())]);
    let said = surface.said();
    assert_eq!(said.len(), 1, "one line was said: {said:?}");
    assert!(
        said[0].contains("could not be set to high"),
        "it names what was asked for: {said:?}"
    );
    assert!(
        said[0].contains("reasoning.changed"),
        "it quotes the reason the session gave: {said:?}"
    );
}

#[tokio::test]
async fn an_effort_that_was_named_or_set_is_work_done() {
    for args in ["", "medium"] {
        let surface = Said::new();
        let session = Fake::effort(None, &["low", "medium"]);
        assert!(
            does_its_work("effort", args, &surface, session).await,
            "/effort {args}: {:?}",
            surface.said()
        );
    }
}

#[tokio::test]
async fn an_effort_that_was_not_set_is_not_work_done() {
    for (args, session) in [
        ("enormous", Fake::effort(None, &["low", "medium"])),
        ("medium", Fake::refusing_effort(&["low", "medium"])),
        ("medium", Fake::mid_turn()),
    ] {
        let surface = Said::new();
        assert!(
            !does_its_work("effort", args, &surface, session).await,
            "/effort {args}: {:?}",
            surface.said()
        );
    }
}

/// The readout names who listed the levels, or who says there are none.
#[test]
fn the_effort_readout_names_where_the_levels_come_from() {
    let info = |levels: &[&str], source: &str| {
        ReasoningInfo::default()
            .with_supported(levels.iter().map(|level| (*level).to_owned()).collect())
            .with_source(Some(source.to_owned()))
    };
    assert_eq!(
        super::reasoning_readout(&info(&["low", "high"], "the models.dev catalog")),
        "No reasoning effort is set. This model supports: low, high (from the models.dev catalog)"
    );
    assert_eq!(
        super::reasoning_readout(&info(&[], "your config")),
        "No reasoning effort is set. This model has no reasoning levels (from your config)"
    );
}

/// The levels of the model in use are offered in its own order, and the one in force
/// says so. With no list of them there is nothing to offer.
#[tokio::test]
async fn the_levels_the_model_supports_are_offered() {
    let info = ReasoningInfo::default()
        .with_supported(vec!["low".into(), "medium".into(), "high".into()])
        .with_effort(Some("medium".into()));
    let session = Fake::ready();
    *session.reasoning.lock().unwrap() = info;
    let surface = Said::over(Arc::new(Manager::empty()));
    let rows = Effort.completions("", &surface, session.clone()).await;
    let rows: Vec<_> = rows.iter().map(|row| (&*row.value, &*row.detail)).collect();
    assert_eq!(rows, [("low", ""), ("medium", "Current"), ("high", "")]);

    let rows = Effort.completions("H", &surface, session).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].value, "high");
    assert!(
        Effort
            .completions("", &surface, Fake::ready())
            .await
            .is_empty()
    );
}
