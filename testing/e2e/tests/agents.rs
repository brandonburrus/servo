//! The `agent` command through a real `servo run`: the model starts an agent from
//! bash, the agent works in a session of its own, and its answer comes back.

#![cfg(unix)]

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Output, Stdio};

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{
    Workspace, after, kinds, messages, never, offers, runs, runs_within, says, stderr, text, to,
    told, tool_result, wait_until,
};
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::Reply;

/// `servo <args>` where the user has one agent definition.
fn servo(mock: &Mock, args: &[&str]) -> Output {
    helped("").succeeds(mock, args)
}

/// A workspace whose user has the definition `helper`, with more `fields`.
fn helped(fields: &str) -> Workspace {
    let workspace = Workspace::new();
    workspace.define("helper", fields, "Always be brief.");
    workspace
}

#[test]
fn run_prints_the_agents_answer_where_the_command_was_called() {
    let mock = Mock::start(vec![
        runs("agent run 'say hi'"),
        says("hi from the agent"),
        says("done"),
    ]);
    let output = servo(&mock, &["run", "greet me"]);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "done\n");

    let requests = mock.requests();
    assert_eq!(requests.len(), 3);
    let agent = messages(&requests[1]);
    assert_eq!(text(agent.last().expect("a task")), "say hi");
    assert!(
        !agent
            .iter()
            .any(|message| text(message).contains("greet me")),
        "a fresh agent knows only its task: {agent:?}"
    );
    let result = tool_result(&requests[2]);
    assert!(result.starts_with("exit=0 "), "{result}");
    assert!(result.ends_with("\nhi from the agent\n"), "{result}");
}

#[test]
fn a_started_agent_is_listed_and_its_answer_reaches_the_session() {
    // The loop only makes the order of the requests certain: the session asks again
    // once the agent has its answer.
    let command = "agent start --name greeter 'say hi'\n\
                   until agent list | grep -q finished; do sleep 0.05; done\n\
                   agent list --json\n\
                   agent transcript 1";
    let mock = Mock::start(vec![runs(command), says("hi from the agent"), says("done")]);
    servo(&mock, &["run", "greet me"]);

    let requests = mock.requests();
    assert_eq!(requests.len(), 3);
    let result = tool_result(&requests[2]);
    let mut lines = result.lines().skip(1);
    assert_eq!(lines.next(), Some("1"), "{result}");
    let listed: Value = serde_json::from_str(lines.next().expect("a list")).expect("an object");
    assert_eq!(listed["id"], "1");
    assert_eq!(listed["label"], "greeter");
    assert_eq!(listed["state"], "finished");
    assert_eq!(listed["requests"], 1);
    let transcript: Vec<&str> = lines.collect();
    assert_eq!(
        transcript,
        ["user: say hi", "", "agent: hi from the agent"],
        "{result}"
    );
    let delivered = messages(&requests[2])
        .iter()
        .any(|message| message["role"] == "user" && text(message).contains("hi from the agent"));
    assert!(delivered, "{:?}", requests[2]);
}

#[test]
fn a_definition_is_offered_by_name_and_an_unknown_one_is_refused() {
    let mock = Mock::start(vec![
        runs("agent start --agent nobody hi; echo code $?; agent run --agent helper hi"),
        says("hi"),
        says("done"),
    ]);
    servo(&mock, &["run", "greet me"]);

    let requests = mock.requests();
    assert_eq!(requests.len(), 3);
    let prompt = |request: &Value| text(&messages(request)[0]);
    assert!(
        prompt(&requests[0]).contains("- helper: The helper definition."),
        "{}",
        prompt(&requests[0])
    );
    assert!(!prompt(&requests[0]).contains("Always be brief."));
    assert!(prompt(&requests[1]).contains("Always be brief."));
    let result = tool_result(&requests[2]);
    assert!(
        result.contains("agent: no agent definition is called nobody; there is helper\ncode 2\n"),
        "{result}"
    );
    assert!(result.ends_with("\nhi\n"), "{result}");
}

