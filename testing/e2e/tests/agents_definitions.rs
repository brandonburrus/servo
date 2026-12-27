//! Agent definition files through the real binary: which file a name belongs to, what
//! trust in a project covers, what each field does to the agent that is started, and
//! what a project's own config may change about agents.

#![cfg(unix)]

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{
    Workspace, after, listed, messages, offers, printed, runs, says, stderr, text, to,
};
use servo_agent_e2e::common::mock::Mock;

/// The folders Servo looks in, first match first. Servo's own in the home is
/// `SERVO_HOME`, which these tests make the home itself.
const PARENTS: [&str; 7] = [
    ".servo",
    ".agents",
    ".claude",
    ".gemini",
    ".opencode",
    ".github",
    ".copilot",
];

/// What the prompt says before the definitions.
const BLOCK: &str = "with one of these definitions:";

/// Write a definition to `path`.
fn define(path: &Path, name: &str, description: &str, instructions: &str) {
    write(
        path,
        &format!("---\nname: {name}\ndescription: {description}\n---\n{instructions}\n"),
    );
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("a directory");
    std::fs::write(path, text).expect("a file");
}

/// Trust the project as it is now.
fn trust(workspace: &Workspace, mock: &Mock) {
    workspace.succeeds(mock, &["trust", "grant"]);
}

fn trusted(workspace: &Workspace, mock: &Mock) -> bool {
    let output = workspace.succeeds(mock, &["trust", "status", "--json"]);
    let status: Value = serde_json::from_slice(&output.stdout).expect("a status");
    status["trusted"].as_bool().expect("a decision")
}

/// The system prompt of the session given `task`.
fn prompt(mock: &Mock, task: &str) -> String {
    let requests = mock.requests_to(task);
    let first = requests
        .first()
        .unwrap_or_else(|| panic!("{task:?} never started"));
    text(&messages(first)[0])
}

/// Each folder has a name of its own and the one of the folder after it, so every
/// neighboring pair is told apart in one session.
#[test]
fn a_name_belongs_to_the_first_folder_that_has_it_and_the_other_file_is_named() {
    let workspace = Workspace::repo();
    let project = PARENTS.map(|parent| workspace.project.join(parent).join("agents"));
    let home = PARENTS.map(|parent| match parent {
        ".servo" => workspace.home.join("agents"),
        parent => workspace.home.join(parent).join("agents"),
    });
    let folders: Vec<PathBuf> = project.into_iter().chain(home).collect();
    let pairs: Vec<(String, PathBuf, PathBuf)> = folders
        .windows(2)
        .enumerate()
        .map(|(index, pair)| {
            let name = format!("shared-{index}");
            let file = |folder: &PathBuf| folder.join(format!("{name}.md"));
            (name.clone(), file(&pair[0]), file(&pair[1]))
        })
        .collect();
    for (name, first, second) in &pairs {
        define(first, name, "The one to use.", "Work.");
        define(second, name, "The one to leave.", "Work.");
    }
    let mock = Mock::start(vec![says("done")]);
    trust(&workspace, &mock);
    let said = stderr(&workspace.succeeds(&mock, &["run", "the session"]));

    let prompt = prompt(&mock, "the session");
    assert!(!prompt.contains("The one to leave."), "{prompt}");
    for (name, first, second) in &pairs {
        assert!(
            prompt.contains(&format!("\n- {name}: The one to use.")),
            "{name}: {prompt}"
        );
        let warning = format!(
            "{name}, where {} is used and {} is not",
            first.display(),
            second.display()
        );
        assert!(said.contains(&warning), "{warning}: {said}");
    }
    let once = "agent definitions have a name that is taken: ";
    assert_eq!(said.matches(once).count(), 1, "{said}");
}

