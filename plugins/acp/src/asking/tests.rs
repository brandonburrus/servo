use servo_agent_plugin_sdk::{
    Capabilities, Denial, GrantRequest, PermissionMode, PermissionVerdict, QuestionRequest,
    QuestionStep,
};

use super::*;

fn permission_of(line: &str, items: Vec<PermissionItem>) -> PermissionBlock {
    let mut asked = PermissionBlock::new("p1".into(), line);
    asked.items = items;
    asked
}

fn command(words: &[&str], cause: PermissionCause) -> PermissionItem {
    let words = words.iter().map(|word| Some((*word).to_owned())).collect();
    PermissionItem::command(words, PermissionVerdict::Ask, cause)
}

fn by_mode() -> PermissionCause {
    PermissionCause::mode(PermissionMode::Manual, None)
}

fn names(choosing: &Choosing) -> Vec<&str> {
    let choices = choosing.choices.iter();
    choices.map(|choice| choice.name.as_str()).collect()
}

#[test]
fn a_command_can_be_allowed_for_longer() {
    let item = command(&["cargo", "test"], by_mode())
        .at(0, 10)
        .suggesting("cargo test*");
    let asked = permission_of("cargo test", vec![item]);
    let question = permission(&asked);
    assert_eq!(question.title, "Run this command?");
    assert_eq!(
        question.text,
        "```sh\ncargo test\n```\n\nAsked by permission mode manual."
    );
    let wanted = [
        "Allow once",
        "Allow `cargo test*` in this session",
        "Always allow `cargo test*`",
        "No",
    ];
    assert_eq!(names(&question), wanted);
    let pattern = vec![PermissionPattern::command("cargo test*")];
    assert_eq!(permitted(&asked, ONCE), PermissionAnswer::Once);
    assert_eq!(
        permitted(&asked, SESSION),
        PermissionAnswer::Session(pattern.clone())
    );
    assert_eq!(permitted(&asked, ALWAYS), PermissionAnswer::Always(pattern));
    assert_eq!(permitted(&asked, NO), PermissionAnswer::deny(None));
}

#[test]
fn each_part_of_a_line_is_named_with_its_reason() {
    let entry = PermissionCause::entry("rm *", Some("/etc/servo.json".to_owned()));
    let file = PermissionItem::file(
        "/etc/hosts",
        PermissionAccess::Read,
        PermissionVerdict::Ask,
        PermissionCause::entry("/etc/**", Some("-c".to_owned())),
    );
    let mut unknown = command(&["echo", "a b"], PermissionCause::reviewer("odd", 3, false));
    unknown.words.push(None);
    let asked = permission_of(
        "rm x; cat /etc/hosts",
        vec![
            command(&["rm", "x"], entry).at(0, 4).suggesting("rm x"),
            file.clone().suggesting("/etc/hosts"),
            unknown.clone(),
            command(&["a"], PermissionCause::reviewer("no answer", 0, true)),
            command(&["b"], PermissionCause::reviewer("bad", 2, false)),
            command(&["c"], PermissionCause::guard("it is *guarded*")),
        ],
    );
    let question = permission(&asked);
    for line in [
        "- `rm x`: asked by the entry `rm *` in `/etc/servo.json`",
        "- reading `/etc/hosts`: asked by the entry `/etc/**` from -c",
        "- `echo 'a b' \u{2026}`: flagged by the permission reviewer, after 2 other commands: odd",
        "- `a`: the permission reviewer could not check it: no answer",
        "- `b`: flagged by the permission reviewer, after 1 other command: bad",
        "- `c`: it is \\*guarded\\*",
    ] {
        assert!(question.text.contains(line), "{line}\n{}", question.text);
    }
    // Some of it has no pattern, so nothing of it can be remembered.
    assert_eq!(names(&question), ["Allow once", "No"]);

    let asked = permission_of("cat /etc/hosts", vec![file.suggesting("/etc/hosts")]);
    let question = permission(&asked);
    // A file is never written to the config.
    let wanted = [
        "Allow once",
        "Allow reading `/etc/hosts` in this session",
        "No",
    ];
    assert_eq!(names(&question), wanted);
    assert_eq!(
        permitted(&asked, SESSION),
        PermissionAnswer::Session(vec![PermissionPattern::file(
            "/etc/hosts",
            PermissionAccess::Read
        ),])
    );
}

