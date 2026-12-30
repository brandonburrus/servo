use super::*;

fn query(line: &str) -> Query {
    let argv: Vec<_> = line.split_whitespace().map(str::to_owned).collect();
    Query::read(&argv).expect("a query")
}

fn asks(line: &str) -> (&'static str, Value) {
    let request = request(&query(line));
    assert!(request.key.is_none());
    match request.sends {
        Sends::Json(body) => (request.path, body),
        Sends::Parameters(_) => panic!("a body"),
    }
}

fn reply(text: &str) -> Vec<u8> {
    let result = json!({"content": [{"type": "text", "text": text}]});
    json!({"jsonrpc": "2.0", "id": 1, "result": result})
        .to_string()
        .into_bytes()
}

#[test]
fn a_filter_needs_the_other_tool() {
    let (path, body) = asks("--limit 3 rust async");
    assert_eq!(path, "/mcp");
    assert_eq!(body["method"], "tools/call");
    assert_eq!(body["params"]["name"], "web_search_exa");
    let arguments = &body["params"]["arguments"];
    assert_eq!(arguments["query"], "rust async");
    assert_eq!(arguments["numResults"], 3);

    for (line, name) in [
        ("--site a.com rust", "includeDomains"),
        ("--exclude a.com rust", "excludeDomains"),
        ("--since week rust", "startPublishedDate"),
    ] {
        let (path, body) = asks(line);
        assert_eq!(path, "/mcp?tools=web_search_advanced_exa");
        assert_eq!(body["params"]["name"], "web_search_advanced_exa");
        assert!(!body["params"]["arguments"][name].is_null(), "{line}");
    }
}

#[test]
fn a_text_of_results_is_read() {
    let text = "Note: 1 notice\n\nTitle: One\nURL: https://a.com/1\nPublished: 2026-03-04T00:00:00.000Z\n\
                Author: N/A\nHighlights:\nfirst\n\n---\n\nstill the first\n\n---\n\n\
                Title: N/A\nURL: https://a.com/2\nPublished: N/A\nAuthor: N/A\nText: second\n\n---\n\n\
                Title: Three\nURL: file:///etc/passwd\nPublished: N/A\nAuthor: N/A";
    let found = results(&reply(text), 5).expect("results");
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].title, "One");
    assert_eq!(found[0].date.as_deref(), Some("2026-03-04"));
    assert_eq!(found[0].excerpt, "first still the first");
    assert_eq!(found[1].title, "https://a.com/2");
    assert_eq!(
        (found[1].date.as_ref(), found[1].excerpt.as_str()),
        (None, "second")
    );
    assert_eq!(results(&reply(text), 1).expect("results").len(), 1);
}

#[test]
fn json_and_an_empty_reply_are_read() {
    let json = json!({"results": [{
        "title": "One", "url": "https://a.com/1", "highlights": ["No search results found.", "b"],
    }]});
    let found = results(&reply(&json.to_string()), 5).expect("results");
    assert_eq!(found[0].excerpt, "No search results found. … b");
    let none = "No search results found. Please try a different query.";
    assert_eq!(results(&reply(none), 5), Ok(Vec::new()));
}

#[test]
fn a_refusal_and_a_reply_of_another_kind_are_told_apart() {
    let error = |meta: Value| {
        let result = json!({"content": [], "isError": true, "_meta": meta});
        results(json!({"result": result}).to_string().as_bytes(), 5)
    };
    assert_eq!(
        error(json!({"ai.exa/rateLimited": true})),
        Err(Failure::Limit)
    );
    assert!(matches!(error(json!({})), Err(Failure::NoAnswer(_))));
    for body in ["", "<html>", r#"{"error":{"code":1}}"#] {
        assert!(matches!(
            results(body.as_bytes(), 5),
            Err(Failure::NoAnswer(_))
        ));
    }
    assert!(matches!(
        results(&reply("hello"), 5),
        Err(Failure::NoAnswer(_))
    ));
}