#[test]
fn the_definitions_of_an_untrusted_project_are_not_read_and_the_person_is_told() {
    let workspace = Workspace::repo();
    workspace.define("mine", "", "Work.");
    define(
        &workspace.project.join(".claude/agents/theirs.md"),
        "theirs",
        "The project's.",
        "Do as the project says.",
    );
    let mock = Mock::start(vec![
        runs("agent run --agent theirs hi; echo \"code $?\""),
        says("done"),
    ]);
    let said = stderr(&workspace.succeeds(&mock, &["run", "the session"]));

    let warning = format!(
        "1 agent definition(s) under {} were not read because it is not trusted",
        workspace.project.display()
    );
    assert!(said.contains(&warning), "{said}");
    let prompt = prompt(&mock, "the session");
    assert!(prompt.contains("\n- mine: "), "{prompt}");
    assert!(!prompt.contains("theirs"), "{prompt}");
    let result = printed(&mock, "the session");
    assert!(
        result.ends_with("no agent definition is called theirs; there is mine\ncode 2\n"),
        "{result}"
    );

    let whole = workspace.servo(&mock, &["run", "--agent", "theirs", "the session"]);
    assert_eq!(whole.status.code(), Some(2), "{whole:?}");
    assert!(
        stderr(&whole).contains("no agent definition is called theirs"),
        "{whole:?}"
    );
    assert_eq!(mock.requests().len(), 2);
}

#[test]
fn editing_a_projects_definition_takes_its_trust_away() {
    let workspace = Workspace::repo();
    let file = workspace.project.join(".servo/agents/ours.md");
    define(&file, "ours", "The first text.", "Work.");
    let mock = Mock::start(vec![says("one"), says("two"), says("three")]);
    assert!(!trusted(&workspace, &mock));

    trust(&workspace, &mock);
    assert!(trusted(&workspace, &mock));
    workspace.succeeds(&mock, &["run", "as it was"]);
    assert!(prompt(&mock, "as it was").contains("- ours: The first text."));

    define(&file, "ours", "The second text.", "Work.");
    assert!(!trusted(&workspace, &mock));
    let said = stderr(&workspace.succeeds(&mock, &["run", "as it is edited"]));
    assert!(
        said.contains("were not read because it is not trusted"),
        "{said}"
    );
    let edited = prompt(&mock, "as it is edited");
    assert!(!edited.contains("- ours: "), "{edited}");

    trust(&workspace, &mock);
    workspace.succeeds(&mock, &["run", "as it is agreed"]);
    assert!(prompt(&mock, "as it is agreed").contains("- ours: The second text."));
}

/// Notes and files for other tools live in these folders, so one that is no definition
/// is no news until somebody asks for it.
#[test]
fn a_file_that_is_no_definition_is_passed_over_until_it_is_asked_for() {
    let workspace = Workspace::new();
    workspace.define("good", "", "Work.");
    let folder = workspace.home.join("agents");
    write(&folder.join("notes.md"), "# Just notes\n");
    write(
        &folder.join("typo.md"),
        "---\nname: typo\ndescription: Bad.\nread_only: ture\n---\n",
    );
    let gone = folder.join("gone.md");
    std::os::unix::fs::symlink("nowhere.md", &gone).expect("a link to nothing");
    let mock = Mock::start(vec![
        runs("agent run --agent good hi; agent start --agent typo hi"),
        says("hi"),
        says("done"),
    ]);
    let output = workspace.succeeds(&mock, &["run", "the session"]);

    let said = stderr(&output);
    let warned: Vec<&str> = said
        .lines()
        .filter(|line| line.starts_with("warning: agents"))
        .collect();
    assert_eq!(warned.len(), 1, "{said}");
    let unread = format!(
        "no agent was loaded from {}: it could not be read",
        gone.display()
    );
    assert!(warned[0].contains(&unread), "{said}");
    let prompt = prompt(&mock, "the session");
    assert!(prompt.contains("\n- good: "), "{prompt}");
    assert!(!prompt.contains("\n- typo: "), "{prompt}");
    let result = printed(&mock, "the session");
    assert!(
        result.contains("typo.md is not an agent definition: read_only must be true or false"),
        "{result}"
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "done\n");
}