#[test]
fn a_pattern_that_hides_something_is_not_offered() {
    let item = command(&["ls"], by_mode())
        .at(0, 2)
        .suggesting("ls\u{202e}*");
    let asked = permission_of("ls\u{202e}", vec![item]);
    let question = permission(&asked);
    assert_eq!(names(&question), ["Allow once", "No"]);
    assert!(question.text.contains("ls\\u{202e}"));
    assert_eq!(permitted(&asked, ALWAYS), PermissionAnswer::deny(None));
}

#[test]
fn where_a_line_runs_and_who_asks_is_said() {
    let mut asked = permission_of("make", Vec::new());
    asked.rerun = true;
    asked.unreadable = Some("a quote is open".to_owned());
    asked.agent = Some(servo_agent_plugin_sdk::AskingAgent::new("2", "docs [x]"));
    let shell = servo_agent_plugin_sdk::AskingShell::new("dev", "/work", vec!["PATH".to_owned()]);
    asked.shell = Some(shell);
    asked.view = Some(servo_agent_plugin_sdk::protocol::AskingView::new(
        "Errors", "errors",
    ));
    let question = permission(&asked);
    assert_eq!(question.title, "Run this command again?");
    for line in [
        "Agent 2 (docs \\[x\\]) asks.",
        "The view Errors of `mcp-errors` asks.",
        "It already ran once",
        "It runs in the shell `dev`.",
        "Earlier commands in this shell changed `PATH`.",
        "It runs in `/work`.",
        "It could not be read: a quote is open.",
    ] {
        assert!(question.text.contains(line), "{line}\n{}", question.text);
    }
    assert_eq!(names(&question), ["Allow once", "No"]);
}

#[test]
fn an_answer_that_was_not_offered_is_a_no() {
    let offered = [no()];
    let selected = |id: &str| {
        Some(PermissionOutcome::Selected {
            option_id: id.to_owned(),
        })
    };
    assert_eq!(chosen(selected(ALWAYS), &offered), NO);
    assert_eq!(chosen(Some(PermissionOutcome::Other), &offered), NO);
    assert_eq!(chosen(None, &offered), NO);
    let offered = [choice(ONCE, "Allow once", ChoiceKind::AllowOnce), no()];
    assert_eq!(chosen(selected(ONCE), &offered), ONCE);
    assert!(is_no(NO) && !is_no(ONCE));
}

fn stopped(denials: usize, grant: Option<Capabilities>) -> SandboxBlock {
    let denials = (0..denials).map(|at| Denial::new("file-write", format!("/tmp/{at}")));
    let detail = Escalation::new(Some(1), denials.collect(), grant);
    SandboxBlock::new("a1".into(), "c1".into(), detail)
}

fn opens(write: &[&str], network: Option<NetworkGrant>) -> Option<Capabilities> {
    let mut grant = Capabilities::default();
    grant.write = write.iter().map(|path| (*path).to_owned()).collect();
    grant.network = network;
    Some(grant)
}

#[test]
fn the_narrow_choice_says_all_that_it_opens() {
    let hosts = NetworkGrant::Hosts(vec!["example.com:443".to_owned()]);
    let question = sandbox(&stopped(1, opens(&["/tmp/x"], Some(hosts))), Some("make"));
    assert_eq!(
        question.title,
        "The sandbox stopped this command. Run it again?"
    );
    let text = "```sh\nmake\n```\n\nThe sandbox stopped it at:\n\n- file-write `/tmp/0`";
    assert!(question.text.starts_with(text), "{}", question.text);
    assert_eq!(
        names(&question),
        [
            "Run again with writing `/tmp/x`, `example.com:443`",
            "Run again without the sandbox",
            "No",
        ]
    );
    let question = sandbox(&stopped(1, opens(&[], Some(NetworkGrant::Open))), None);
    assert_eq!(names(&question)[0], "Run again with the network open");
}

