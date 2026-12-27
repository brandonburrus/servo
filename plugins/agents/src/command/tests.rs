use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use servo_agent_sdk::testing::{FakeAgent, FakeSession};
use servo_agent_sdk::{CallTimeout, CancellationToken, TimeoutPaused};

use super::*;
use crate::testing::{self, Capture, Stage, agents, definition, event};

struct Ran {
    code: i32,
    out: String,
    err: String,
}

fn invocation(argv: &[&str], session: Arc<dyn SessionOps>) -> Invocation {
    Invocation::new(
        argv.iter().map(|arg| (*arg).to_owned()).collect(),
        PathBuf::from("/tmp"),
    )
    .with_session(session)
}

async fn invoke(agents: Agents, invocation: Invocation) -> Ran {
    let (out, err) = (Capture::default(), Capture::default());
    let code = AgentCommand::new(Arc::new(agents))
        .invoke(invocation, CommandIo::new(out.clone(), err.clone()))
        .await
        .unwrap();
    Ran {
        code,
        out: out.text(),
        err: err.text(),
    }
}

async fn ran(argv: &[&str], session: &Arc<impl SessionOps + 'static>) -> Ran {
    let session: Arc<dyn SessionOps> = Arc::clone(session) as _;
    invoke(agents(json!({}), Vec::new()), invocation(argv, session)).await
}

fn fake() -> Arc<FakeSession> {
    Arc::new(testing::fake(0))
}

/// Run `argv`, which waits on an agent, and end that agent with `end`.
async fn ran_until(argv: &[&str], end: impl FnOnce(&FakeAgent)) -> Ran {
    let session = fake();
    let ending = async {
        loop {
            if let Some(agent) = session.started_agents().first() {
                break end(agent);
            }
            tokio::task::yield_now().await;
        }
    };
    let (ran, ()) = tokio::join!(ran(argv, &session), ending);
    ran
}

#[test]
fn it_is_offered_to_a_read_only_session_and_says_what_the_spec_asks_of_it() {
    let command = AgentCommand::new(Arc::new(agents(json!({}), Vec::new())));
    assert!(command.honors_read_only());
    assert!(!command.requires_owner());
    let spec = command.spec();
    assert_eq!(spec.name, "agent");
    assert!(spec.summary_words() <= 60);
    for hint in [
        "prefer `agent wake` over using `sleep`",
        "prefer `start` over `run` for most uses",
        "use `run` to pipe the answer into another command",
    ] {
        assert!(spec.summary.contains(hint), "{hint}");
    }
    let help = spec.help.split_whitespace().collect::<Vec<_>>().join(" ");
    for fact in [
        "usage: agent start [options] \"<task>\"",
        "Jobs and agents that an agent leaves running stop when it ends",
        "works in the directory of this session and can change the same files",
        "with `agent list` in a loop, keeps its place, so to wait, end the turn after `agent wake` or use `agent run`",
        "Prefer `agent wake` over `sleep`",
        "Prefer `agent start` over `agent run` for most uses. Use `agent run` to pipe the answer into another command.",
        "--max-cost <usd>",
        "4 when a limit ended it",
    ] {
        assert!(help.contains(fact), "{fact}");
    }
}

async fn effect(argv: &[&str]) -> CommandEffect {
    let argv: Vec<String> = argv.iter().map(|arg| (*arg).to_owned()).collect();
    let command = AgentCommand::new(Arc::new(agents(json!({}), Vec::new())));
    assert_eq!(command.starts(&argv), None, "{argv:?}");
    command.effect(&argv).await
}

#[tokio::test]
async fn following_and_stopping_agents_only_touches_the_session() {
    for argv in [
        vec!["list"],
        vec!["list", "--all", "--json"],
        vec!["transcript", "1"],
        vec!["transcript", "1.1", "--tail=2", "--full"],
        vec!["wake"],
        vec!["wake", "any"],
        vec!["wake", "2"],
        vec!["stop", "1", "2"],
        vec!["--help"],
        vec!["-h"],
        // Whether there is such an agent changes nothing about it.
        vec!["stop", "start"],
    ] {
        assert_eq!(effect(&argv).await, CommandEffect::Session, "{argv:?}");
    }
}

