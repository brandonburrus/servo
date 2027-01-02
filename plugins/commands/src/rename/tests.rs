use servo_agent_plugin_sdk::PriceTable;

use super::*;
use crate::builtins;
use crate::testing::{Fake, Manager, Said, does_its_work, named};

/// `/rename` names the session with what follows it, trimmed, and says so.
#[tokio::test]
async fn a_session_is_renamed_with_the_words_after_the_command() {
    let surface = Said::over(Arc::new(Manager::opening(&[])));
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "rename").expect("`/rename` is a command");
    let session = Fake::ready();

    command
        .run("  parser rewrite ", &surface, session.clone())
        .await
        .expect("a rename is not an error");

    assert_eq!(session.renames(), vec!["parser rewrite".to_owned()]);
    assert_eq!(
        surface.said(),
        vec!["The session is now named parser rewrite".to_owned()]
    );
    assert!(surface.switched().is_empty(), "a rename keeps the session");
}

/// A name is a record, not a turn: it does not wait for the one that runs.
#[tokio::test]
async fn a_session_is_renamed_while_a_turn_is_running() {
    let surface = Said::over(Arc::new(Manager::opening(&[])));
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "rename").expect("`/rename` is a command");
    let session = Fake::mid_turn();

    command
        .run("mid turn", &surface, session.clone())
        .await
        .expect("a rename is not an error");

    assert_eq!(session.renames(), vec!["mid turn".to_owned()]);
}

/// Nothing after the command puts the name there is in the prompt, to change.
#[tokio::test]
async fn rename_with_no_name_has_the_person_change_the_one_there_is() {
    let mut surface = Said::over(Arc::new(Manager::opening(&[])));
    surface.filled = Some(Default::default());
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "rename").expect("`/rename` is a command");
    let session = Fake::ready();
    *session.title.lock().expect("held") = Some("parser rewrite".to_owned());

    let ran = command.run("", &surface, session.clone()).await;
    ran.expect("a missing name is not an error");

    assert!(session.renames().is_empty());
    assert!(surface.said().is_empty());
    let filled = surface.filled.expect("it has a prompt");
    let filled = filled.into_inner().expect("held");
    assert_eq!(filled, ["/rename parser rewrite"]);
}

/// Nothing after the command is a usage line where there is no prompt, and nothing is renamed.
#[tokio::test]
async fn rename_with_no_name_says_how_it_is_used() {
    let surface = Said::over(Arc::new(Manager::opening(&[])));
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "rename").expect("`/rename` is a command");
    let session = Fake::ready();

    for args in ["", "   "] {
        command
            .run(args, &surface, session.clone())
            .await
            .expect("a missing name is not an error");
    }

    assert!(session.renames().is_empty());
    assert_eq!(
        surface.said(),
        vec!["/rename takes the name to give this session: /rename <name>".to_owned(); 2]
    );
}

/// A refusal is the person's to hear, with the reason the session gave.
#[tokio::test]
async fn a_name_the_session_refuses_is_reported_with_its_reason() {
    let surface = Said::over(Arc::new(Manager::opening(&[])));
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "rename").expect("`/rename` is a command");

    command
        .run("a name", &surface, Fake::refusing())
        .await
        .expect("a refusal is not an error");

    assert_eq!(
        surface.said(),
        vec!["The session could not be renamed: the session log could not be written".to_owned()]
    );
}

#[tokio::test]
async fn a_name_the_session_took_is_work_done() {
    let surface = Said::over(Arc::new(Manager::opening(&[])));
    assert!(
        does_its_work("rename", "parser", &surface, Fake::ready()).await,
        "{:?}",
        surface.said()
    );
}

#[tokio::test]
async fn a_name_the_session_did_not_take_is_not_work_done() {
    for (args, session) in [("", Fake::ready()), ("parser", Fake::refusing())] {
        let surface = Said::new();
        assert!(
            !does_its_work("rename", args, &surface, session).await,
            "/rename {args}: {:?}",
            surface.said()
        );
    }
}