/// The commands the system prompt of `request` lists.
fn offered(request: &Value) -> Vec<String> {
    let prompt = text(&messages(request)[0]);
    ["agent", "job", "context", "skill"]
        .into_iter()
        .filter(|name| prompt.contains(&format!("\n- {name}: ")))
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_whole_run_follows_a_definition() {
    let mock = Mock::start(vec![runs("job list; echo code $?"), says("done")]);
    let fields = "model: mock/other\ncommands: [job]\nlimits: { requests: 2 }\n";
    let output = helped(fields).servo(&mock, &["run", "--agent", "helper", "greet me"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "done\n");

    let requests = mock.requests();
    let prompt = text(&messages(&requests[0])[0]);
    assert!(prompt.contains("Always be brief."), "{prompt}");
    assert!(!prompt.contains("You are an agent."), "{prompt}");
    assert_eq!(offered(&requests[0]), ["job"], "{prompt}");
    assert_eq!(requests[0]["model"], "other");
    let result = tool_result(&requests[1]);
    assert!(result.contains("code 0\n"), "{result}");
}

#[test]
fn the_limit_of_a_definition_ends_the_run_it_is_for() {
    let mock = Mock::start(vec![runs("true"), says("never sent")]);
    let fields = "limits: { requests: 1 }\n";
    let output = helped(fields).servo(&mock, &["run", "--agent", "helper", "greet me"]);
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    assert_eq!(mock.requests().len(), 1);
}

#[test]
fn a_definition_nobody_has_and_one_nothing_can_enforce_start_nothing() {
    for (fields, name, said) in [
        (
            "",
            "nobody",
            "no agent definition is called nobody; there is helper",
        ),
        (
            "read_only: true\n",
            "helper",
            "sandbox.mode is none, which cannot keep",
        ),
    ] {
        let mock = Mock::start(Vec::new());
        let args = [
            "-c",
            "sandbox.mode=none",
            "run",
            "--agent",
            name,
            "greet me",
        ];
        let output = helped(fields).servo(&mock, &args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(said), "{stderr}");
        assert_eq!(mock.requests().len(), 0);
    }
}

#[test]
fn the_plugin_is_listed_with_what_it_adds() {
    let mock = Mock::start(Vec::new());
    let output = servo(&mock, &["plugin", "ls", "--json"]);
    let listed = String::from_utf8_lossy(&output.stdout);
    let agents: Value = listed
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("an object"))
        .find(|row| row["id"] == "agents")
        .expect("the agents plugin");
    assert_eq!(agents["enabled"], true);
    assert_eq!(agents["commands"], json!(["agent"]));
    assert_eq!(agents["slash_commands"], json!(["agents"]));
}

#[test]
fn a_session_with_the_plugin_disabled_has_no_agents_and_reads_no_definitions() {
    let workspace = helped("");
    workspace.configure(&json!({"agents": {"disabled": true}}));
    let mock = Mock::start(vec![says("done")]);
    workspace.succeeds(&mock, &["run", "greet me"]);
    let request = &mock.requests()[0];
    assert!(!offers(request, "agent"), "{request}");
    assert!(offers(request, "job"), "{request}");
    let prompt = text(&messages(request)[0]);
    assert!(!prompt.contains("The helper definition."), "{prompt}");

    let output = workspace.servo(&mock, &["run", "--agent", "helper", "greet me"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        stderr(&output).contains("the agents plugin is disabled"),
        "{output:?}"
    );
    assert_eq!(mock.requests().len(), 1);
}

/// What Servo itself last said to the session that sent `request`.
fn facts(request: &Value) -> String {
    told(request, "developer").pop().unwrap_or_default()
}

/// The last request of the session that was asked to `greet me`.
fn last_of_the_parent(mock: &Mock) -> Value {
    mock.requests_to("greet me").pop().expect("a request")
}

/// `servo run "greet me"`, with its output to read as it comes.
fn spawned(workspace: &Workspace, mock: &Mock) -> Child {
    workspace
        .command(mock)
        .args(["run", "greet me"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("servo starts")
}

/// The same, interrupted once `mock` has had `count` requests.
fn interrupted_at(count: usize, workspace: &Workspace, mock: &Mock) -> Output {
    let run = spawned(workspace, mock);
    wait_until("the request to interrupt at", || mock.received() >= count);
    let sent = Command::new("kill")
        .args(["-INT", &run.id().to_string()])
        .status()
        .expect("kill runs");
    assert!(sent.success());
    run.wait_with_output().expect("servo exits")
}

/// How the log of the session asked to `greet me` says its agents ended.
fn endings(workspace: &Workspace) -> Vec<Value> {
    workspace
        .log_of("greet me")
        .into_iter()
        .filter(|record| record["type"] == "agent.ended")
        .collect()
}

#[test]
fn two_started_agents_each_report_back() {
    // The second answer waits until the first has been read, so each is delivered by
    // itself.
    let mock = Mock::start(vec![
        runs("agent start --name one 'count the apples'\nagent start --name two 'count the pears'"),
        says("waiting"),
        says("one is in"),
        says("both are in"),
        to("count the apples", after(4, says("four apples"))),
        to("count the pears", after(5, says("two pears"))),
    ]);
    servo(&mock, &["run", "greet me"]);

    assert_eq!(mock.requests().len(), 6);
    let last = last_of_the_parent(&mock);
    let heard = told(&last, "user");
    assert_eq!(heard.len(), 3, "{heard:?}");
    assert!(heard[1].contains("\nfour apples\n"), "{heard:?}");
    assert!(heard[2].contains("\ntwo pears\n"), "{heard:?}");
    let said = told(&last, "developer").join("\n");
    assert!(
        said.contains("agent 1 (one) finished after 1 request"),
        "{said}"
    );
    assert!(
        said.contains("agent 2 (two) finished after 1 request"),
        "{said}"
    );
}

#[test]
fn run_outlasts_the_timeout_of_the_call_it_is_in() {
    let mock = Mock::start(vec![
        runs_within(1, "agent run 'take your time'"),
        to(
            "take your time",
            Reply {
                delay_ms: 1_500,
                ..says("worth the wait")
            },
        ),
        runs_within(1, "sleep 5"),
        says("done"),
    ]);
    servo(&mock, &["run", "greet me"]);

    let results = told(&last_of_the_parent(&mock), "tool");
    assert!(results[0].starts_with("exit=0 "), "{results:?}");
    assert!(results[0].ends_with("\nworth the wait\n"), "{results:?}");
    // The same timeout does end a call that only takes long.
    assert!(results[1].contains(" timeout "), "{results:?}");
}

#[test]
fn run_delivers_nothing_besides_its_output() {
    let mock = Mock::start(vec![
        runs("agent run 'say hi'"),
        to("say hi", says("hi from the agent")),
        says("done"),
    ]);
    let workspace = Workspace::new();
    let output = workspace.succeeds(&mock, &["run", "greet me"]);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "done\n");

    let last = last_of_the_parent(&mock);
    assert!(tool_result(&last).ends_with("\nhi from the agent\n"));
    assert_eq!(told(&last, "user"), ["greet me"]);
    assert!(!facts(&last).contains("agent 1"), "{}", facts(&last));
    let ended = endings(&workspace);
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0]["reported"], true);
    assert!(!kinds(&workspace.log_of("greet me")).contains(&"agent.report"));
}

#[test]
fn run_exits_4_when_a_limit_ended_its_agent() {
    let mock = Mock::start(vec![
        runs("agent run --max-requests 1 'count to ten'; echo code $?"),
        to("count to ten", runs("true")),
        says("done"),
    ]);
    servo(&mock, &["run", "greet me"]);

    assert_eq!(mock.requests_to("count to ten").len(), 1);
    let result = tool_result(&last_of_the_parent(&mock));
    assert!(
        result.contains("\nagent: agent 1 was stopped by a limit: "),
        "{result}"
    );
    assert!(result.ends_with("\ncode 4\n"), "{result}");
}

#[test]
fn a_task_can_come_from_standard_input_and_has_to_say_something() {
    let command = "agent run <<'TASK'\n\
                   say \"hi\" & 'bye'\n\
                   TASK\n\
                   echo ' ' | agent run; echo code $?";
    let mock = Mock::start(vec![runs(command), says("hi and bye"), says("done")]);
    servo(&mock, &["run", "greet me"]);

    let requests = mock.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(told(&requests[1], "user"), ["say \"hi\" & 'bye'"]);
    let result = tool_result(&requests[2]);
    assert!(
        result.ends_with(
            "\nhi and bye\nagent: an agent needs a task, as one argument or on standard input\n\
             code 2\n"
        ),
        "{result}"
    );
}

#[test]
fn a_message_to_a_running_agent_reaches_its_next_request() {
    let mock = Mock::start(vec![
        runs("agent start 'sort the list'"),
        // Not before the agent has asked, or the message could join its first request.
        after(3, runs("agent send 1 'largest first'")),
        says("waiting"),
        says("done"),
        to("sort the list", after(4, runs("true"))),
        to("sort the list", says("9 5 1")),
    ]);
    servo(&mock, &["run", "greet me"]);

    let agent = mock.requests_to("sort the list");
    assert_eq!(agent.len(), 2);
    assert_eq!(told(&agent[0], "user"), ["sort the list"]);
    assert_eq!(told(&agent[1], "user"), ["sort the list", "largest first"]);
    let parent = last_of_the_parent(&mock);
    let sent = tool_result(&parent);
    assert!(
        sent.ends_with("\nagent 1 is running; it reads the message at its next model request\n"),
        "{sent}"
    );
    assert!(
        facts(&parent).contains("agent 1 (agent) finished after 2 requests"),
        "{}",
        facts(&parent)
    );
}

#[test]
fn a_message_to_a_finished_agent_continues_its_conversation() {
    let mock = Mock::start(vec![
        runs("agent start 'double seven'"),
        says("waiting"),
        runs("agent send 1 'once more'"),
        says("waiting again"),
        says("done"),
        to("double seven", after(3, says("14"))),
        to("double seven", after(6, says("28"))),
    ]);
    let workspace = Workspace::new();
    workspace.succeeds(&mock, &["run", "greet me"]);

    let agent = mock.requests_to("double seven");
    assert_eq!(agent.len(), 2);
    assert_eq!(told(&agent[1], "user"), ["double seven", "once more"]);
    assert_eq!(told(&agent[1], "assistant"), ["14"]);
    let parent = last_of_the_parent(&mock);
    let sent = tool_result(&parent);
    assert!(
        sent.ends_with("\nagent 1 had ended; the message starts a new turn\n"),
        "{sent}"
    );
    let heard = told(&parent, "user");
    assert_eq!(heard.len(), 3, "{heard:?}");
    assert!(heard[1].contains("\n14\n"), "{heard:?}");
    assert!(heard[2].contains("\n28\n"), "{heard:?}");
    assert_eq!(workspace.logs().len(), 2, "it goes on in the same session");
}

#[test]
fn a_failed_agent_says_why_and_a_message_tries_again() {
    let refused = || Reply {
        status: Some(400),
        ..Reply::default()
    };
    let mock = Mock::start(vec![
        runs("agent run 'read the page'; echo code $?\nagent start 'read the book'"),
        says("waiting"),
        runs("agent send 2 'try again'"),
        says("waiting again"),
        says("done"),
        to("read the page", refused()),
        to("read the book", after(4, refused())),
        to("read the book", after(7, says("it is a novel"))),
    ]);
    servo(&mock, &["run", "greet me"]);

    let parent = last_of_the_parent(&mock);
    let ran = told(&parent, "tool").remove(0);
    assert!(ran.contains("\nagent: agent 1 failed: "), "{ran}");
    assert!(ran.contains("scenario failure"), "{ran}");
    assert!(ran.contains("\ncode 1\n"), "{ran}");
    let said = told(&parent, "developer").join("\n");
    assert!(said.contains("agent 2 (agent) failed after"), "{said}");
    assert!(said.contains("agent 2 (agent) finished after"), "{said}");
    let heard = told(&parent, "user");
    assert!(heard[1].contains("scenario failure"), "{heard:?}");
    assert!(heard[2].contains("\nit is a novel\n"), "{heard:?}");
}

#[test]
fn stopping_an_agent_stops_what_it_started_and_reports_nothing() {
    let command = "agent start --name outer 'the outer task'\n\
                   until [ -s inner.pid ]; do sleep 0.05; done\n\
                   kill -0 $(cat inner.pid) && echo alive\n\
                   agent stop 1\n\
                   kill -0 $(cat inner.pid) 2>/dev/null || echo gone\n\
                   agent list --all | cut -f 1-3";
    let mock = Mock::start(vec![
        runs(command),
        says("done"),
        to(
            "the outer task",
            runs("agent start --name inner 'the inner task'"),
        ),
        to("the outer task", says("waiting")),
        // Held until the outer one has ended its turn, so that what is stopped is an
        // agent that only waits.
        to(
            "the inner task",
            after(
                4,
                runs("echo $$ > pid && mv -f pid inner.pid && exec sleep 300"),
            ),
        ),
    ]);
    // With no sandbox, which would refuse to ask whether a process lives.
    let workspace = Workspace::new();
    workspace.succeeds(&mock, &["-c", "sandbox.mode=none", "run", "greet me"]);

    let last = last_of_the_parent(&mock);
    let result = tool_result(&last);
    let lines: Vec<&str> = result.lines().skip(1).collect();
    assert_eq!(
        lines,
        [
            "1",
            "alive",
            "agent 1 is stopped",
            "gone",
            "1\touter\tstopped",
            "1.1\tinner\tstopped",
        ]
    );
    assert_eq!(mock.requests().len(), 5, "nobody asked after the stop");
    assert_eq!(told(&last, "user"), ["greet me"]);
    assert!(!facts(&last).contains("agent 1"), "{}", facts(&last));
    let ended = endings(&workspace);
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0]["state"], "stopped");
}