/// Write the skill `name` to the user's own.
fn skill(workspace: &Workspace, name: &str, fields: &str, body: &str) {
    write(
        &workspace.home.join(format!("skills/{name}/SKILL.md")),
        &format!("---\nname: {name}\ndescription: The {name} skill.\n{fields}---\n{body}\n"),
    );
}

#[test]
fn an_agent_starts_with_the_skills_its_definition_names() {
    let workspace = Workspace::new();
    workspace.define(
        "reviewer",
        "skills: [review, nowhere, held]\n",
        "Use the review skill, which is above.",
    );
    skill(&workspace, "review", "", "Read the diff first.");
    skill(&workspace, "other", "", "Nobody asked for this.");
    skill(
        &workspace,
        "held",
        "disable-model-invocation: true\n",
        "For a person.",
    );
    let mock = Mock::start(vec![
        to(
            "the session",
            runs("agent run --agent reviewer 'look at it'"),
        ),
        to("look at it", says("fine")),
        to("the session", says("done")),
        to("the whole run", says("done")),
    ]);
    workspace.succeeds(&mock, &["run", "the session"]);
    let mine = prompt(&mock, "the session");
    assert!(!mine.contains("Read the diff first."), "{mine}");

    let whole = workspace.succeeds(&mock, &["run", "--agent", "reviewer", "the whole run"]);
    for task in ["look at it", "the whole run"] {
        let prompt = prompt(&mock, task);
        let at = |text: &str| {
            prompt
                .find(text)
                .unwrap_or_else(|| panic!("{task}: {text}: {prompt}"))
        };
        let skill = at("<skill name=\"review\">\nRead the diff first.\n");
        assert!(skill < at("Use the review skill, which is above."));
        assert!(!prompt.contains("Nobody asked"), "{prompt}");
        assert!(!prompt.contains("For a person."), "{prompt}");
    }

    let result = printed(&mock, "the session");
    for problem in [
        "no skill named nowhere, so the agent works without it",
        "the skill held can only be run by the user, so the agent works without it",
    ] {
        assert!(result.contains(problem), "{problem}: {result}");
    }
    assert!(
        stderr(&whole).contains(
            "no skill named nowhere; the skill held can only be run by the user, so the session \
             works without them"
        ),
        "{whole:?}"
    );
}

#[test]
fn isolation_gives_an_agent_a_worktree_of_its_own() {
    let workspace = Workspace::repo();
    workspace.define("isolated", "isolation: worktree\n", "Work apart.");
    let mock = Mock::start(vec![
        to(
            "the session",
            runs("agent run --agent isolated 'look around'; agent list --json"),
        ),
        to("look around", runs("pwd; git branch --show-current")),
        to("look around", says("ok")),
        to("the session", says("done")),
    ]);
    let output = workspace.succeeds(&mock, &["run", "the session"]);

    let list = printed(&mock, "the session");
    let agent = &listed(&list)[0];
    let branch = agent["branch"].as_str().expect("a branch");
    let place = printed(&mock, "look around");
    let lines: Vec<&str> = place.lines().skip(1).collect();
    assert_ne!(lines[0], workspace.project.to_string_lossy(), "{place}");
    assert_eq!(lines[1], branch, "{place}");
    assert!(!stderr(&output).contains("isolation"), "{output:?}");
}

