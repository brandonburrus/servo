use super::*;

fn web(address: &str) -> Draft {
    Draft {
        way: Some(Way::Web),
        address: address.to_owned(),
        ..Draft::default()
    }
}

fn program(line: &str) -> Draft {
    Draft {
        way: Some(Way::Program),
        program: line.to_owned(),
        ..Draft::default()
    }
}

#[test]
fn a_name_goes_by_the_address_or_the_program() {
    for (draft, name) in [
        (web("https://mcp.linear.app/mcp"), "linear"),
        (web("https://docs.shop.example/mcp"), "docs"),
        (web("https://mcp.com"), "server"),
        (program("npx -y @acme/calendar-mcp"), "calendar"),
        (program("github-mcp-server stdio"), "github"),
        (program("./tools/deploy_mcp.sh --env staging"), "deploy-sh"),
        (program("uvx mcp-server-git@2.0"), "git"),
        (program("npx"), "server"),
    ] {
        assert_eq!(draft.guess(), name);
    }
}

#[test]
fn json_is_taken_as_documentation_shows_it() {
    let server = r#"{ "url": "https://maps.example.com/mcp" }"#;
    for (text, named) in [
        (server.to_owned(), None),
        (format!(r#"{{ "maps": {server} }}"#), Some("maps")),
        (
            format!(r#"{{ "mcpServers": {{ "maps": {server} }} }}"#),
            Some("maps"),
        ),
    ] {
        assert_eq!(named_in(&text).as_deref(), named, "{text}");
        let draft = Draft {
            way: Some(Way::Json),
            json: text,
            ..Draft::default()
        };
        assert_eq!(draft.steps().contains(&Step::Name), named.is_none());
        let def = draft.def("maps", None).expect("one server");
        assert_eq!(def.transport.kind(), "http");
    }
}

#[test]
fn answers_that_cannot_be_taken_say_what_to_give() {
    let taken = |name: &str| name == "linear";
    let refused = |step, text: &str| {
        let mut draft = match step {
            Step::Json => Draft {
                way: Some(Way::Json),
                ..Draft::default()
            },
            Step::Address => web(""),
            _ => program("prog"),
        };
        draft
            .take(step, PageAnswer::Typed(text.to_owned()), taken)
            .expect_err("it is refused")
    };
    for (step, text, says) in [
        (Step::Address, "", "starts with https://"),
        (Step::Address, "http://example.com/mcp", "http"),
        (Step::Program, " ", "Give the program"),
        (Step::Program, "sh -c 'x", "quote"),
        (Step::Key, "", "Give the key"),
        (Step::Name, "Linear", "small letters"),
        (Step::Name, "linear", "already a server called linear"),
        (
            Step::Name,
            "a-name-that-is-longer-than-it-may-be",
            "at most 28",
        ),
        (Step::Json, "{", "JSON"),
        (
            Step::Json,
            r#"{"linear":{"command":"x"}}"#,
            "already a server called linear",
        ),
    ] {
        let problem = refused(step, text);
        assert!(problem.contains(says), "{text:?}: {problem}");
        assert!(!problem.contains("servo mcp"), "{problem}");
    }
}