#[test]
fn an_unknown_id_is_refused_with_the_ids_there_are() {
    let command = "agent start --name here 'stay busy'\n\
                   agent send 7 hello; echo code $?\n\
                   agent transcript 7; echo code $?\n\
                   agent stop 1 7; echo code $?\n\
                   agent list | grep -c -e queued -e running\n\
                   agent stop 1";
    let mock = Mock::start(vec![runs(command), says("done"), to("stay busy", never())]);
    servo(&mock, &["run", "greet me"]);

    let result = tool_result(&last_of_the_parent(&mock));
    let refusal = "agent: no agent is called 7; this session has 1 (here, ";
    assert_eq!(result.matches(refusal).count(), 3, "{result}");
    assert_eq!(result.matches("\ncode 2\n").count(), 3, "{result}");
    // One unknown id leaves the agents beside it alone.
    assert!(result.ends_with("\n1\nagent 1 is stopped\n"), "{result}");
}

#[test]
fn an_id_reaches_only_what_is_below_the_session_that_uses_it() {
    let command = "agent start --name neighbour 'stay busy'\n\
                   agent run 'the outer task'\n\
                   agent transcript 2.1\n\
                   agent stop 1";
    let from_below = "agent stop 2; echo code $?\n\
                      agent run 'the inner task'\n\
                      agent transcript 2; echo code $?";
    let mock = Mock::start(vec![
        runs(command),
        says("done"),
        to("stay busy", never()),
        to("the outer task", runs(from_below)),
        to("the outer task", says("outer answer")),
        to("the inner task", says("inner answer")),
    ]);
    servo(&mock, &["run", "greet me"]);

    let outer = mock.requests_to("the outer task").pop().expect("a request");
    let refused = tool_result(&outer);
    for said in [
        "agent: no agent is called 2, and this session has none\ncode 2\n",
        "agent: no agent is called 2; this session has 1 (agent, finished)\ncode 2\n",
    ] {
        assert!(refused.contains(said), "{refused}");
    }
    let result = tool_result(&last_of_the_parent(&mock));
    assert!(
        result.ends_with(
            "\nouter answer\nuser: the inner task\n\nagent: inner answer\nagent 1 is stopped\n"
        ),
        "{result}"
    );
}