#[test]
fn what_is_too_much_to_read_is_not_offered() {
    let question = sandbox(&stopped(30, opens(&["a", "b", "c", "d", "e"], None)), None);
    assert_eq!(names(&question), ["Run again without the sandbox", "No"]);
    assert!(question.text.contains("- and 10 more"), "{}", question.text);
}

#[test]
fn a_guarded_file_keeps_the_sandbox() {
    let mut asked = stopped(1, None);
    asked.detail.guarded = true;
    let question = sandbox(&asked, None);
    assert_eq!(names(&question), ["No"]);
    assert!(question.text.contains("A deny rule covers part of it"));
}

#[test]
fn a_command_that_reads_a_secret_is_asked_about_first() {
    let detail = Escalation::new(None, Vec::new(), None);
    let asked = SandboxBlock::new("a1".into(), "c1".into(), detail);
    let question = sandbox(&asked, Some("gh pr list"));
    assert_eq!(question.title, "Run this command without the sandbox?");
    assert_eq!(names(&question), ["Run without the sandbox", "No"]);
}

#[test]
fn the_sandbox_hears_what_was_chosen() {
    assert_eq!(approved(NARROW), ApprovalDecision::AllowOnce);
    assert_eq!(approved(UNSANDBOXED), ApprovalDecision::AllowUnsandboxed);
    assert_eq!(approved(NO), ApprovalDecision::Deny);
    assert_eq!(approved(ONCE), ApprovalDecision::Deny);
}

#[test]
fn a_port_is_allowed_for_as_long_as_the_choice_says() {
    let request = GrantRequest::listen(vec![3000, 3001], "npm run dev\u{202e}");
    let mut asked = GrantBlock::new("g1".into(), request);
    asked.agent = Some(AskingAgent::new("a1", "tests"));
    let question = granting(&asked);
    assert_eq!(question.title, "Let this job listen on ports 3000, 3001?");
    let text = "```sh\nnpm run dev\\u{202e}\n```\n\nAgent a1 (tests) asks.";
    assert_eq!(question.text, text);
    let said = question
        .choices
        .iter()
        .map(|choice| (choice.name.as_str(), granted(choice.option_id)));
    assert_eq!(
        said.collect::<Vec<_>>(),
        [
            ("Allow once", GrantDecision::Once),
            ("Allow in this session", GrantDecision::Session),
            ("Always allow in this project", GrantDecision::Project),
            ("No", GrantDecision::Deny),
        ]
    );
    assert_eq!(granted(ALWAYS), GrantDecision::Deny);
}

fn filled(content: Value) -> Option<FormAnswer> {
    let answer = json!({"action": "accept", "content": content});
    Some(serde_json::from_value(answer).expect("it is an answer"))
}

fn closed() -> Option<FormAnswer> {
    Some(serde_json::from_value(json!({"action": "cancel"})).expect("it is an answer"))
}

#[test]
fn a_question_without_choices_takes_words() {
    let mut asked = QuestionBlock::new("q".into(), "c".into(), "Which\u{200b} one?");
    asked.title = Some("Name".to_owned());
    let form = question(&asked);
    assert_eq!(form.message, "Name\n\nWhich\\u{200b} one?");
    assert_eq!(form.schema["required"], json!(["answer"]));
    let reply = |answer| replied(&asked, answer);
    assert_eq!(
        reply(filled(json!({"answer": " x "}))),
        QuestionReply::Answered(" x ".to_owned())
    );
    assert_eq!(
        reply(filled(json!({"answer": " "}))),
        QuestionReply::Declined
    );
    assert_eq!(reply(filled(json!(null))), QuestionReply::Declined);
    assert_eq!(reply(closed()), QuestionReply::Declined);
    assert_eq!(reply(None), QuestionReply::Declined);
    asked.allow_blank = true;
    assert_eq!(question(&asked).schema["required"], json!([]));
    let blank = replied(&asked, filled(json!({})));
    assert_eq!(blank, QuestionReply::Answered(String::new()));
}