#[tokio::test]
async fn putting_a_model_to_work_acts() {
    for argv in [
        vec!["start", "Fix the parser"],
        vec!["run", "Fix the parser"],
        vec!["send", "1", "also this"],
        // The task comes on standard input, which nothing here has seen.
        vec!["start"],
        // Read-only keeps it from the project, and it still spends.
        vec!["run", "--read-only", "look around"],
        // Words that name another verb, where they are not one.
        vec!["start", "list"],
        vec!["run", "--", "--help"],
        vec!["send", "1", "stop"],
    ] {
        assert_eq!(effect(&argv).await, CommandEffect::Acts, "{argv:?}");
    }
}

#[tokio::test]
async fn a_line_that_cannot_be_read_acts_unless_it_names_a_verb_that_does_not() {
    for argv in [
        vec![],
        vec!["list", "--every"],
        vec!["wake", "1", "2"],
        vec!["stop"],
        vec!["transcript", "1", "--tail"],
    ] {
        assert_eq!(effect(&argv).await, CommandEffect::Session, "{argv:?}");
    }
    for argv in [
        vec!["start", "two", "tasks"],
        vec!["run", "--bogus", "t"],
        vec!["send", "1"],
        vec!["spawn"],
        vec!["LIST"],
        vec![""],
        vec!["--all", "list"],
    ] {
        assert_eq!(effect(&argv).await, CommandEffect::Acts, "{argv:?}");
    }
}

#[tokio::test]
async fn start_prints_the_id_and_hands_over_the_task() {
    let session = fake();
    let first = ran(&["start", "--name=parser", "Fix the parser"], &session).await;
    assert_eq!(
        (first.code, first.out.as_str()),
        (0, "1\n"),
        "{}",
        first.err
    );
    assert_eq!(first.err, "");
    let started = session.started_agents();
    assert_eq!(started[0].spec().task, "Fix the parser");
    assert_eq!(started[0].spec().label.as_deref(), Some("parser"));
    assert!(!started[0].spec().awaited);
    let second = ran(&["start", "--", "--name is a flag"], &session).await;
    assert_eq!(second.out, "2\n");
    assert_eq!(session.started_agents()[1].spec().task, "--name is a flag");
}

#[tokio::test]
async fn start_says_so_once_there_are_more_than_the_setting() {
    let session = fake();
    for _ in 0..4 {
        assert_eq!(ran(&["start", "t"], &session).await.err, "");
    }
    let fifth = ran(&["start", "t"], &session).await;
    assert_eq!((fifth.code, fifth.out.as_str()), (0, "5\n"));
    assert_eq!(
        fifth.err,
        "caution: 5 agents are running or queued; each adds its own context and cost\n"
    );
}

#[tokio::test]
async fn a_task_can_come_from_standard_input_and_the_argument_wins() {
    let session = fake();
    let from = |argv: &[&str], stdin: &[u8]| {
        invocation(argv, Arc::clone(&session) as _).with_stdin(stdin.to_vec())
    };
    let none = || agents(json!({}), Vec::new());
    assert_eq!(
        invoke(none(), from(&["start"], b"a \"long\"\ntask\n"))
            .await
            .code,
        0
    );
    assert_eq!(
        invoke(none(), from(&["start", "short"], b"other"))
            .await
            .code,
        0
    );
    let tasks: Vec<String> = session
        .started_agents()
        .iter()
        .map(|agent| agent.spec().task.clone())
        .collect();
    assert_eq!(tasks, ["a \"long\"\ntask", "short"]);
    let binary = invoke(none(), from(&["start"], &[0xff])).await;
    assert_eq!(binary.code, 2);
    assert!(binary.err.contains("not UTF-8"), "{}", binary.err);
}