#[test]
fn an_interrupt_stops_the_agent_a_run_waits_for() {
    let mock = Mock::start(vec![
        runs("agent run --name helper 'stay busy'"),
        to("stay busy", never()),
    ]);
    let workspace = Workspace::new();
    let output = interrupted_at(2, &workspace, &mock);
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let ended = endings(&workspace);
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0]["state"], "stopped");
}

#[test]
fn jobs_and_agents_share_one_set_of_ids() {
    let command = "job start --name server -- sleep 300\n\
                   agent start --name helper 'stay busy'\n\
                   job start --name watcher -- sleep 300\n\
                   agent start --name other 'stay busy too'\n\
                   echo; job list | cut -f 1,2,4\n\
                   echo; job list --only agents | cut -f 1,2,4\n\
                   echo; job list --only commands | cut -f 1,2,4\n\
                   echo; agent list | cut -f 1,2\n\
                   echo; agent stop 2 4";
    let mock = Mock::start(vec![
        runs(command),
        says("done"),
        to("stay busy", never()),
        to("stay busy", never()),
    ]);
    servo(&mock, &["run", "greet me"]);

    let result = tool_result(&last_of_the_parent(&mock));
    let sections: Vec<&str> = result.split("\n\n").collect();
    assert!(sections[0].ends_with("\n1\n2\n3\n4"), "{result}");
    assert_eq!(
        sections[1..5],
        [
            "1\tserver\tcommand\n2\thelper\tagent\n3\twatcher\tcommand\n4\tother\tagent",
            "2\thelper\tagent\n4\tother\tagent",
            "1\tserver\tcommand\n3\twatcher\tcommand",
            "2\thelper\n4\tother",
        ],
        "{result}"
    );
}

#[test]
fn killing_an_agent_as_a_job_stops_it_and_its_log_is_refused() {
    let command = "agent start --name helper 'stay busy'\n\
                   job logs 1; echo code $?\n\
                   job kill 1; echo code $?\n\
                   agent list | cut -f 1-3";
    let mock = Mock::start(vec![runs(command), says("done"), to("stay busy", never())]);
    servo(&mock, &["run", "greet me"]);

    let last = last_of_the_parent(&mock);
    let result = tool_result(&last);
    let lines: Vec<&str> = result.lines().skip(1).collect();
    assert_eq!(
        lines,
        [
            "1",
            "job: Invalid: job 1 is an agent, which has a conversation and not a log; read it \
             with agent transcript 1",
            "code 1",
            "stopped (the same as agent stop 1)",
            "code 0",
            "1\thelper\tstopped",
        ]
    );
    assert_eq!(told(&last, "user"), ["greet me"], "the stop was its own");
}

#[test]
fn a_wake_for_commands_does_not_wait_for_agents() {
    // The agent answers only once the wake has arrived.
    let mock = Mock::start(vec![
        runs(
            "wake all --only commands\n\
             agent start --name helper 'a long task'\n\
             wake all --only commands\n\
             job start --name quick -- sh -c 'until [ -e go ]; do sleep 0.05; done'\n\
             wake all --only commands && touch go",
        ),
        says("waiting"),
        says("woken"),
        says("done"),
        to("a long task", after(4, says("finally"))),
    ]);
    servo(&mock, &["run", "greet me"]);

    let last = last_of_the_parent(&mock);
    let result = tool_result(&last);
    let lines: Vec<&str> = result.lines().skip(1).collect();
    assert_eq!(
        lines,
        [
            "no background commands are running",
            "1",
            "no background commands are running",
            "2",
            "wake armed for 2",
        ]
    );
    let said = told(&last, "developer");
    let woken = said
        .iter()
        .position(|said| said.contains("\n- 2 (quick): exited 0 after "))
        .unwrap_or_else(|| panic!("{said:?}"));
    let answered = said
        .iter()
        .position(|said| said.contains("agent 1 (helper) finished"))
        .unwrap_or_else(|| panic!("{said:?}"));
    assert!(woken < answered, "{said:?}");
}