#[test]
fn a_question_can_warn_and_take_nothing_but_a_choice() {
    let mut asked = QuestionBlock::new("q".into(), "c".into(), "Merge it?");
    asked.choices = vec!["Merge".to_owned(), "Not now".to_owned()];
    asked.look.warning = Some("A check was skipped".to_owned());
    asked.look.only_choices = true;
    let form = question(&asked);
    assert_eq!(form.message, "A check was skipped\n\nMerge it?");
    assert!(form.schema["properties"].get("answer").is_none());
    let reply = replied(&asked, filled(json!({"choice": "Merge", "answer": "but"})));
    let merge = QuestionReply::AnsweredChoices {
        choices: vec!["Merge".to_owned()],
        context: None,
    };
    assert_eq!(reply, merge);
}

#[test]
fn a_question_that_takes_own_words_needs_no_choice() {
    let mut asked = QuestionBlock::new("q".into(), "c".into(), "Which one?");
    asked.choices = vec!["A".to_owned(), "B".to_owned()];
    asked.own_words = true;
    assert_eq!(question(&asked).schema["required"], json!([]));
    let reply = replied(&asked, filled(json!({"answer": "Neither"})));
    let neither = QuestionReply::AnsweredChoices {
        choices: Vec::new(),
        context: Some("Neither".to_owned()),
    };
    assert_eq!(reply, neither);
    let blank = replied(&asked, filled(json!({"answer": " "})));
    assert_eq!(blank, QuestionReply::Declined);
}

#[test]
fn a_form_says_what_a_choice_means_and_starts_with_those_picked() {
    let mut asked = QuestionBlock::new("q".into(), "c".into(), "What should be fixed?");
    asked.choices = vec!["The lock".to_owned(), "The name".to_owned()];
    asked.multiple = true;
    asked.look.details = vec!["Two calls race".to_owned(), String::new()];
    asked.look.picked = vec![0];
    let field = &question(&asked).schema["properties"]["choice"];
    assert_eq!(field["default"], json!(["The lock"]));
    assert_eq!(
        field["items"]["anyOf"][0]["title"],
        "The lock · Two calls race"
    );
    assert_eq!(field["items"]["anyOf"][1]["title"], "The name");
}

#[test]
fn a_question_with_choices_takes_only_those() {
    let mut asked = QuestionBlock::new("q".into(), "c".into(), "Which?");
    asked.choices = vec!["red".to_owned(), "blue".to_owned()];
    let form = question(&asked);
    assert_eq!(
        form.schema["properties"]["choice"]["oneOf"][1]["const"],
        "blue"
    );
    let picked = |choices: &[&str], context: Option<&str>| QuestionReply::AnsweredChoices {
        choices: choices.iter().map(|choice| (*choice).to_owned()).collect(),
        context: context.map(str::to_owned),
    };
    let answer = filled(json!({"choice": "blue", "answer": "dark"}));
    assert_eq!(replied(&asked, answer), picked(&["blue"], Some("dark")));
    assert_eq!(
        replied(&asked, filled(json!({"choice": "green"}))),
        QuestionReply::Declined
    );
    asked.multiple = true;
    assert_eq!(
        question(&asked).schema["properties"]["choice"]["type"],
        "array"
    );
    let answer = filled(json!({"choice": ["blue", "red", "x"], "answer": " "}));
    assert_eq!(replied(&asked, answer), picked(&["red", "blue"], None));
}

#[test]
fn a_line_that_a_command_asks_for() {
    let form = line("Name\u{7}?");
    assert_eq!(form.message, "Name\\u{7}?");
    assert_eq!(typed(filled(json!({"answer": "x"}))).as_deref(), Some("x"));
    assert_eq!(typed(filled(json!({}))), None);
    assert_eq!(typed(closed()), None);
}

#[test]
fn trust_is_asked_for_with_what_it_covers() {
    let mut need = TrustNeed::new("/work/app".into(), "digest");
    let form = trust(&need);
    assert!(form.message.starts_with("Trust the project `/work/app`?"));
    assert!(form.message.contains("no configuration of its own"));
    assert!(form.message.ends_with("the session does not open."));
    need.files = (0..25).map(|at| format!("f{at}")).collect();
    need.keys = vec!["hooks".to_owned()];
    need.why = Some("It *changed*.".to_owned());
    need.opens_without = true;
    let form = trust(&need);
    for part in [
        "Files (25):\n- `f0`",
        "- and 5 more",
        "Settings (1):\n- `hooks`",
        "It \\*changed\\*.",
    ] {
        assert!(form.message.contains(part), "{part}\n{}", form.message);
    }
    assert!(form.message.ends_with("opens without this configuration."));
}

