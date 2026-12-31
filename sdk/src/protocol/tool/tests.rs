use super::*;

/// The spec's JSON is the contract the model sees, so drift here is a wire
/// change, not a refactor.
#[test]
fn bash_schema_matches_the_spec() {
    let expected = json!({
        "type": "function",
        "function": {
            "name": "bash",
            "description": bash_tool_description(DefaultTimeout::default()),
            "parameters": {
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "Bash command to run."
                    },
                    "description": {
                        "type": "string",
                        "description": DESCRIPTION_PARAM
                    },
                    "dir": {
                        "type": "string",
                        "description": DIR_PARAM
                    },
                    "timeout": {
                        "type": "integer",
                        "description": "Seconds before the command is killed. Default 120."
                    },
                    "shell": {
                        "type": "string",
                        "description": SHELL_PARAM
                    }
                },
                "required": ["description", "command"]
            }
        }
    });
    assert_eq!(
        serde_json::to_value(bash_tool_schema(DefaultTimeout::default())).unwrap(),
        expected
    );
}

#[test]
fn dir_is_optional_and_timeout_is_in_seconds() {
    let schema = serde_json::to_value(bash_tool_schema(DefaultTimeout::default())).unwrap();
    let parameters = &schema["function"]["parameters"];
    assert_eq!(parameters["properties"]["dir"]["type"], "string");
    assert_eq!(parameters["properties"]["timeout"]["type"], "integer");
    assert!(
        parameters["properties"]["timeout_s"].is_null(),
        "the argument is `timeout`; the unit lives in its description"
    );
    assert!(
        !parameters["required"]
            .as_array()
            .expect("required is an array")
            .iter()
            .any(|name| name == "dir"),
        "dir is optional"
    );
}

/// Nothing that only a shell has is offered where there is none, and a stored call still reads
/// the same.
#[test]
fn a_tool_without_a_shell_offers_nothing_of_one() {
    let [tool] = &ToolDefinition::commands_with_timeout(45)[..] else {
        panic!("one tool");
    };
    assert_eq!(tool.function.name, BASH_TOOL_NAME);
    let parameters = &tool.function.parameters;
    let declared = parameters["properties"].as_object().expect("properties");
    let declared: Vec<&String> = declared.keys().collect();
    assert_eq!(declared, ["description", "command", "timeout"]);
    assert_eq!(
        parameters["properties"]["timeout"]["description"],
        "Seconds before the command is stopped. Default 45."
    );
}

/// A model writes the arguments in this order, and the description is what a person
/// reads while the command is still on its way.
#[test]
fn the_description_is_declared_first() {
    let schema = bash_tool_schema(DefaultTimeout::default());
    let declared: Vec<&String> = schema.function.parameters["properties"]
        .as_object()
        .expect("properties")
        .keys()
        .collect();
    assert_eq!(
        declared,
        ["description", "command", "dir", "timeout", "shell"]
    );
}

#[test]
fn the_default_timeout_it_states_is_the_one_given() {
    let schema = bash_tool_schema(DefaultTimeout::Kills(45));
    assert_eq!(
        schema.function.parameters["properties"]["timeout"]["description"],
        "Seconds before the command is killed. Default 45."
    );
}

/// Where a long command becomes a job, the model reads when that happens, and that only
/// a `timeout` of its own kills one.
#[test]
fn a_default_that_makes_a_job_says_so() {
    let function = bash_tool_schema(DefaultTimeout::BecomesJob(45)).function;
    assert!(
        function.description.contains(
            "Without it, a command still running after 45 seconds goes on as a background job, \
             and you are woken when it ends."
        ),
        "{}",
        function.description
    );
    assert_eq!(
        function.parameters["properties"]["timeout"]["description"],
        "Seconds before the command is killed. Omit to let a long command go on as a job."
    );
}

const CWD: &str = "/work/repo";
const HOME: &str = "/home/u";

fn resolved(dir: Option<&str>) -> PathBuf {
    resolve_dir(Path::new(CWD), dir, Some(Path::new(HOME)))
}

#[test]
fn a_dir_that_starts_with_a_slash_is_absolute() {
    assert_eq!(resolved(None), PathBuf::from(CWD));
    assert_eq!(resolved(Some("/tmp/x")), PathBuf::from("/tmp/x"));
}

#[test]
fn a_relative_dir_is_appended_to_the_cwd() {
    assert_eq!(
        resolved(Some("crates/core")),
        PathBuf::from("/work/repo/crates/core")
    );
    assert_eq!(
        resolved(Some("../other")),
        PathBuf::from("/work/repo/../other")
    );
    assert_eq!(resolved(Some("")), PathBuf::from(CWD));
}

#[test]
fn a_leading_tilde_expands_to_the_home_directory() {
    assert_eq!(resolved(Some("~")), PathBuf::from(HOME));
    assert_eq!(resolved(Some("~/src")), PathBuf::from("/home/u/src"));
}

/// `~user` is left alone: resolving it means reading another user's home out
/// of the password database, and a shell would not necessarily agree.
#[test]
fn another_users_tilde_is_not_expanded() {
    assert_eq!(
        resolved(Some("~root/src")),
        PathBuf::from("/work/repo/~root/src")
    );
}

/// Without a home directory there is nothing to expand to, so the path stays
/// literal and later fails the existence check instead of guessing.
#[test]
fn a_tilde_without_a_home_stays_literal() {
    let cwd = Path::new(CWD);
    assert_eq!(
        resolve_dir(cwd, Some("~"), None),
        PathBuf::from("/work/repo/~")
    );
    assert_eq!(
        resolve_dir(cwd, Some("~/src"), None),
        PathBuf::from("/work/repo/~/src")
    );
}

/// The label is what a person reads instead of the command, so it may not be
/// optional.
#[test]
fn description_is_required() {
    let schema = serde_json::to_value(bash_tool_schema(DefaultTimeout::default())).unwrap();
    let required = schema["function"]["parameters"]["required"]
        .as_array()
        .expect("required is an array")
        .clone();
    assert!(
        required.iter().any(|name| name == "description"),
        "{required:?}"
    );
}

#[test]
fn offers_exactly_one_tool() {
    let tools = ToolDefinition::bash();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].function.name, BASH_TOOL_NAME);
}

/// `session` is the one deliberate deviation from the spec's schema.
#[test]
fn omits_the_session_parameter() {
    let schema = serde_json::to_value(bash_tool_schema(DefaultTimeout::default())).unwrap();
    assert!(schema["function"]["parameters"]["properties"]["session"].is_null());
}

#[test]
fn a_shells_name_is_short_and_plain() {
    let named = |name: &str| {
        BashArgs::new("ls".to_owned(), "List".to_owned(), None, None)
            .with_shell(Some(name.to_owned()))
            .has_valid_shell()
    };
    for name in ["py", "a", "api-2_x", &"a".repeat(32)] {
        assert!(named(name), "{name}");
    }
    for name in ["", "Py", "a b", "a/b", "a\n", "é", &"a".repeat(33)] {
        assert!(!named(name), "{name:?}");
    }
    let clean = BashArgs::new("ls".to_owned(), "List".to_owned(), None, None);
    assert!(clean.has_valid_shell(), "a call can name none");
}