#[test]
fn a_wake_for_agents_does_not_wait_for_commands() {
    // The job outlives the run. The agent's answer is what wakes the session.
    let mock = Mock::start(vec![
        runs(
            "job start --name server -- sleep 300\n\
             wake any --only agents\n\
             agent start --name helper 'a short task'\n\
             wake all --only agents",
        ),
        says("waiting"),
        says("noted"),
        to("a short task", after(3, says("that was quick"))),
    ]);
    servo(&mock, &["run", "greet me"]);

    let last = last_of_the_parent(&mock);
    let result = tool_result(&last);
    let lines: Vec<&str> = result.lines().skip(1).collect();
    assert_eq!(
        lines,
        ["1", "no agents are running", "2", "wake armed for agent 2",]
    );
    let said = told(&last, "developer").join("\n");
    assert!(said.contains("agent 2 (helper) finished"), "{said}");
    assert!(!said.contains("asked to wake on"), "{said}");
}

#[test]
fn a_wake_on_all_agents_reads_their_answers_in_one_turn() {
    // The first answer is there a second before the other, and starts no turn by itself.
    let mock = Mock::start(vec![
        runs(
            "agent start --name first 'a short task'\n\
             agent start --name second 'a long task'\n\
             wake --only agents",
        ),
        says("waiting"),
        says("noted"),
        to("a short task", says("that was quick")),
        to("a long task", runs("sleep 1")),
        to("a long task", says("that was not")),
    ]);
    servo(&mock, &["run", "greet me"]);

    let last = last_of_the_parent(&mock);
    let result = tool_result(&last);
    let lines: Vec<&str> = result.lines().skip(1).collect();
    assert_eq!(lines, ["1", "2", "wake armed for agent 1, agent 2"]);
    let notices: Vec<String> = told(&last, "developer")
        .into_iter()
        .filter(|said| said.contains("ended:"))
        .collect();
    let [both] = &notices[..] else {
        panic!("{notices:?}");
    };
    assert!(both.contains("agent 1 (first) finished"), "{both}");
    assert!(both.contains("agent 2 (second) finished"), "{both}");
}

#[test]
fn a_command_that_never_ends_does_not_hold_the_answers_of_a_wake() {
    // The first answer is there two seconds before the other, and waits for it and no more. It
    // is not there before this turn ends, or the turn would read it by itself.
    let mock = Mock::start(vec![
        runs(
            "job start -- sleep 300\n\
             agent start --name first 'a short task'\n\
             agent start --name second 'a long task'\n\
             wake",
        ),
        says("waiting"),
        // The run would stay open for the command, so stop it, which wakes nobody.
        runs("job kill 1"),
        says("noted"),
        to("a short task", runs("sleep 2")),
        to("a short task", says("that was quick")),
        to("a long task", runs("sleep 4")),
        to("a long task", says("that was not")),
    ]);
    servo(&mock, &["run", "greet me", "--max-time", "20s"]);
    let asked = told(&last_of_the_parent(&mock), "developer").join("\n");
    assert!(!asked.contains("asked to wake on"), "{asked}");

    let first = mock
        .requests_to("greet me")
        .into_iter()
        .find(|request| {
            told(request, "developer")
                .iter()
                .any(|said| said.contains("ended:"))
        })
        .expect("the answers arrive");
    let said = told(&first, "developer").join("\n");
    assert!(said.contains("agent 2 (first) finished"), "{said}");
    assert!(said.contains("agent 3 (second) finished"), "{said}");
}

#[test]
fn a_time_limit_on_agents_alone_starts_a_turn_that_names_them() {
    let mock = Mock::start(vec![
        runs("agent start --name slow 'stay busy'\nwake --within 2s"),
        says("waiting"),
        runs("agent stop 1"),
        says("done"),
        to("stay busy", never()),
    ]);
    servo(&mock, &["run", "greet me", "--max-time", "30s"]);

    let said = told(&last_of_the_parent(&mock), "developer").join("\n");
    assert!(
        said.contains("2s is up. Still running:\n- agent 1 (slow): running for "),
        "{said}"
    );
    assert!(said.contains("This wake is used up"), "{said}");
    assert!(!said.contains("job logs"), "{said}");
}

#[test]
fn a_server_stays_out_of_the_wait_for_the_rest_and_nothing_is_told_twice() {
    let mock = Mock::start(vec![
        runs(
            "job start --exclude --name server -- sh -c 'sleep 0.5; echo server ready; sleep 300'\n\
             wake 1 --on-output ready\n\
             job list",
        ),
        says("waiting for the server"),
        // Two wakes cover the check, and its end is one turn.
        runs(
            "job start --wake --name check -- sleep 0.5\n\
             wake\n\
             job wake 1",
        ),
        says("waiting for the check"),
        runs("job kill 1"),
        says("done"),
    ]);
    servo(&mock, &["run", "greet me", "--max-time", "30s"]);

    let requests = mock.requests_to("greet me");
    let results: Vec<String> = requests.iter().skip(1).map(tool_result).collect();
    let said = told(requests.last().expect("a request"), "developer");
    assert_eq!(requests.len(), 6, "no turn that nothing asked for");
    assert!(results[0].contains("\texcluded\twake armed"), "{results:?}");
    assert!(
        results[2].contains("job wake is now the wake command; run: wake 1"),
        "{results:?}"
    );
    assert!(results[4].contains("1: killed"), "{results:?}");
    let [ready, ended] = &said[..] else {
        panic!("{said:?}");
    };
    assert!(
        ready.contains("job 1 (server) printed the text you waited for"),
        "{ready}"
    );
    assert!(ended.contains("- 2 (check): exited 0"), "{ended}");
}

#[test]
fn stopping_an_agent_leaves_a_wake_for_the_first_to_end_waiting_on_the_rest() {
    let mock = Mock::start(vec![
        runs(
            "job start -- sleep 1\n\
             agent start --name slow 'stay busy'\n\
             wake any\n\
             agent stop 2",
        ),
        says("waiting"),
        says("woken"),
        to("stay busy", never()),
    ]);
    servo(&mock, &["run", "greet me", "--max-time", "30s"]);

    let said = told(&last_of_the_parent(&mock), "developer").join("\n");
    assert!(said.contains("\n- 1: exited 0"), "{said}");
}

