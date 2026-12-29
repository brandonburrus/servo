//! Agents after Servo was killed: what a resume settles, what it tells the session and
//! when, and what an agent that is continued still is.

#![cfg(unix)]

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{
    COMMIT, Terminal, Workspace, asks, listed, runs, says, text, to, told, tool_result, wait_until,
};
use servo_agent_e2e::common::harness::Hosts;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::Reply;

/// Ends a command that started or continued agents once none of them has work left.
const UNTIL_DONE: &str = "while agent list --all | grep -Eq 'queued|running'; do sleep 0.05; done";

/// An answer the test does not wait for, because it kills Servo first.
fn never() -> Reply {
    Reply {
        delay_ms: 60_000,
        ..says("too late")
    }
}

/// How often `wanted` is in the messages of `request`.
fn count(request: &Value, wanted: &str) -> usize {
    request["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .map(|message| text(message).matches(wanted).count())
        .sum()
}

/// A repository whose session was killed while it had an agent of every kind: `quick`
/// had ended and its answer was not delivered, `builder` had uncommitted work in a
/// worktree, and `later` was queued. Gives how to resume the session too.
fn killed() -> (Workspace, String) {
    let workspace = Workspace::repo();
    // A terminal asks about a repository nobody has decided on.
    workspace.succeeds(&Mock::start(Vec::new()), &["trust", "grant"]);
    workspace.configure(&json!({"agents": {"max_running": 1}}));
    let command = format!(
        "agent start --name quick 'ask quickly'\n\
         {UNTIL_DONE}\n\
         agent start --worktree --name builder 'build it'\n\
         agent start --name later 'come last'\n\
         touch started; exec sleep 60"
    );
    let mock = Mock::start(vec![
        to("lead the work", runs(&command)),
        to("ask quickly", says("the quick answer")),
        to(
            "build it",
            runs("echo built > built.txt; echo changed >> README"),
        ),
        to("build it", never()),
    ]);
    let servo = workspace.spawn(&mock, &["run", "lead the work"]);
    wait_until("one agent works and one is queued", || {
        workspace.project.join("started").exists() && mock.requests_to("build it").len() == 2
    });
    servo.kill();
    assert_eq!(mock.received(), 4, "{:?}", mock.failures());
    let resume = format!("-r={}", workspace.session_of("lead the work"));
    (workspace, resume)
}

#[test]
fn a_crash_is_told_once_at_the_owners_next_turn_and_starts_nothing_again() {
    let (workspace, resume) = killed();
    let mock = Mock::start(vec![runs("agent list --json"), says("done")]);
    workspace.succeeds(&mock, &["run", &resume, "what happened"]);

    // Every request is the session's own: no agent went on by itself.
    let requests = mock.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(mock.requests_to("lead the work").len(), 2);

    let notice = told(&requests[0], "developer").pop().expect("a notice");
    for fact in [
        "- agent 1 (quick) finished\n",
        "- agent 2 (builder) was cut off when Servo exited",
        "because it has 2 files that are not committed.",
        "  To have it commit or discard them, run: agent send 2 MESSAGE",
        "- agent 3 (later) was cut off when Servo exited",
    ] {
        assert!(notice.contains(fact), "{fact:?} is not in {notice}");
    }
    assert!(!notice.contains("the quick answer"), "{notice}");
    let said = told(&requests[0], "user");
    let [first, second, answers] = said.as_slice() else {
        panic!("two messages of the owner and one with the answers: {said:?}");
    };
    assert_eq!([first, second], ["lead the work", "what happened"]);
    for id in 1..=3 {
        for mark in ["begins", "ends"] {
            let mark = format!("agent {id} {mark}]");
            assert_eq!(count(&requests[1], &mark), 1, "{mark}: {answers}");
        }
    }
    assert!(answers.contains("the quick answer"), "{answers}");
    assert!(
        answers.contains("Files not committed:\nREADME\nbuilt.txt"),
        "{answers}"
    );

    let result = tool_result(&requests[1]);
    let listed: Vec<(Value, Value)> = listed(&result)
        .into_iter()
        .map(|agent| (agent["id"].clone(), agent["state"].clone()))
        .collect();
    assert_eq!(
        listed,
        [
            (json!("1"), json!("finished")),
            (json!("2"), json!("interrupted")),
            (json!("3"), json!("interrupted")),
        ],
        "{result}"
    );
}

#[test]
fn a_session_opened_after_a_crash_says_nothing_until_the_owner_does() {
    let (workspace, _) = killed();
    let session = workspace.session_of("lead the work");
    let mock = Mock::start(vec![says("all settled")]);
    let mut terminal = workspace.terminal(&mock, &["session", "resume", &session]);
    // What a crash left is settled as the session opens, and that is all of it.
    let ended = |log: &[Value]| {
        log.iter()
            .filter(|record| record["type"] == "agent.ended")
            .count()
    };
    assert_eq!(ended(&workspace.log_of("lead the work")), 3);
    terminal.wait_for("lead the work");
    assert_eq!(mock.received(), 0);

    terminal.enter("what happened");
    terminal.wait_for("all settled");
    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    // Had it asked before the owner spoke, this would be the second request.
    assert_eq!(count(&requests[0], "what happened"), 1);
    assert_eq!(count(&requests[0], "the quick answer"), 1);
    assert_eq!(count(&requests[0], "agent 3 ends]"), 1);
}

#[test]
fn a_second_crash_neither_loses_nor_repeats_what_agents_answered() {
    let (workspace, resume) = killed();
    let session = workspace.session_of("lead the work");
    // Killed again with everything settled and nothing told.
    let mock = Mock::start(Vec::new());
    workspace
        .terminal(&mock, &["session", "resume", &session])
        .kill();
    assert_eq!(mock.received(), 0);

    // Killed once more with everything told and nothing answered.
    let mock = Mock::start(vec![never()]);
    let servo = workspace.spawn(&mock, &["run", &resume, "what happened"]);
    wait_until("the session asked", || mock.received() == 1);
    servo.kill();
    assert_eq!(count(&mock.requests()[0], "the quick answer"), 1);
    assert_eq!(count(&mock.requests()[0], "agent 2 ends]"), 1);

    let mock = Mock::start(vec![says("done")]);
    workspace.succeeds(&mock, &["run", &resume, "and now"]);
    let request = &mock.requests()[0];
    for once in ["the quick answer", "agent 2 ends]", "agent 3 ends]"] {
        assert_eq!(count(request, once), 1, "{once}");
    }
    let told = told(request, "user");
    assert_eq!(told.last().map(String::as_str), Some("and now"), "{told:?}");
}

#[test]
fn work_a_crash_cut_off_stays_in_its_worktree_as_it_was() {
    let (workspace, resume) = killed();
    let worktrees = |workspace: &Workspace| workspace.git(&["worktree", "list", "--porcelain"]);
    let before = worktrees(&workspace);
    let left = before
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .nth(1)
        .expect("the agent's worktree");
    let left = std::path::Path::new(left);
    assert_eq!(
        std::fs::read_to_string(left.join("built.txt")).expect("the agent's file"),
        "built\n"
    );
    let files =
        |workspace: &Workspace| workspace.git(&["ls-tree", "-r", "--name-only", "agents/builder"]);
    assert_eq!(files(&workspace), "README\n", "nothing is committed yet");

    let look = format!(
        "git -C {} status --porcelain; echo status $?",
        left.display()
    );
    let mock = Mock::start(vec![runs(&look), says("done")]);
    workspace.succeeds(&mock, &["run", &resume, "what happened"]);
    let result = tool_result(&mock.requests()[1]);
    assert!(
        result.ends_with("s\n M README\n?? built.txt\nstatus 0\n"),
        "{result}"
    );
    let answers = told(&mock.requests()[0], "user").pop().expect("answers");
    assert!(
        answers.contains("Files not committed:\nREADME\nbuilt.txt\n["),
        "{answers}"
    );

    // Nor does it go with the session.
    assert_eq!(worktrees(&workspace), before);
    assert_eq!(files(&workspace), "README\n");
    assert_eq!(
        std::fs::read_to_string(left.join("built.txt")).expect("the agent's file"),
        "built\n"
    );
    assert_eq!(
        std::fs::read_to_string(workspace.project.join("README")).expect("the owner's file"),
        "hello\n"
    );
}

#[test]
fn each_agent_a_crash_left_goes_on_when_it_is_sent_a_message() {
    let (workspace, resume) = killed();
    let command = format!(
        "agent send 1 'one more thing'; agent send 2 'finish it'; agent send 3 'start now'\n\
         {UNTIL_DONE}\n\
         agent list --json"
    );
    let mock = Mock::start(vec![
        to("ask quickly", says("the second answer")),
        to(
            "build it",
            runs(&format!(
                "cat built.txt README; echo done > rest.txt; {COMMIT}"
            )),
        ),
        to("build it", says("it is built")),
        to("come last", says("the late answer")),
        to("lead the work", runs(&command)),
        to("lead the work", says("done")),
    ]);
    workspace.succeeds(&mock, &["run", &resume, "carry on"]);

    // Each reads its new message under the conversation it had.
    for (task, message) in [("ask quickly", "one more thing"), ("build it", "finish it")] {
        let said = told(&mock.requests_to(task)[0], "user");
        assert_eq!(said, [task, message]);
    }
    // One that never ran still has its task to do.
    let said = told(&mock.requests_to("come last")[0], "user");
    assert_eq!(said, ["come last\n\nstart now"]);
    // The work a crash cut off is where it was, and the agent commits it now.
    let found = tool_result(&mock.requests_to("build it")[1]);
    assert!(found.ends_with("s\nbuilt\nhello\nchanged\n"), "{found}");
    for (file, text) in [("built.txt", "built\n"), ("rest.txt", "done\n")] {
        let at = format!("agents/builder:{file}");
        assert_eq!(workspace.git(&["show", &at]), text);
    }

    let asked = mock.requests_to("lead the work");
    let last = asked.last().expect("a last request");
    let result = tool_result(last);
    let listed: Vec<String> = listed(&result)
        .iter()
        .map(|agent| format!("{} {} {}", agent["id"], agent["label"], agent["state"]))
        .collect();
    assert_eq!(
        listed,
        [
            r#""1" "quick" "finished""#,
            r#""2" "builder" "finished""#,
            r#""3" "later" "finished""#,
        ],
        "{result}"
    );
    for answer in [
        "the quick answer",
        "the second answer",
        "it is built",
        "the late answer",
    ] {
        assert_eq!(count(last, answer), 1, "{answer}");
    }
}

#[test]
fn one_a_crash_kept_from_starting_still_starts_from_the_files_it_was_given() {
    let workspace = Workspace::repo();
    workspace.configure(&json!({"agents": {"max_running": 1}}));
    let command = "echo draft > draft.txt\n\
                   agent start 'hold the slot'\n\
                   agent start --worktree --name later 'come last'\n\
                   echo changed > draft.txt; exec sleep 60";
    let mock = Mock::start(vec![
        to("lead the work", runs(command)),
        to("hold the slot", never()),
    ]);
    let servo = workspace.spawn(&mock, &["run", "lead the work"]);
    let draft = workspace.project.join("draft.txt");
    wait_until("the files changed after the start", || {
        std::fs::read_to_string(&draft).is_ok_and(|text| text == "changed\n")
            && mock.received() == 2
    });
    servo.kill();

    let command = format!("agent send 2 'start now'\n{UNTIL_DONE}");
    let mock = Mock::start(vec![
        to("lead the work", runs(&command)),
        to("lead the work", says("done")),
        to(
            "come last",
            runs("cat draft.txt; git branch --show-current"),
        ),
        to("come last", says("looked")),
    ]);
    let resume = format!("-r={}", workspace.session_of("lead the work"));
    workspace.succeeds(&mock, &["run", &resume, "carry on"]);
    let result = tool_result(&mock.requests_to("come last")[1]);
    assert!(result.ends_with("s\ndraft\nagents/later\n"), "{result}");
}

#[test]
fn a_continued_agent_keeps_what_it_was_started_with_when_its_definition_was_widened() {
    let workspace = Workspace::new();
    workspace.define(
        "helper",
        "commands: [job]\nlimits: { requests: 3 }\n",
        "Always be brief.",
    );
    let mock = Mock::start(vec![
        to(
            "lead the work",
            runs("agent start --agent helper 'look around'; exec sleep 60"),
        ),
        to("look around", never()),
    ]);
    let servo = workspace.spawn(&mock, &["run", "lead the work"]);
    wait_until("the agent works", || {
        mock.requests_to("look around").len() == 1
    });
    servo.kill();

    workspace.define(
        "helper",
        "commands: ['*']\nlimits: { requests: 100 }\n",
        "Do whatever you like.",
    );
    let command = format!("agent send 1 'go on'\n{UNTIL_DONE}\nagent list --json");
    let mut replies = vec![
        to("lead the work", runs(&command)),
        to("lead the work", says("done")),
        to("look around", runs("job list; context; echo code $?")),
    ];
    replies.extend((0..5).map(|_| to("look around", runs("true"))));
    let mock = Mock::start(replies);
    let resume = format!("-r={}", workspace.session_of("lead the work"));
    workspace.succeeds(&mock, &["run", &resume, "carry on"]);

    let agent = mock.requests_to("look around");
    let prompt = &told(&agent[0], "system")[0];
    assert!(prompt.contains("Always be brief."), "{prompt}");
    assert!(!prompt.contains("Do whatever you like."), "{prompt}");
    assert!(prompt.contains("\n- job: "), "{prompt}");
    for withheld in ["agent", "context"] {
        assert!(!prompt.contains(&format!("\n- {withheld}: ")), "{prompt}");
    }
    let result = tool_result(&agent[1]);
    assert!(result.ends_with("code 127\n"), "{result}");
    // The request the crash cut off counts, so two of its three were left.
    assert_eq!(agent.len(), 2);

    let result = tool_result(mock.requests_to("lead the work").last().expect("a request"));
    let listed = listed(&result);
    assert_eq!(listed[0]["id"], "1", "{result}");
    assert_eq!(listed[0]["definition"], "helper", "{result}");
    assert_eq!(listed[0]["depth"], 1, "{result}");
    assert_eq!(listed[0]["state"], "limited", "{result}");
    assert_eq!(listed[0]["limits"]["requests"], 3, "{result}");
}

#[test]
#[cfg(target_os = "macos")]
fn a_continued_agent_is_still_read_only_when_its_definition_no_longer_is() {
    let workspace = Workspace::new();
    workspace.define("reader", "read_only: true\n", "Read.");
    let mock = Mock::start(vec![
        to(
            "lead the work",
            runs("agent start --agent reader 'look around'; exec sleep 60"),
        ),
        to("look around", never()),
    ]);
    let servo = workspace.spawn(&mock, &["run", "lead the work"]);
    wait_until("the agent works", || {
        mock.requests_to("look around").len() == 1
    });
    servo.kill();

    workspace.define("reader", "", "Write.");
    let command = format!("agent send 1 'go on'\n{UNTIL_DONE}\nagent list --json");
    let mock = Mock::start(vec![
        to("lead the work", runs(&command)),
        to("lead the work", says("done")),
        to("look around", runs("echo no > written; echo code $?")),
        to("look around", says("looked")),
    ]);
    let resume = format!("-r={}", workspace.session_of("lead the work"));
    workspace.succeeds(&mock, &["run", &resume, "carry on"]);

    let result = tool_result(&mock.requests_to("look around")[1]);
    assert!(result.contains("Operation not permitted"), "{result}");
    assert!(result.ends_with("code 1\n"), "{result}");
    assert!(!workspace.project.join("written").exists());
    let result = tool_result(mock.requests_to("lead the work").last().expect("a request"));
    let listed = listed(&result);
    assert_eq!(listed[0]["read_only"], true, "{result}");
    assert_eq!(listed[0]["enforced"], true, "{result}");
}

#[test]
fn an_agents_own_agents_are_settled_too_and_are_as_deep_as_before() {
    let workspace = Workspace::new();
    let mock = Mock::start(vec![
        to(
            "lead the work",
            runs("agent start 'dig here'; exec sleep 60"),
        ),
        to("dig here", runs("agent start 'dig below'; exec sleep 60")),
        to("dig below", never()),
    ]);
    let servo = workspace.spawn(&mock, &["run", "lead the work"]);
    wait_until("the agent's agent works", || {
        mock.requests_to("dig below").len() == 1
    });
    servo.kill();

    let command = format!(
        "agent list --all --json\necho then\nagent send 1 'dig on'\n{UNTIL_DONE}\n\
         agent list --all --json"
    );
    let below = format!("agent send 1 'deeper'\n{UNTIL_DONE}");
    let mock = Mock::start(vec![
        to("lead the work", runs(&command)),
        to("lead the work", says("done")),
        to("dig here", runs(&below)),
        to("dig here", says("dug here")),
        to("dig below", says("dug below")),
    ]);
    let resume = format!("-r={}", workspace.session_of("lead the work"));
    workspace.succeeds(&mock, &["run", &resume, "carry on"]);

    let result = tool_result(mock.requests_to("lead the work").last().expect("a request"));
    let (before, after) = result.split_once("then\n").expect("two lists");
    for (printed, state) in [(before, "interrupted"), (after, "finished")] {
        let listed: Vec<(Value, Value, Value)> = listed(printed)
            .into_iter()
            .map(|agent| {
                (
                    agent["id"].clone(),
                    agent["depth"].clone(),
                    agent["state"].clone(),
                )
            })
            .collect();
        assert_eq!(
            listed,
            [
                (json!("1"), json!(1), json!(state)),
                (json!("1.1"), json!(2), json!(state)),
            ],
            "{result}"
        );
    }

    let agent = mock.requests_to("dig here");
    assert_eq!(count(&agent[0], "agent 1 (agent) was cut off"), 1);
    assert_eq!(count(&agent[1], "agent 1 (agent) was cut off"), 1);
    assert_eq!(count(&agent[1], "dug below"), 1);
    // The deepest an agent may be, so it is still offered no agents of its own.
    let offers = |request: &Value| told(request, "system")[0].contains("\n- agent: ");
    assert!(offers(&agent[0]));
    assert!(!offers(&mock.requests_to("dig below")[0]));
}

#[test]
fn an_agent_its_session_was_waiting_for_is_told_of_after_a_crash() {
    let workspace = Workspace::new();
    let mock = Mock::start(vec![
        to("lead the work", asks("ask 'dig here'")),
        to("dig here", never()),
    ]);
    let servo = workspace.spawn(&mock, &["run", "lead the work"]);
    wait_until("the agent works", || mock.received() == 2);
    servo.kill();

    let mock = Mock::start(vec![says("done"), says("done")]);
    let resume = format!("-r={}", workspace.session_of("lead the work"));
    workspace.succeeds(&mock, &["run", &resume, "what happened"]);
    workspace.succeeds(&mock, &["run", &resume, "and now"]);
    let requests = mock.requests();
    assert_eq!(requests.len(), 2);
    for request in &requests {
        assert_eq!(count(request, "agent 1 (agent) was cut off"), 1);
        assert_eq!(count(request, "agent 1 ends]"), 1);
    }
}

#[test]
fn an_undelivered_result_still_names_the_branch_its_work_is_on() {
    let workspace = Workspace::repo();
    let command = format!(
        "agent start --worktree --name builder 'build it'\n{UNTIL_DONE}\ntouch ended; exec sleep 60"
    );
    let mock = Mock::start(vec![
        to("lead the work", runs(&command)),
        to(
            "build it",
            runs(&format!("echo built > built.txt; {COMMIT}")),
        ),
        to("build it", says("it is built")),
    ]);
    let servo = workspace.spawn(&mock, &["run", "lead the work"]);
    wait_until("the agent ended", || {
        workspace.project.join("ended").exists()
    });
    servo.kill();

    let mock = Mock::start(vec![says("done")]);
    let resume = format!("-r={}", workspace.session_of("lead the work"));
    workspace.succeeds(&mock, &["run", &resume, "what happened"]);
    let request = &mock.requests()[0];
    let notice = told(request, "developer").pop().expect("a notice");
    assert!(notice.contains("agent 1 (builder) finished"), "{notice}");
    assert!(
        notice.contains("Its work is on branch agents/builder: 1 commit and 1 changed file."),
        "{notice}"
    );
    assert!(notice.contains(" cherry-pick "), "{notice}");
    let answers = told(request, "user").pop().expect("the answers");
    assert!(answers.contains("it is built"), "{answers}");
    assert!(answers.contains("Files changed:\nbuilt.txt"), "{answers}");
}

#[test]
fn a_fork_of_the_session_has_none_of_its_agents() {
    let workspace = Workspace::new();
    let mock = Mock::start(vec![
        to("lead the work", runs("agent start 'dig here'")),
        to("lead the work", says("waiting for it")),
        to("dig here", never()),
    ]);
    let servo = workspace.spawn(&mock, &["run", "--json", "lead the work"]);
    // The turn is over and its agent works, so what is copied names the agent.
    wait_until("the turn ended", || {
        mock.received() == 3
            && workspace
                .logs()
                .iter()
                .flatten()
                .any(|record| record["type"] == "turn.finished")
    });
    servo.kill();

    let mock = Mock::start(vec![
        runs("agent list; agent send 1 'dig on'; echo code $?"),
        says("done"),
    ]);
    let session = workspace.session_of("lead the work");
    let forked = workspace.succeeds(&mock, &["session", "fork", &session]);
    let printed = String::from_utf8_lossy(&forked.stdout);
    let fork = printed
        .lines()
        .find_map(|line| line.strip_prefix("Resume with: servo session resume "))
        .unwrap_or_else(|| panic!("the fork is named: {printed}"));
    workspace.succeeds(&mock, &["run", &format!("-r={fork}"), "another way"]);

    let requests = mock.requests();
    assert_eq!(told(&requests[0], "user"), ["lead the work", "another way"]);
    assert_eq!(count(&requests[1], "was cut off"), 0);
    let result = tool_result(&requests[1]);
    assert!(
        result.ends_with(
            "s\nno agents\nagent: no agent is called 1, and this session has none\ncode 2\n"
        ),
        "{result}"
    );

    // The session it was copied from still has the agent, and is still told of it.
    let mock = Mock::start(vec![says("done")]);
    workspace.succeeds(&mock, &["run", &format!("-r={session}"), "what happened"]);
    assert_eq!(count(&mock.requests()[0], "agent 1 (agent) was cut off"), 1);
}

#[test]
fn a_message_to_an_agent_that_is_open_elsewhere_names_the_process_that_has_it() {
    let workspace = Workspace::new();
    let mock = Mock::start(vec![
        to("lead the work", asks("ask 'dig here'")),
        to("dig here", says("dug")),
        to("lead the work", says("done")),
    ]);
    workspace.succeeds(&mock, &["run", "lead the work"]);
    let agent = workspace.session_of("dig here");
    let resume = format!("-r={}", workspace.session_of("lead the work"));

    let by_hand = Mock::start(vec![never()]);
    let other = workspace.spawn(&by_hand, &["run", &format!("-r={agent}"), "by hand"]);
    wait_until("the agent is open", || by_hand.received() == 1);
    let mock = Mock::start(vec![
        runs("agent send 1 'dig on'; echo code $?; agent list --json"),
        says("done"),
    ]);
    workspace.succeeds(&mock, &["run", &resume, "carry on"]);
    let result = tool_result(&mock.requests()[1]);
    let said = format!(
        "session {agent} is open in another servo process (pid {})",
        other.pid()
    );
    assert!(result.contains(&said), "{result}");
    assert!(result.contains("\ncode 2\n"), "{result}");
    assert_eq!(listed(&result)[0]["state"], "finished", "{result}");
    assert_eq!(mock.received(), 2);
}

#[test]
fn resuming_an_agent_that_runs_opens_the_session_it_runs_in_at_the_agent() {
    let workspace = Workspace::repo();
    workspace.succeeds(&Mock::start(Vec::new()), &["trust", "grant"]);
    let mock = Mock::start(vec![
        to(
            "lead the work",
            runs(&format!("agent start 'dig here'\n{UNTIL_DONE}")),
        ),
        to("dig here", never()),
    ]);
    // Its host goes on by itself, so this ends it with the test.
    let command = workspace.command(&mock);
    let env: Vec<_> = command
        .get_envs()
        .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned())))
        .collect();
    let of = |wanted: &str| env.iter().find(|(name, _)| name == wanted);
    let _hosts = Hosts::of(|name| of(name).map(|(_, value)| value.clone()));
    workspace.succeeds(&mock, &["run", "--detach", "lead the work"]);
    wait_until("the agent works", || {
        mock.requests_to("dig here").len() == 1
    });
    let top = workspace.session_of("lead the work");
    let agent = workspace.session_of("dig here");

    // Its conversation, over the session it runs in.
    let mut resume = workspace.command(&mock);
    resume.args(["session", "resume", &agent]);
    let mut terminal = Terminal::start(&resume);
    terminal.wait_for("dig here");
    terminal.wait_for("Esc Back");
    assert!(
        !terminal.text().contains("lead the work"),
        "{}",
        terminal.text()
    );
    terminal.press("\x1b");
    terminal.wait_for("Esc Close");
    terminal.press("\x1b");
    terminal.wait_for("lead the work");
    // From in there it is no other session to go to.
    terminal.enter(&format!("/resume {agent}"));
    terminal.wait_for("is an agent that runs in session");
    terminal.enter("/detach");
    terminal.wait_to_end();
    let said = terminal.text().replace('\n', "");
    assert!(
        said.contains(&format!("servo session resume {top}")),
        "{said}"
    );

    // A model that is asked for with it is not put on the session it runs in.
    let mut resume = workspace.command(&mock);
    resume.args(["-r", &agent, "-m", "mock/other"]);
    let mut terminal = Terminal::start(&resume);
    terminal.wait_for(&format!("Hint: servo session resume {top}"));
    terminal.wait_to_end();
}