#[tokio::test]
async fn a_start_that_cannot_be_read_or_is_refused_exits_2_and_starts_nothing() {
    let session = fake();
    for (argv, said) in [
        (vec!["start"], "an agent needs a task"),
        (vec!["start", " "], "an agent needs a task"),
        (vec!["start", "do", "this"], "put it in quotes"),
        (vec!["start", "--bogus", "t"], "unknown option --bogus"),
        (vec!["start", "-x", "t"], "unknown option -x"),
        (vec!["start", "--fork", "--model=a/b", "t"], "--fork keeps"),
        (
            vec!["run", "--worktree", "--read-only", "t"],
            "--worktree cannot",
        ),
        (
            vec!["start", "--agent=nobody", "t"],
            "no agent definition is called nobody",
        ),
    ] {
        let ran = ran(&argv, &session).await;
        assert_eq!((ran.code, ran.out.as_str()), (2, ""), "{argv:?}");
        assert!(
            ran.err.starts_with("agent: ") && ran.err.contains(said),
            "{}",
            ran.err
        );
    }
    assert!(session.started_agents().is_empty());
}

/// A list is a common way to open a task, and its first dash is no option.
#[tokio::test]
async fn a_task_that_starts_with_a_dash_is_a_task() {
    let session = fake();
    assert_eq!(ran(&["start", "- fix a\n- fix b"], &session).await.code, 0);
    assert_eq!(session.started_agents()[0].spec().task, "- fix a\n- fix b");
}

#[tokio::test]
async fn a_failure_that_is_not_a_refusal_exits_1() {
    for (error, code) in [
        (Error::Other("the log is full".to_owned()), 1),
        (Error::Invalid("sandbox.mode is none".to_owned()), 2),
        (Error::Locked("open elsewhere".to_owned()), 2),
    ] {
        let said = format!("agent: {}\n", error.message());
        let stage = Arc::new(Stage {
            fails: Some(error),
            ..Stage::default()
        });
        let ran = ran(&["start", "t"], &stage).await;
        assert_eq!((ran.code, ran.err), (code, said));
    }
}

#[tokio::test]
async fn run_waits_and_prints_the_answer() {
    let ran = ran_until(&["run", "say hi"], |agent| {
        assert!(agent.spec().awaited);
        agent.finish(AgentState::Finished, Some("hi\n"));
    })
    .await;
    assert_eq!(
        (ran.code, ran.out.as_str(), ran.err.as_str()),
        (0, "hi\n", "")
    );
}

#[tokio::test]
async fn run_keeps_what_servo_says_about_the_work_apart_from_the_answer() {
    let ran = ran_until(&["run", "--worktree", "t"], |agent| {
        agent.edit(|outcome| {
            outcome.notes = vec!["git cherry-pick a..b".to_owned()];
            outcome.files = vec!["src/lib.rs".to_owned(), "a\nb\u{1b}[2J".to_owned()];
        });
        agent.finish(AgentState::Finished, Some("done"));
    })
    .await;
    assert_eq!(
        (ran.out.as_str(), ran.err.as_str()),
        (
            "done\n",
            "git cherry-pick a..b\nFiles changed:\nsrc/lib.rs\na b\n"
        )
    );
}

#[tokio::test]
async fn what_was_found_at_the_start_is_said_apart_from_the_id_and_the_answer() {
    let copied = "Branch agents/work starts from a copy of hunter2, with 3 untracked files.";
    let shown = "Branch agents/work starts from a copy of [redacted], with 3 untracked files.\n";
    let stage = Arc::new(Stage {
        notes: vec![copied.to_owned()],
        agents: family().agents.clone(),
        ..Stage::default()
    });
    let started = ran(&["start", "--worktree", "t"], &stage).await;
    assert_eq!(
        (started.code, started.out.as_str(), started.err.as_str()),
        (0, "1\n", shown)
    );
    let waited = ran(&["run", "--worktree", "t"], &stage).await;
    assert!(waited.err.starts_with(shown), "{}", waited.err);
}