#[test]
fn agents_work_with_the_jobs_plugin_disabled() {
    let mock = Mock::start(vec![
        runs("agent start --name one 'say hi'\nagent start --name two 'stay busy'\nagent stop 2"),
        says("waiting"),
        says("done"),
        to("say hi", after(3, says("hi from the agent"))),
        to("stay busy", never()),
    ]);
    let workspace = Workspace::new();
    workspace.configure(&json!({"jobs": {"disabled": true}}));
    workspace.succeeds(&mock, &["run", "greet me"]);

    let last = last_of_the_parent(&mock);
    let commands = offered(&last);
    assert!(commands.contains(&"agent".to_owned()), "{commands:?}");
    assert!(!commands.contains(&"job".to_owned()), "{commands:?}");
    let result = tool_result(&last);
    assert!(result.ends_with("\n1\n2\nagent 2 is stopped\n"), "{result}");
    let heard = told(&last, "user");
    assert!(heard[1].contains("\nhi from the agent\n"), "{heard:?}");
}

#[test]
fn a_result_that_arrives_during_a_turn_is_read_once_at_its_next_request() {
    let command = "agent start --name greeter 'say hi'\n\
                   until agent list | grep -q finished; do sleep 0.05; done";
    let mock = Mock::start(vec![
        runs(command),
        to("say hi", says("hi from the agent")),
        runs("true"),
        says("done"),
    ]);
    let workspace = Workspace::new();
    let output = workspace.succeeds(&mock, &["run", "greet me"]);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "done\n");

    let parent = mock.requests_to("greet me");
    assert_eq!(parent.len(), 3);
    let [.., result, facts, answer] = messages(&parent[1]).as_slice() else {
        panic!("{:?}", parent[1]);
    };
    assert_eq!(result["role"], "tool");
    assert_eq!(facts["role"], "developer");
    let facts = text(facts);
    assert!(
        facts.contains("\n- agent 1 (greeter) finished after 1 request and 2 tokens\n"),
        "{facts}"
    );
    assert!(!facts.contains("hi from the agent"), "{facts}");
    assert_eq!(answer["role"], "user");
    let answer = text(answer);
    let token = answer
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(" agent 1 begins]"))
        .map(|(token, _)| token)
        .unwrap_or_else(|| panic!("{answer}"));
    assert_eq!(
        answer,
        format!("[{token} agent 1 begins]\nhi from the agent\n[{token} agent 1 ends]")
    );
    assert!(
        facts.contains(&format!("between lines marked {token}")),
        "{facts}"
    );
    assert_eq!(told(&parent[2], "user").len(), 2, "it is not told again");
    let log = workspace.log_of("greet me");
    let turns = kinds(&log)
        .into_iter()
        .filter(|kind| *kind == "turn.started")
        .count();
    assert_eq!(turns, 1);
}

#[test]
fn a_headless_run_waits_and_a_result_that_finds_it_idle_starts_a_turn() {
    let mock = Mock::start(vec![
        runs("agent start --name greeter 'say hi'"),
        says("the agent is on it"),
        says("the agent is back"),
        to("say hi", runs("until [ -e go ]; do sleep 0.05; done")),
        to("say hi", says("hi from the agent")),
    ]);
    let workspace = Workspace::new();
    let mut run = spawned(&workspace, &mock);
    let mut stdout = BufReader::new(run.stdout.take().expect("its output"));
    let mut line = String::new();
    stdout.read_line(&mut line).expect("a line");
    assert_eq!(line, "the agent is on it\n");
    // A turn is printed once it is over, so the session is idle from here on.
    assert_eq!(run.try_wait().expect("its status"), None, "it waits");
    workspace.write("go", "");
    let mut rest = String::new();
    stdout.read_to_string(&mut rest).expect("the rest");
    assert_eq!(rest, "the agent is back\n");
    assert_eq!(run.wait().expect("servo exits").code(), Some(0));

    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    let last = last_of_the_parent(&mock);
    let heard = told(&last, "user");
    assert_eq!(heard.len(), 2, "{heard:?}");
    assert!(heard[1].contains("\nhi from the agent\n"), "{heard:?}");
    assert!(
        facts(&last).contains("agent 1 (greeter) finished after 2 requests"),
        "{}",
        facts(&last)
    );
}

#[test]
fn a_run_that_ends_badly_stops_its_agents_and_names_them() {
    let script = |last: Reply| {
        Mock::start(vec![
            runs("agent start --name helper 'stay busy'"),
            after(3, last),
            to("stay busy", never()),
        ])
    };
    let failing = |workspace: &Workspace| {
        let mock = script(Reply {
            status: Some(400),
            ..Reply::default()
        });
        workspace.servo(&mock, &["run", "greet me"])
    };
    let interrupted = |workspace: &Workspace| interrupted_at(3, workspace, &script(never()));
    type Ending<'a> = &'a dyn Fn(&Workspace) -> Output;
    for (run, code) in [(&failing as Ending<'_>, 1), (&interrupted, 3)] {
        let workspace = Workspace::new();
        let output = run(&workspace);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("servo: agent 1 (helper) was still working and is stopped\n"),
            "{stderr}"
        );
        let ended = endings(&workspace);
        assert_eq!(ended.len(), 1);
        // Not `stopped`: nobody asked for it, and a resume tells the session about it.
        assert_eq!(ended[0]["state"], "interrupted");
    }
}

/// The answer waits for a turn to read it, and a turn that failed is not followed by one.
#[test]
fn an_answer_that_came_meanwhile_does_not_hide_that_the_turn_failed() {
    let mock = Mock::start(vec![
        runs("agent start --name helper 'answer at once'"),
        after(
            3,
            Reply {
                status: Some(400),
                delay_ms: 1_500,
                ..Reply::default()
            },
        ),
        says("a turn that should not run"),
        to("answer at once", says("here it is")),
    ]);
    let workspace = Workspace::new();
    let output = workspace.servo(&mock, &["run", "greet me"]);
    assert_eq!(endings(&workspace)[0]["state"], "finished");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(mock.requests().len(), 3);
}