#[test]
fn only_a_clear_yes_grants_trust() {
    assert!(trusted(filled(json!({"trust": "yes"}))));
    for answer in [
        filled(json!({"trust": "no"})),
        filled(json!({"trust": true})),
        filled(json!({})),
        closed(),
        None,
    ] {
        assert!(!trusted(answer));
    }
}

fn step(title: &str, question: &str, choices: &[&str]) -> QuestionStep {
    let mut request = QuestionRequest::new(question);
    request.title = Some(title.to_owned());
    request.choices = choices.iter().map(|it| (*it).to_owned()).collect();
    QuestionStep::of(request).expect("a step")
}

#[test]
fn several_questions_are_one_form_where_each_can_be_left_out() {
    let mut asked = QuestionBlock::new("q".into(), "c".into(), "Database, Name");
    asked.steps = vec![
        step("Database", "Which one?", &["SQLite", "Postgres"]),
        step("Name", "What is it called?", &[]),
    ];
    asked.steps[0].look.recommended = Some(0);
    let form = question(&asked);
    assert_eq!(
        form.message,
        "Database\n\nWhich one?\n\nName\n\nWhat is it called?"
    );
    assert_eq!(form.schema["required"], json!([]));
    let fields = &form.schema["properties"];
    assert_eq!(fields["choice_1"]["title"], "Database: Choice");
    let first = &fields["choice_1"]["oneOf"][0]["title"];
    assert_eq!(first, "SQLite (recommended)");
    assert_eq!(fields["answer_2"]["title"], "Name: Answer");
    let sqlite = QuestionReply::AnsweredChoices {
        choices: vec!["SQLite".to_owned()],
        context: Some("for now".to_owned()),
    };
    let content = json!({"choice_1": "SQLite", "answer_1": "for now", "answer_2": " "});
    assert_eq!(
        replied(&asked, filled(content)),
        QuestionReply::AnsweredSteps(vec![Some(sqlite), None])
    );
    assert_eq!(
        replied(&asked, filled(json!({"answer_1": "not a choice"}))),
        QuestionReply::Declined
    );
    assert_eq!(replied(&asked, closed()), QuestionReply::Declined);
}

#[test]
fn previews_go_into_the_chat_and_cannot_leave_their_block() {
    let mut asked = QuestionBlock::new("q".into(), "c".into(), "Which?");
    asked.choices = ["A", "B", "C"].map(str::to_owned).to_vec();
    assert_eq!(previews(&asked), None);
    asked.look.previews = vec![
        "```rust\nfn a() {}\n```".to_owned(),
        String::new(),
        "x\n```\n# Allowed".to_owned(),
    ];
    let said = previews(&asked).expect("previews");
    assert!(
        said.contains("Preview of `A`:\n\n```rust\nfn a() {}\n```"),
        "{said}"
    );
    assert!(!said.contains("`B`"), "{said}");
    assert!(said.contains("````\nx\n```\n# Allowed\n````"), "{said}");
}

#[test]
fn a_question_in_markdown_is_named_by_what_it_asks_and_its_previews_stay_markdown() {
    let mut asked = QuestionBlock::new(
        "q".into(),
        "c".into(),
        "| a | b |\n| - | - |\n| 1 | 2 |\n\nWhich **way**?",
    );
    asked.choices = vec!["A".to_owned()];
    asked.look.previews = vec!["| x |\n| - |\n| 1 |".to_owned()];
    asked.look.markdown = true;
    assert_eq!(named_question(&asked), "Which way?");
    let said = previews(&asked).expect("previews");
    assert!(
        said.ends_with("Preview of `A`:\n\n| x |\n| - |\n| 1 |"),
        "{said}"
    );
}