#[tokio::test]
async fn run_exits_by_how_its_agent_ended() {
    for (state, answer, code, said) in [
        (
            AgentState::Finished,
            None,
            0,
            "agent 1 finished without an answer",
        ),
        (AgentState::Failed, Some("half"), 1, "agent 1 failed: why"),
        (AgentState::Stopped, None, 1, "agent 1 was stopped: why"),
        (AgentState::Interrupted, None, 1, "agent 1 was cut off: why"),
        (
            AgentState::Limited,
            Some("half"),
            4,
            "agent 1 was stopped by a limit: why",
        ),
    ] {
        let ran = ran_until(&["run", "t"], |agent| {
            agent.edit(|outcome| {
                outcome.info.reason = (code != 0).then(|| "why".to_owned());
            });
            agent.finish(state, answer);
        })
        .await;
        assert_eq!(ran.code, code, "{state}");
        assert_eq!(ran.err, format!("agent: {said}\n"));
        assert_eq!(
            ran.out,
            answer.map_or_else(String::new, |said| format!("{said}\n"))
        );
    }
}

/// Counts the pauses that are held.
#[derive(Clone, Default)]
struct Clock(Arc<AtomicUsize>);

impl CallTimeout for Clock {
    fn pause(&self) -> Option<TimeoutPaused> {
        struct Held(Clock);
        impl Drop for Held {
            fn drop(&mut self) {
                self.0.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        self.0.fetch_add(1, Ordering::SeqCst);
        Some(TimeoutPaused::new(Held(self.clone())))
    }
}

#[tokio::test]
async fn the_calls_timeout_is_held_off_only_while_run_waits() {
    let session = fake();
    let clock = Clock::default();
    let call =
        invocation(&["run", "t"], Arc::clone(&session) as _).with_timeout(Arc::new(clock.clone()));
    let watching = async {
        while clock.0.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        session.started_agents()[0].finish(AgentState::Finished, Some("ok"));
    };
    let (ran, ()) = tokio::join!(invoke(agents(json!({}), Vec::new()), call), watching);
    assert_eq!(ran.code, 0);
    assert_eq!(clock.0.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn interrupting_run_stops_the_agent_it_waits_on() {
    let session = fake();
    let cancel = CancellationToken::new();
    let call = invocation(&["run", "t"], Arc::clone(&session) as _).with_cancel(cancel.clone());
    let interrupting = async {
        while session.started_agents().is_empty() {
            tokio::task::yield_now().await;
        }
        cancel.cancel();
    };
    let (ran, ()) = tokio::join!(invoke(agents(json!({}), Vec::new()), call), interrupting);
    assert_eq!(ran.code, 1);
    assert_eq!(
        ran.err,
        "agent: agent 1 was stopped because this call was interrupted\n"
    );
    let info = session.started_agents()[0].info().await;
    assert_eq!(info.state, AgentState::Stopped);
}

fn family() -> Arc<Stage> {
    let agent = |id: &str, state| AgentInfo::new(id, "work", "use hunter2", state);
    Arc::new(Stage {
        agents: vec![
            agent("1", AgentState::Running),
            agent("1.1", AgentState::Queued),
            agent("2", AgentState::Finished),
        ],
        ..Stage::default()
    })
}

#[tokio::test]
async fn list_shows_the_sessions_own_agents_and_all_adds_the_ones_below() {
    let ids = |out: &str| -> Vec<String> {
        out.lines()
            .map(|line| line.split('\t').next().unwrap().to_owned())
            .collect()
    };
    let own = ran(&["list"], &family()).await;
    assert_eq!(
        (own.code, ids(&own.out)),
        (0, vec!["1".to_owned(), "2".to_owned()])
    );
    let all = ran(&["list", "--all"], &family()).await;
    assert_eq!(ids(&all.out), ["1", "1.1", "2"]);
}

#[tokio::test]
async fn list_as_json_is_one_object_a_line_and_nothing_when_there_are_none() {
    let listed = ran(&["list", "--all", "--json"], &family()).await;
    let objects: Vec<Value> = listed
        .out
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(objects.len(), 3);
    assert_eq!(objects[1]["id"], "1.1");
    assert_eq!(objects[1]["task"], "use [redacted]");
    assert_eq!(ran(&["list", "--json"], &fake()).await.out, "");
    assert_eq!(ran(&["list"], &fake()).await.out, "no agents\n");
    assert_eq!(ran(&["list", "--every"], &fake()).await.code, 2);
}

#[tokio::test]
async fn send_says_what_the_message_did() {
    let session = fake();
    ran(&["start", "t"], &session).await;
    let agent = Arc::clone(&session.started_agents()[0]);
    let running = ran(&["send", "1", "also this"], &session).await;
    assert_eq!(running.code, 0);
    assert_eq!(
        running.out,
        "agent 1 is running; it reads the message at its next model request\n"
    );
    agent.finish(AgentState::Finished, None);
    let ended = ran(&["send", "1", "and this"], &session).await;
    assert_eq!(
        ended.out,
        "agent 1 had ended; the message starts a new turn\n"
    );
    assert_eq!(agent.sent(), ["also this", "and this"]);
    let queued = ran(&["send", "1", "m"], &family()).await;
    assert_eq!(
        queued.out,
        "agent 1 is queued; the message was added to its task\n"
    );
    agent.finish(AgentState::Limited, None);
    let refused = ran(&["send", "1", "again"], &session).await;
    assert_eq!(
        (refused.code, refused.err.as_str()),
        (2, "agent: its limit still holds\n")
    );
}

#[tokio::test]
async fn stop_takes_several_ids_and_leaves_an_ended_agent_as_it_is() {
    let session = fake();
    for _ in 0..2 {
        ran(&["start", "t"], &session).await;
    }
    session.started_agents()[1].finish(AgentState::Finished, None);
    let stopped = ran(&["stop", "1", "2"], &session).await;
    assert_eq!(
        (stopped.code, stopped.out.as_str()),
        (0, "agent 1 is stopped\nagent 2 is finished\n")
    );
}

#[tokio::test]
async fn wake_says_which_agents_have_to_end_before_a_turn_starts() {
    let agent = |id: &str, state| AgentInfo::new(id, "work", "t", state);
    let wakes = Arc::new(Mutex::new(Vec::new()));
    let session = Arc::new(Stage {
        agents: vec![
            agent("1", AgentState::Running),
            agent("1.1", AgentState::Running),
            agent("2", AgentState::Queued),
            agent("3", AgentState::Finished),
        ],
        wakes: Some(Arc::clone(&wakes)),
        ..Stage::default()
    });
    let all = BackgroundWake::AllOf(BackgroundKind::Agent);
    let both = "wake armed for agent 1, agent 2\n";
    for (argv, selector, said) in [
        (vec!["wake"], all.clone(), both),
        (vec!["wake", "all"], all, both),
        (
            vec!["wake", "any"],
            BackgroundWake::AnyOf(BackgroundKind::Agent),
            both,
        ),
        (
            vec!["wake", "2"],
            BackgroundWake::Job("2".to_owned()),
            "wake armed for agent 2\n",
        ),
        (
            vec!["wake", "3"],
            BackgroundWake::Job("3".to_owned()),
            "agent 3 is finished\n",
        ),
    ] {
        let ran = ran(&argv, &session).await;
        assert_eq!((ran.code, ran.out.as_str()), (0, said), "{argv:?}");
        assert_eq!(wakes.lock().unwrap().pop(), Some(selector), "{argv:?}");
    }
    for (id, said) in [
        ("9", "no agent is called 9"),
        ("1.1", "agent 1.1 reports to agent 1"),
    ] {
        let refused = ran(&["wake", id], &session).await;
        assert_eq!(refused.code, 2);
        assert!(refused.err.contains(said), "{}", refused.err);
        assert!(wakes.lock().unwrap().is_empty());
    }
    let idle = Arc::new(Stage {
        wakes: Some(wakes),
        ..Stage::default()
    });
    assert_eq!(ran(&["wake"], &idle).await.out, "no agents are running\n");
    let alone = ran(&["wake"], &family()).await;
    assert_eq!(alone.code, 1, "{}", alone.err);
}

#[tokio::test]
async fn one_unknown_id_stops_nothing() {
    let session = fake();
    ran(&["start", "t"], &session).await;
    let refused = ran(&["stop", "1", "9"], &session).await;
    assert_eq!(refused.code, 2);
    let info = session.started_agents()[0].info().await;
    assert_eq!(info.state, AgentState::Running);
}

#[tokio::test]
async fn an_unknown_id_is_refused_with_the_agents_there_are() {
    for argv in [
        vec!["send", "7", "m"],
        vec!["stop", "7"],
        vec!["transcript", "7"],
    ] {
        let ran = ran(&argv, &family()).await;
        assert_eq!(ran.code, 2, "{argv:?}");
        assert_eq!(
            ran.err,
            "agent: no agent is called 7; this session has 1 (work, running), 2 (work, finished)\n"
        );
    }
    assert_eq!(
        ran(&["stop", "7"], &fake()).await.err,
        "agent: no agent is called 7, and this session has none\n"
    );
}

#[tokio::test]
async fn transcript_reads_the_agents_log_and_scrubs_it() {
    let said = |seq: u64, text: &str| {
        event(
            seq,
            json!({"type": "user.message", "msg_id": format!("m{seq}"),
                   "content": [{"type": "text", "text": text}]}),
        )
    };
    let mut stage = Stage::clone(&family());
    stage.events = vec![said(1, "the key is hunter2"), said(2, "go on")];
    let stage = Arc::new(stage);
    let whole = ran(&["transcript", "1.1"], &stage).await;
    assert_eq!(whole.code, 0);
    assert_eq!(whole.out, "user: the key is [redacted]\n\nuser: go on\n");
    let tail = "[left out before this: 1 entry]\n\nuser: go on\n";
    for argv in [
        vec!["transcript", "1", "--tail", "1"],
        vec!["transcript", "--tail=1", "--full", "1"],
    ] {
        assert_eq!(ran(&argv, &stage).await.out, tail, "{argv:?}");
    }
    let unstarted = ran(&["transcript", "2"], &family()).await;
    assert_eq!(
        (unstarted.code, unstarted.out.as_str()),
        (0, "agent 2 has not started yet\n")
    );
}

#[tokio::test]
async fn a_call_that_cannot_be_read_prints_the_usage_and_exits_2() {
    for (argv, said) in [
        (vec![], "expected a subcommand"),
        (vec!["spawn"], "unknown subcommand spawn"),
        (vec!["send", "1"], "agent send takes an id and a message"),
        (
            vec!["send", "1", "a", "b"],
            "agent send takes an id and a message",
        ),
        (
            vec!["wake", "1", "2"],
            "agent wake takes all, any, or one id",
        ),
        (vec!["wake", "--all"], "unknown option --all"),
        (vec!["stop"], "stop needs the id of an agent"),
        (vec!["stop", "--all"], "unknown option --all"),
        (vec!["transcript"], "agent transcript needs the id"),
        (
            vec!["transcript", "1", "2"],
            "agent transcript takes one id",
        ),
        (
            vec!["transcript", "1", "--tail"],
            "--tail needs a whole number",
        ),
        (
            vec!["transcript", "1", "--tail=-1"],
            "--tail needs a whole number",
        ),
        (vec!["transcript", "1", "--all"], "unknown option --all"),
    ] {
        let ran = ran(&argv, &fake()).await;
        assert_eq!((ran.code, ran.out.as_str()), (2, ""), "{argv:?}");
        assert!(
            ran.err.contains(said) && ran.err.contains("usage: agent"),
            "{}",
            ran.err
        );
    }
}

#[tokio::test]
async fn outside_a_session_there_is_nothing_to_start_from() {
    let call = Invocation::new(vec!["list".to_owned()], PathBuf::from("/tmp"));
    let ran = invoke(agents(json!({}), Vec::new()), call).await;
    assert_eq!(
        (ran.code, ran.err.as_str()),
        (1, "agent: no session is hosting this command\n")
    );
}

#[tokio::test]
async fn a_definition_is_started_by_name() {
    let session = fake();
    let agents = agents(json!({}), vec![definition("reviewer")]);
    let call = invocation(
        &["start", "--agent", "reviewer", "t"],
        Arc::clone(&session) as _,
    );
    assert_eq!(invoke(agents, call).await.code, 0);
    let spec = session.started_agents()[0].spec().clone();
    assert_eq!(spec.instructions.as_deref(), Some("Work as reviewer."));
    assert_eq!(spec.definition.unwrap().name, "reviewer");
}