#[test]
fn results_that_are_ready_together_arrive_in_one_message() {
    let command = "agent start --name one 'count the apples'\n\
                   agent start --name two 'count the pears'\n\
                   until [ $(agent list | grep -c finished) = 2 ]; do sleep 0.05; done";
    let mock = Mock::start(vec![
        runs(command),
        says("done"),
        to("count the apples", says("four apples")),
        to("count the pears", says("two pears")),
    ]);
    servo(&mock, &["run", "greet me"]);

    assert_eq!(mock.requests().len(), 4);
    let last = last_of_the_parent(&mock);
    let facts = facts(&last);
    for agent in ["agent 1 (one)", "agent 2 (two)"] {
        assert!(
            facts.contains(&format!("\n- {agent} finished after 1 request")),
            "{facts}"
        );
    }
    let heard = told(&last, "user");
    assert_eq!(heard.len(), 2, "{heard:?}");
    for (id, answer) in [(1, "four apples"), (2, "two pears")] {
        assert!(
            heard[1].contains(&format!(" agent {id} begins]\n{answer}\n[")),
            "{heard:?}"
        );
    }
}

#[test]
fn a_long_answer_is_cut_and_kept_whole_where_the_model_can_read_it() {
    let answer: String = (1..=900).map(|n| format!("line {n} of it\n")).collect();
    let mock = Mock::start(vec![
        runs("agent start 'write a lot'"),
        says("waiting"),
        runs("cat \"$SESSION/outputs/agent-1.txt\" | sed -n '450p;$p'"),
        says("done"),
        to("write a lot", after(3, says(&answer))),
    ]);
    let workspace = Workspace::new();
    workspace.succeeds(&mock, &["run", "greet me"]);

    let last = last_of_the_parent(&mock);
    let heard = told(&last, "user").pop().expect("an answer");
    assert!(heard.contains("\nline 1 of it\n"), "{heard}");
    assert!(heard.contains("\nline 900 of it\n"), "{heard}");
    assert!(!heard.contains("\nline 450 of it\n"), "{heard}");
    assert!(
        heard.contains("full output: $SESSION/outputs/agent-1.txt]"),
        "{heard}"
    );
    let read = tool_result(&last);
    assert!(
        read.ends_with("\nline 450 of it\nline 900 of it\n"),
        "{read}"
    );
}

#[test]
fn an_agent_reads_its_last_childs_result_before_it_finishes() {
    // The result comes once the turn of the agent is over, and while its last request
    // is still being answered. The delay only makes the second likely: what has to
    // hold is the same either way.
    let late = (after(5, says("42")), says("still waiting"));
    let early = (
        says("42"),
        Reply {
            delay_ms: 500,
            ..says("still waiting")
        },
    );
    for (inner, second) in [late, early] {
        let mock = Mock::start(vec![
            runs("agent start --name outer 'the outer task'"),
            says("waiting"),
            says("done"),
            to("the outer task", runs("agent start 'the inner task'")),
            to("the outer task", second),
            to("the outer task", says("the inner one found 42")),
            to("the inner task", inner),
        ]);
        servo(&mock, &["run", "greet me"]);

        let outer = mock.requests_to("the outer task");
        assert_eq!(outer.len(), 3);
        let heard = told(&outer[2], "user");
        assert!(heard[1].contains("\n42\n"), "{heard:?}");
        let last = last_of_the_parent(&mock);
        let heard = told(&last, "user");
        assert_eq!(heard.len(), 2, "{heard:?}");
        assert!(heard[1].contains("\nthe inner one found 42\n"), "{heard:?}");
        // What the inner one asked counts for the one that started it.
        assert!(
            facts(&last).contains("agent 1 (outer) finished after 4 requests"),
            "{}",
            facts(&last)
        );
    }
}

#[test]
fn the_fifth_agent_at_work_adds_a_caution() {
    let command = "for n in 1 2 3 4 5; do agent start 'stay busy' 2>&1; done\n\
                   echo; agent stop 1 2 3 4 5";
    let mut replies = vec![runs(command), says("done")];
    replies.extend((0..5).map(|_| to("stay busy", never())));
    let mock = Mock::start(replies);
    servo(&mock, &["run", "greet me"]);

    let result = tool_result(&last_of_the_parent(&mock));
    let (started, _) = result.split_once("\n\n").expect("two parts");
    let lines: Vec<&str> = started.lines().skip(1).collect();
    assert_eq!(
        lines,
        [
            "1",
            "2",
            "3",
            "4",
            "5",
            "caution: 5 agents are running or queued; each adds its own context and cost",
        ]
    );
}

#[test]
fn the_ninth_agent_waits_until_one_of_the_eight_has_ended() {
    // By the time eight have asked the model, a ninth with a slot would be running.
    let command = "for n in 1 2 3 4 5 6 7 8 9; do agent start 'stay busy' 2>/dev/null; done\n\
                   until [ $(agent list | grep -c '1 request') -ge 8 ]; do sleep 0.05; done\n\
                   echo; agent list | cut -f 1,3 | tail -n 2\n\
                   agent stop 3 >/dev/null\n\
                   until agent list | tail -n 1 | grep -q running; do sleep 0.05; done\n\
                   echo; agent stop 1 2 4 5 6 7 8 9";
    let mut replies = vec![runs(command), says("done")];
    replies.extend((0..9).map(|_| to("stay busy", never())));
    let mock = Mock::start(replies);
    servo(&mock, &["run", "greet me"]);

    let result = tool_result(&last_of_the_parent(&mock));
    let sections: Vec<&str> = result.split("\n\n").collect();
    assert_eq!(sections[1], "8\trunning\n9\tqueued", "{result}");
}