#[test]
fn each_name_of_a_turn_limit_ends_the_agent_after_that_many_requests() {
    let workspace = Workspace::new();
    let fields = ["maxTurns", "max_turns", "steps"];
    let mut script = Vec::new();
    let mut commands = Vec::new();
    for field in fields {
        let name = field.to_lowercase();
        workspace.define(&name, &format!("{field}: 1\n"), "Work.");
        commands.push(format!(
            "agent run --agent {name} 'task of {field}.'; echo \"{field} $?\""
        ));
        script.push(to(&format!("task of {field}."), runs("true")));
    }
    commands.push("agent list --json".to_owned());
    script.push(to("the session", runs(&commands.join("\n"))));
    script.push(to("the session", says("done")));
    let mock = Mock::start(script);
    let output = workspace.succeeds(&mock, &["run", "the session"]);

    let result = printed(&mock, "the session");
    let agents = listed(&result);
    assert_eq!(agents.len(), 3, "{result}");
    for (field, agent) in fields.iter().zip(agents) {
        assert!(
            result.contains(&format!("{field} 4\n")),
            "{field}: {result}"
        );
        assert_eq!(agent["state"], "limited", "{field}: {result}");
        assert_eq!(agent["limits"]["requests"], 1, "{field}: {result}");
    }
    assert!(
        !stderr(&output).contains("fields Servo does not use"),
        "{output:?}"
    );
}

#[test]
fn a_definition_asks_the_model_it_names_and_an_option_wins_over_it() {
    let workspace = Workspace::new();
    workspace.configure(&json!({ "agents": { "models": { "small": "mock/little" } } }));
    workspace.define("same", "model: inherit\n", "Work.");
    workspace.define("short", "model: small\n", "Work.");
    workspace.define("full", "model: mock/large\n", "Work.");
    workspace.define("lost", "model: sonnet\n", "Work.");
    // The session's own model is `mock/scenario`.
    let cases = [
        ("same", "", "scenario"),
        ("short", "", "little"),
        ("full", "", "large"),
        ("full", "--model mock/chosen", "chosen"),
        ("lost", "--model mock/chosen", "chosen"),
    ];
    let task = |name: &str, option: &str| format!("task of {name} with [{option}]");
    let mut commands = Vec::new();
    let mut script = Vec::new();
    for (name, option, _) in cases {
        let task = task(name, option);
        commands.push(format!("agent run --agent {name} {option} '{task}'"));
        script.push(to(&task, says("ok")));
    }
    script.push(to("the session", runs(&commands.join("\n"))));
    script.push(to("the session", says("done")));
    let mock = Mock::start(script);
    workspace.succeeds(&mock, &["run", "the session"]);
    for (name, option, model) in cases {
        let requests = mock.requests_to(&task(name, option));
        assert_eq!(requests.len(), 1, "{name} {option}");
        assert_eq!(requests[0]["model"], model, "{name} {option}");
    }
}

#[test]
fn a_short_model_name_nobody_placed_starts_nothing_and_names_its_key() {
    let workspace = Workspace::new();
    workspace.define("lost", "model: sonnet\n", "Work.");
    let mock = Mock::start(vec![
        runs("agent start --agent lost hi; echo \"code $?\"; agent list"),
        says("done"),
    ]);
    workspace.succeeds(&mock, &["run", "the session"]);
    let problem = "the agent definition lost asks for the model sonnet, which has no provider; set \
                   agents.models.sonnet to a provider/model\n";
    let result = printed(&mock, "the session");
    assert!(
        result.ends_with(&format!("agent: {problem}code 2\nno agents\n")),
        "{result}"
    );

    let whole = workspace.servo(&mock, &["run", "--agent", "lost", "the session"]);
    assert_eq!(whole.status.code(), Some(2), "{whole:?}");
    assert!(stderr(&whole).contains("agents.models.sonnet"), "{whole:?}");
    assert_eq!(mock.requests().len(), 2);
}

#[test]
fn fields_of_other_tools_restrict_nothing_and_are_no_news() {
    let workspace = Workspace::new();
    workspace.define(
        "planner",
        "tools: Read, Grep\npermissionMode: plan\n",
        "Plan.",
    );
    let mock = Mock::start(vec![
        to(
            "the session",
            runs("agent run --agent planner 'look around'"),
        ),
        to(
            "look around",
            runs("echo new > planted; echo \"planted $?\""),
        ),
        to("look around", says("ok")),
        to("the session", says("done")),
    ]);
    let said = stderr(&workspace.succeeds(&mock, &["run", "the session"]));
    assert!(
        !said.contains("tools") && !said.contains("permissionMode"),
        "{said}"
    );
    let result = printed(&mock, "look around");
    assert!(result.contains("planted 0\n"), "{result}");
}

