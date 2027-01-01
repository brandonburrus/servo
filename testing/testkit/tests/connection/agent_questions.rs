//! Permission questions of the session's agents over the connection. The session above
//! asks them, so a client answers them like the session's own.

use servo_agent_core::PermissionsConfig;
use servo_agent_plugin_sdk::{
    ApprovalBy, AskingAgent, PermissionAnswer, PermissionDecision, PermissionId, PermissionMode,
    PermissionPattern, SessionId,
};
use tokio::sync::Notify;

use super::agents::{Opening, Tree, about};
use super::permissions::{Config, Write, commands};
use super::*;

/// A tree in which every command is asked about, whoever runs it.
fn asking(config: &Arc<Config>) -> Tree {
    let permissions = PermissionsConfig {
        mode: PermissionMode::Manual,
        read_only_commands: false,
        ..PermissionsConfig::default()
    };
    let config = Arc::clone(config) as Arc<dyn ConfigAdmin>;
    Tree::keeping(
        servo_agent_core::RedactionBoundary::default(),
        Some(&permissions),
        Some(config),
    )
}

fn asker(event: &Event) -> Option<AskingAgent> {
    match &event.payload {
        EventPayload::PermissionRequested { agent, call_id, .. } => {
            assert_eq!(call_id.is_some(), agent.is_none(), "whose call it is");
            agent.clone()
        }
        _ => None,
    }
}

impl Tree {
    fn made(&self, name: &str) -> bool {
        self.host.cwd.join(name).exists()
    }

    /// Every answer in the session's log.
    fn answers(&self) -> Vec<(PermissionId, PermissionDecision, ApprovalBy)> {
        let answer = |event: &Event| match &event.payload {
            EventPayload::PermissionResolved {
                permission_id,
                answer,
                by,
                ..
            } => Some((permission_id.clone(), *answer, *by)),
            _ => None,
        };
        self.top.committed().iter().filter_map(answer).collect()
    }