#[test]
fn queued_agents_start_in_order_and_take_messages_meanwhile() {
    let command = "agent start 'first task'\n\
                   agent start 'second task'\n\
                   agent start 'third task'\n\
                   until agent list | grep -q running; do sleep 0.05; done\n\
                   agent list | cut -f 1,3\n\
                   agent send 3 'and be brief'";
    // The first keeps the only slot until the call of the parent is over.
    let mock = Mock::start(vec![
        runs(command),
        says("waiting"),
        to("first task", after(3, says("one"))),
        to("second task", says("two")),
        to("third task", says("three")),
        // One turn for each result, or fewer when some arrive together.
        says("noted"),
        says("noted"),
        says("noted"),
    ]);
    let workspace = Workspace::new();
    workspace.configure(&json!({"agents": {"max_running": 1}}));
    workspace.succeeds(&mock, &["run", "greet me"]);

    let last = last_of_the_parent(&mock);
    let result = tool_result(&last);
    assert!(
        result.ends_with(
            "\n1\trunning\n2\tqueued\n3\tqueued\n\
             agent 3 is queued; the message was added to its task\n"
        ),
        "{result}"
    );
    let tasks: Vec<String> = mock
        .requests()
        .iter()
        .map(|request| told(request, "user").remove(0))
        .filter(|task| task != "greet me")
        .collect();
    assert_eq!(
        tasks,
        ["first task", "second task", "third task\n\nand be brief"]
    );
    let heard = told(&last, "user").join("\n");
    for answer in ["one", "two", "three"] {
        assert!(heard.contains(&format!("\n{answer}\n")), "{heard}");
    }
}

#[test]
fn an_agent_at_the_depth_limit_is_not_offered_the_command() {
    let mock = Mock::start(vec![
        runs("agent run 'the outer task'"),
        to("the outer task", runs("agent run 'the inner task'")),
        to("the inner task", says("the bottom")),
        to("the outer task", says("the middle")),
        says("done"),
    ]);
    servo(&mock, &["run", "greet me"]);

    for (task, offers) in [
        ("greet me", true),
        ("the outer task", true),
        ("the inner task", false),
    ] {
        let request = mock.requests_to(task).pop().expect("a request");
        let commands = offered(&request);
        assert_eq!(
            commands.contains(&"agent".to_owned()),
            offers,
            "{task}: {commands:?}"
        );
        assert!(commands.contains(&"job".to_owned()), "{task}: {commands:?}");
    }
}

#[test]
fn a_depth_of_0_turns_agents_off() {
    let mock = Mock::start(vec![says("done")]);
    let workspace = helped("");
    workspace.configure(&json!({"agents": {"max_depth": 0}}));
    workspace.succeeds(&mock, &["run", "greet me"]);

    let request = last_of_the_parent(&mock);
    let commands = offered(&request);
    assert!(!commands.contains(&"agent".to_owned()), "{commands:?}");
    assert!(commands.contains(&"job".to_owned()), "{commands:?}");
    let prompt = text(&messages(&request)[0]);
    assert!(!prompt.contains("The helper definition."), "{prompt}");
}

#[test]
fn an_agent_that_could_only_start_one_too_deep_is_refused() {
    // A copy of the conversation keeps the prompt it was copied with, so it is still
    // offered the command.
    let mock = Mock::start(vec![
        runs("agent run --fork 'go deeper'"),
        to(
            "go deeper",
            runs("agent start 'deeper still'; echo code $?"),
        ),
        to("go deeper", says("it cannot be done")),
        says("done"),
    ]);
    let workspace = Workspace::new();
    workspace.configure(&json!({"agents": {"max_depth": 1}}));
    workspace.succeeds(&mock, &["run", "greet me"]);

    let copy = mock.requests_to("go deeper").pop().expect("a request");
    assert!(offered(&copy).contains(&"agent".to_owned()));
    let result = tool_result(&copy);
    assert!(
        result.ends_with(
            "\nagent: this session is 1 below the top one and agents.max_depth is 1, so it \
             cannot start an agent\ncode 2\n"
        ),
        "{result}"
    );
    assert_eq!(mock.requests().len(), 4, "nothing started");
}

#[test]
fn agents_waiting_on_agents_at_a_full_cap_still_finish() {
    // One slot for four agents. One of the two that hold it waits inside `agent run`,
    // the other by ending its turn.
    let mock = Mock::start(vec![
        runs("agent start 'the first pair'\nagent start 'the second pair'"),
        says("waiting"),
        to("the first pair", runs("agent run 'help the first'")),
        to("help the first", says("first helped")),
        to("the first pair", says("first pair done")),
        to("the second pair", runs("agent start 'help the second'")),
        to("the second pair", says("waiting")),
        to("help the second", says("second helped")),
        to("the second pair", says("second pair done")),
        says("noted"),
        says("noted"),
    ]);
    let workspace = Workspace::new();
    workspace.configure(&json!({"agents": {"max_running": 1}}));
    workspace.succeeds(&mock, &["run", "greet me"]);

    let heard = told(&last_of_the_parent(&mock), "user").join("\n");
    for answer in ["first pair done", "second pair done"] {
        assert!(heard.contains(&format!("\n{answer}\n")), "{heard}");
    }
}

/// The specification asks for 200 ms at the 95th percentile. A debug build beside the
/// other tests is slower than what ships, so the bound here is far looser: it catches a
/// start that waits for something, such as the session of its agent.
#[test]
fn starting_an_agent_returns_at_once() {
    const STARTS: usize = 25;
    const BOUND_MS: u64 = 5_000;
    let command = format!(
        "for n in $(seq {STARTS}); do agent start 'stay busy' >/dev/null 2>&1; done\n\
         agent list --json | sed 's/.*\"started_at_ms\":\\([0-9]*\\).*/\\1/'\n\
         agent stop $(seq {STARTS}) >/dev/null"
    );
    let mut replies = vec![runs(&command), says("done")];
    replies.extend((0..STARTS).map(|_| to("stay busy", never())));
    let mock = Mock::start(replies);
    servo(&mock, &["run", "greet me"]);

    // From one start to the next is one whole command, its own process included.
    let started: Vec<u64> = tool_result(&last_of_the_parent(&mock))
        .lines()
        .skip(1)
        .map(|line| line.parse().expect("a time"))
        .collect();
    assert_eq!(started.len(), STARTS);
    let mut took: Vec<u64> = started.windows(2).map(|pair| pair[1] - pair[0]).collect();
    took.sort_unstable();
    let p95 = took[(took.len() * 95).div_ceil(100) - 1];
    println!("agent start took {p95} ms at the 95th percentile: {took:?}");
    assert!(p95 <= BOUND_MS, "{took:?}");
}