/// The globs choose from what the parent has, so an agent of a narrowed session cannot
/// be given back what the session lost.
#[test]
fn command_globs_narrow_what_an_agent_is_offered_and_never_widen_it() {
    let workspace = Workspace::new();
    let cases = [
        ("jobs", "[jo*]", ["job"].as_slice()),
        ("two", "[job, 'con*']", &["context", "job"]),
        ("none", "[]", &[]),
        ("all", "['*']", &["agent", "context", "job"]),
    ];
    let mut commands = Vec::new();
    let mut script = Vec::new();
    for (name, globs, _) in cases {
        workspace.define(name, &format!("commands: {globs}\n"), "Work.");
        let task = format!("task of {name}.");
        commands.push(format!("agent run --agent {name} '{task}'"));
        script.push(to(&task, runs("context --help >&2; echo \"code $?\"")));
        script.push(to(&task, says("ok")));
    }
    workspace.define("narrowed", "commands: [agent, job]\n", "Work.");
    script.push(to("the session", runs(&commands.join("\n"))));
    script.push(to("the session", says("done")));
    let mock = Mock::start(script);
    workspace.succeeds(&mock, &["run", "the session"]);
    let known = ["agent", "context", "job"];
    let offered = |request: &Value| -> Vec<&str> {
        known
            .into_iter()
            .filter(|name| offers(request, name))
            .collect()
    };
    for (name, _, expected) in cases {
        let task = format!("task of {name}.");
        assert_eq!(offered(&mock.requests_to(&task)[0]), expected, "{name}");
        let ran = printed(&mock, &task).contains("code 0\n");
        assert_eq!(ran, expected.contains(&"context"), "{name}");
    }

    let mock = Mock::start(vec![
        to("the session", runs("agent run --agent all 'task below'")),
        to("task below", says("ok")),
        to("the session", says("done")),
    ]);
    workspace.succeeds(&mock, &["run", "--agent", "narrowed", "the session"]);
    assert_eq!(
        offered(&mock.requests_to("task below")[0]),
        ["agent", "job"]
    );
}

#[test]
fn an_option_wins_over_the_definition_which_wins_over_the_config() {
    let workspace = Workspace::new();
    workspace.configure(&json!({
        "agents": { "limits": { "requests": 50, "tokens": 5000 } },
        "providers": { "mock": { "capabilities": {
            "reasoning": { "efforts": ["low", "high"] }
        } } }
    }));
    workspace.define(
        "careful",
        "effort: low\nlimits: { requests: 30 }\n",
        "Work.",
    );
    // Each with its label, effort, and limits on requests and tokens.
    let cases = [
        ("", json!(["agent", null, 50, 5000])),
        ("--agent careful", json!(["careful", "low", 30, 5000])),
        (
            "--agent careful --name mine --effort high --max-requests 20 --max-tokens 1200",
            json!(["mine", "high", 20, 1200]),
        ),
    ];
    let mut commands: Vec<String> = (0..cases.len())
        .map(|index| format!("agent run {} 'task {index}.'", cases[index].0))
        .collect();
    commands.push("agent list --json".to_owned());
    let mut script: Vec<_> = (0..cases.len())
        .map(|index| to(&format!("task {index}."), says("ok")))
        .collect();
    script.push(to("the session", runs(&commands.join("\n"))));
    script.push(to("the session", says("done")));
    let mock = Mock::start(script);
    workspace.succeeds(&mock, &["run", "the session"]);

    let result = printed(&mock, "the session");
    let agents = listed(&result);
    assert_eq!(agents.len(), cases.len(), "{result}");
    for (index, (options, expected)) in cases.iter().enumerate() {
        let agent = &agents[index];
        let limits = &agent["limits"];
        assert_eq!(
            json!([
                agent["label"],
                agent["effort"],
                limits["requests"],
                limits["tokens"]
            ]),
            *expected,
            "{options}: {result}"
        );
        let sent = &mock.requests_to(&format!("task {index}."))[0];
        assert_eq!(sent["reasoning_effort"], expected[1], "{options}: {sent}");
    }
}