    /// Wait until the session's log holds the answer to `id`, and give it.
    async fn answered(&self, id: &PermissionId) -> (PermissionDecision, ApprovalBy) {
        soon("it is recorded", async {
            loop {
                let answers = self.answers();
                if let Some((_, answer, by)) = answers.iter().find(|(asked, ..)| asked == id) {
                    return (*answer, *by);
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
    }
}

/// Two clients of a tree whose agent 1 wants to run `touch made`, and its question.
async fn both_asked(tree: &Tree) -> (Surface, Surface, Opening, PermissionId) {
    let agent = tree.agent("tidy up", 0).await;
    let (mut one, mut two) = (tree.host.join().await, tree.host.join().await);
    one.open().await;
    two.open().await;
    agent.model.run(0, "touch made").await;
    let id = one.asked().await;
    assert_eq!(two.asked().await, id);
    (one, two, agent, id)
}

#[tokio::test]
async fn an_agents_question_is_answered_like_the_sessions_own() {
    let touch = || commands(&["touch"]);
    for (answer, recorded, remembered, entries) in [
        (PermissionAnswer::Once, PermissionDecision::Once, 0, 0),
        (
            PermissionAnswer::Session(touch()),
            PermissionDecision::Session,
            1,
            0,
        ),
        (
            PermissionAnswer::Always(touch()),
            PermissionDecision::Always,
            0,
            1,
        ),
        (PermissionAnswer::deny(None), PermissionDecision::Deny, 0, 0),
    ] {
        let config = Config::new(Write::Works);
        let tree = asking(&config);
        let (mut one, two, agent, id) = both_asked(&tree).await;

        two.answer(&id, answer).await.expect("nobody was quicker");
        // The agent goes on: it asks its model what is next.
        agent.model.reply(1).await;

        assert_eq!(tree.answers(), [(id, recorded, ApprovalBy::User)]);
        assert_eq!(tree.made("made"), recorded != PermissionDecision::Deny);
        assert_eq!(config.written().len(), entries, "{recorded:?}");
        let session = SessionId::from("sess_top");
        assert_eq!(*config.sessions.lock().unwrap(), vec![session; entries]);
        let answers = |state: &State| state.permissions.as_ref().map(|it| it.answers.len());
        one.until(|state| answers(state) == Some(remembered)).await;
        // It holds for the whole tree.
        if remembered + entries > 0 {
            agent.model.run(1, "touch more").await;
            agent.model.reply(2).await;
            assert!(tree.made("more"));
        }
    }
}

/// The question is the session's, so whoever follows the session is asked, also when they
/// came later, and whoever follows only the agent is not.
#[tokio::test]
async fn an_agents_question_is_told_with_the_session_and_not_with_the_agent() {
    let tree = asking(&Config::new(Write::Works));
    let agent = tree.agent("tidy up", 0).await;
    let mut follower = tree.host.join().await;
    follower.open_agent("1").await;
    let mut one = tree.host.join().await;
    one.open().await;
    agent.model.run(0, "touch made").await;
    let id = one.asked().await;

    let late = tree.host.join().await;
    let moment = late.open().await;
    let [waiting] = moment.waiting.as_slice() else {
        panic!("it waits: {:?}", moment.waiting);
    };
    let asker = asker(waiting).expect("it names the agent");
    assert_eq!((asker.id.as_str(), asker.label.is_empty()), ("1", false));
    let dir = asker.dir.expect("it names the folder");
    let there = |dir: &Path| dir.canonicalize().expect("it is there");
    assert_eq!(there(Path::new(&dir)), there(&tree.host.cwd));
    assert!(late.open_agent("1").await.waiting.is_empty());

    late.answer(&id, PermissionAnswer::Once)
        .await
        .expect("it still waits");
    agent.model.say(1, "tidy").await;
    let seen = follower.agent_events("1").await;
    let asked = |event: &Event| {
        matches!(
            event.payload,
            EventPayload::PermissionRequested { .. } | EventPayload::PermissionResolved { .. }
        )
    };
    assert!(!seen.iter().any(asked), "{seen:?}");
    let ran = |event: &Event| matches!(event.payload, EventPayload::ToolFinished { .. });
    assert!(seen.iter().any(ran), "what came of it is the agent's");
}

#[tokio::test]
async fn of_two_answers_to_an_agent_at_once_one_counts() {
    let config = Config::new(Write::Works);
    let tree = asking(&config);
    let (one, two, agent, id) = both_asked(&tree).await;
    let always = || PermissionAnswer::Always(commands(&["touch"]));
    let taken = tokio::join!(one.answer(&id, always()), two.answer(&id, always()));
    let late = match taken {
        (Ok(()), late) | (late, Ok(())) => late,
        neither => panic!("one counts: {neither:?}"),
    };
    invalid(late, "is pending");
    agent.model.reply(1).await;
    let answers = tree.answers();
    assert_eq!(
        answers,
        [(id, PermissionDecision::Always, ApprovalBy::User)]
    );
    assert_eq!(config.written().len(), 1);
}

/// Whoever stops an agent does not take back the answer that was first, and is not held
/// up by a config that another process has.
#[tokio::test]
async fn an_answer_that_was_first_is_kept_when_the_agent_is_stopped() {
    for (held, recorded) in [
        (false, PermissionDecision::Always),
        (true, PermissionDecision::Session),
    ] {
        let go = Arc::new(Notify::new());
        let config = Config::new(Write::Waits(Arc::clone(&go)));
        let tree = asking(&config);
        let (one, two, _agent, id) = both_asked(&tree).await;
        let stopping = async {
            config.called.notified().await;
            let stop = two.client.call(about("1", Interrupt::default()));
            if held {
                stop.await.expect("it stops");
                assert_eq!(tree.answers().len(), 1);
                go.notify_one();
            } else {
                let write = async {
                    // While the clock stands still, a sleep is over only once nothing else
                    // can go on. The agent knows by then that it was stopped, and without
                    // that the command may run first.
                    tokio::time::pause();
                    tokio::time::sleep(Duration::from_millis(1)).await;
                    tokio::time::resume();
                    go.notify_one();
                };
                let (stopped, ()) = tokio::join!(stop, write);
                stopped.expect("it stops");
            }
        };
        let always = PermissionAnswer::Always(commands(&["touch"]));
        let (answer, ()) = soon("both are done", async {
            tokio::join!(one.answer(&id, always), stopping)
        })
        .await;
        answer.expect("it counts");
        assert_eq!(tree.answers(), [(id, recorded, ApprovalBy::User)]);
        assert_eq!(config.written().len(), 1);
        assert!(!tree.made("made"), "the agent was stopped");
    }
}

/// An agent that is stopped and an answer to it, over and over at the same moment.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_and_the_end_of_its_agent_at_once_never_disagree() {
    for round in 0..20 {
        let config = Config::new(Write::Takes(Duration::from_micros(round % 8 * 50)));
        let tree = asking(&config);
        let (one, two, _agent, id) = both_asked(&tree).await;
        // Each is the later one by a little in half of the rounds.
        let later = Duration::from_micros(round * 10);
        let (waits, stop_waits) = match round % 2 {
            0 => (later, Duration::ZERO),
            _ => (Duration::ZERO, later),
        };
        let stop = async {
            tokio::time::sleep(stop_waits).await;
            two.client.call(about("1", Interrupt::default())).await
        };
        let answer = async {
            tokio::time::sleep(waits).await;
            let always = PermissionAnswer::Always(commands(&["touch"]));
            one.answer(&id, always).await
        };
        let (answer, stopped) = tokio::join!(answer, stop);
        stopped.expect("it stops");
        let expected = if answer.is_ok() {
            (PermissionDecision::Always, ApprovalBy::User, 1)
        } else {
            (PermissionDecision::Deny, ApprovalBy::Policy, 0)
        };
        let (decision, by) = tree.answered(&id).await;
        let came_of_it = (decision, by, config.written().len());
        assert_eq!(came_of_it, expected, "round {round}: {answer:?}");
        assert_eq!(tree.answers().len(), 1);
    }
}

/// The session and its agent both ask, and what one client allows the agent covers the
/// question another client answers at that moment. One of the two settles it.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_and_one_that_covers_it_at_once_never_disagree() {
    for round in 0..20 {
        let config = Config::new(Write::Takes(Duration::from_micros(round % 5 * 60)));
        let tree = asking(&config);
        let (one, mut two, _agent, agents) = both_asked(&tree).await;
        two.send("go").await;
        tree.host.model.run(0, "touch other").await;
        let own = two.asked().await;

        let covering = PermissionAnswer::Session(vec![PermissionPattern::command("touch *")]);
        let always = PermissionAnswer::Always(commands(&["touch other"]));
        let answer = async {
            tokio::time::sleep(Duration::from_micros(round * 150)).await;
            two.answer(&own, always).await
        };
        let (covered, answer) = tokio::join!(one.answer(&agents, covering), answer);
        covered.expect("nobody else answers it");
        let expected = if answer.is_ok() {
            (PermissionDecision::Always, 1)
        } else {
            (PermissionDecision::Session, 0)
        };
        let (decision, by) = tree.answered(&own).await;
        let came_of_it = (decision, config.written().len());
        assert_eq!(came_of_it, expected, "round {round}: {answer:?}");
        assert_eq!(by, ApprovalBy::User);
        // It runs either way, and is recorded once.
        tree.host.model.reply(1).await;
        assert!(tree.made("other"));
        assert_eq!(tree.answers().len(), 2, "round {round}");
    }
}