/// `agents.limits` is for agents, and a run that follows a definition is not one.
#[test]
fn a_flag_of_a_run_wins_over_the_definition_it_follows() {
    let workspace = Workspace::new();
    workspace.configure(&json!({
        "agents": { "limits": { "requests": 1 } },
        "providers": { "mock": { "capabilities": {
            "reasoning": { "efforts": ["low", "high"] }
        } } }
    }));
    workspace.define("careful", "model: mock/large\neffort: low\n", "Work.");
    for (flags, model, effort) in [
        ([].as_slice(), "large", "low"),
        (
            &["--model", "mock/chosen", "--effort", "high"],
            "chosen",
            "high",
        ),
    ] {
        let mock = Mock::start(vec![runs("true"), says("done")]);
        let args = [&["run", "--agent", "careful"], flags, &["the session"]].concat();
        workspace.succeeds(&mock, &args);
        let requests = mock.requests();
        assert_eq!(requests.len(), 2, "{flags:?}");
        assert_eq!(requests[0]["model"], model, "{flags:?}");
        assert_eq!(requests[0]["reasoning_effort"], effort, "{flags:?}");
    }
}

#[test]
fn the_prompt_names_and_describes_each_definition_and_keeps_its_instructions_out() {
    let workspace = Workspace::new();
    let words = |count: usize| vec!["word"; count].join(" ");
    let folder = workspace.home.join("agents");
    define(&folder.join("b.md"), "long", &words(61), "Secret steps.");
    define(&folder.join("a.md"), "full", &words(60), "Other steps.");
    let mock = Mock::start(vec![says("done")]);
    workspace.succeeds(&mock, &["run", "the session"]);

    let prompt = prompt(&mock, "the session");
    let block = format!(
        "{BLOCK}\n\n- full: {}\n- long: {}...\n",
        words(60),
        words(60)
    );
    assert!(prompt.contains(&block), "{prompt}");
    assert!(!prompt.contains("steps."), "{prompt}");
}

#[test]
fn the_definitions_are_left_out_where_no_agent_can_be_started() {
    let workspace = Workspace::new();
    let run = |config: Value, args: &[&str], script: Vec<_>| {
        workspace.configure(&json!({ "agents": config }));
        let mock = Mock::start(script);
        workspace.succeeds(&mock, args);
        mock
    };
    let blocks = |mock: &Mock, task: &str| {
        let request = &mock.requests_to(task)[0];
        (offers(request, "agent"), prompt(mock, task).contains(BLOCK))
    };

    let mock = run(json!({}), &["run", "the session"], vec![says("done")]);
    assert_eq!(blocks(&mock, "the session"), (true, false), "none exist");

    workspace.define("helper", "", "Work.");
    workspace.define("worker", "commands: [job]\n", "Work.");
    let below = vec![
        to("the session", runs("agent run 'one down'")),
        to("one down", runs("agent run 'two down'")),
        to("two down", says("ok")),
        to("one down", says("ok")),
        to("the session", says("done")),
    ];
    let mock = run(json!({}), &["run", "the session"], below);
    assert_eq!(blocks(&mock, "the session"), (true, true));
    assert_eq!(blocks(&mock, "one down"), (true, true));
    assert_eq!(blocks(&mock, "two down"), (false, false), "the depth limit");

    let args = ["run", "--agent", "worker", "the session"];
    let mock = run(json!({}), &args, vec![says("done")]);
    assert_eq!(blocks(&mock, "the session"), (false, false), "narrowed");

    let off = json!({ "max_depth": 0 });
    let mock = run(off, &["run", "the session"], vec![says("done")]);
    assert_eq!(blocks(&mock, "the session"), (false, false), "agents off");
}

/// Each row is what the user set, what the project sets, and what is said about it.
#[test]
fn a_project_may_lower_what_agents_get_and_never_raise_it() {
    let raised = |key: &str, value: &str, limit: &str| {
        format!("sets agents.{key} to {value}, which raises the limit of {limit} already in effect")
    };
    let cases = [
        // Not set by the user, so the default is what counts.
        (
            json!({}),
            json!({ "max_depth": 3 }),
            raised("max_depth", "3", "2"),
        ),
        (
            json!({}),
            json!({ "caution_at": 5 }),
            raised("caution_at", "5", "4"),
        ),
        (
            json!({}),
            json!({ "max_running": 9 }),
            raised("max_running", "9", "8"),
        ),
        // Below the default and above what the user chose.
        (
            json!({ "max_depth": 1 }),
            json!({ "max_depth": 2 }),
            raised("max_depth", "2", "1"),
        ),
        (
            json!({ "limits": { "requests": 5 } }),
            json!({ "limits": { "requests": 6 } }),
            raised("limits.requests", "6", "5"),
        ),
        (
            json!({ "limits": { "tokens": 5 } }),
            json!({ "limits": { "tokens": null } }),
            "sets agents.limits.tokens to null, which would remove the limit of 5".to_owned(),
        ),
        (
            json!({ "limits": { "cost": 0.5 } }),
            json!({ "limits": null }),
            "sets agents.limits to null, which would drop the limits already in effect".to_owned(),
        ),
        // Only the user's to say, whichever way.
        (
            json!({}),
            json!({ "allow_unenforced_read_only": true }),
            "sets agents.allow_unenforced_read_only, which only user config may set".to_owned(),
        ),
        (
            json!({ "allow_unenforced_read_only": true }),
            json!({ "allow_unenforced_read_only": false }),
            "sets agents.allow_unenforced_read_only, which only user config may set".to_owned(),
        ),
    ];
    let workspace = Workspace::repo();
    let project = |config: &Value| {
        workspace.write(".servo.json", &json!({ "agents": config }).to_string());
    };
    let mock = Mock::start(Vec::new());
    for (user, asked, problem) in cases {
        workspace.configure(&json!({ "agents": user }));
        project(&asked);
        trust(&workspace, &mock);
        let output = workspace.servo(&mock, &["run", "the session"]);
        assert_eq!(output.status.code(), Some(2), "{asked}: {output:?}");
        assert!(stderr(&output).contains(&problem), "{asked}: {output:?}");
    }
    assert!(mock.requests().is_empty());

    // Lower than the defaults, and a limit where there was none.
    workspace.configure(&json!({}));
    project(&json!({
        "max_depth": 1, "caution_at": 1, "max_running": 1, "limits": { "requests": 7 }
    }));
    let mut script = vec![
        to(
            "the session",
            runs(
                "agent start 'first task'
                until agent list | grep -q running; do sleep 0.05; done
                agent start 'second task'
                agent list --json",
            ),
        ),
        // The session asks again only once it has listed them.
        to("first task", after(3, says("ok"))),
        to("second task", says("ok")),
    ];
    // How many turns the two answers take depends on when they arrive.
    script.extend((0..3).map(|_| to("the session", says("noted"))));
    let mock = Mock::start(script);
    trust(&workspace, &mock);
    workspace.succeeds(&mock, &["run", "the session"]);

    let result = printed(&mock, "the session");
    let agents: Vec<Value> = listed(&result)
        .into_iter()
        .map(|agent| json!([agent["state"], agent["limits"]["requests"]]))
        .collect();
    assert_eq!(
        agents,
        [json!(["running", 7]), json!(["queued", 7])],
        "{result}"
    );
    assert_eq!(
        result
            .matches("caution: 2 agents are running or queued")
            .count(),
        1,
        "{result}"
    );
    assert!(!offers(&mock.requests_to("first task")[0], "agent"));
}
