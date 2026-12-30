use super::*;

fn query(line: &str) -> Query {
    let argv: Vec<String> = line.split(' ').map(str::to_owned).collect();
    Query::read(&argv).expect("a query")
}

fn sent(service: Service, line: &str) -> Request {
    let access = Access::Key(service, SecretValue::new("the-key"));
    request(&access, &query(line)).expect("a request")
}

fn body(request: &Request) -> &Value {
    match &request.sends {
        Sends::Json(body) => body,
        Sends::Parameters(parameters) => panic!("a body: {parameters:?}"),
    }
}

#[test]
fn each_service_gets_the_options_in_its_own_words() {
    let tavily = sent(Service::Tavily, "--site a.com --since week --limit 3 rust");
    assert_eq!(tavily.path, "/search");
    assert_eq!(
        *body(&tavily),
        json!({
            "query": "rust", "max_results": 3, "search_depth": "basic",
            "include_domains": ["a.com"], "time_range": "week",
        })
    );
    let firecrawl = sent(Service::Firecrawl, "--exclude a.com --since month rust");
    assert_eq!(firecrawl.path, "/v2/search");
    assert_eq!(
        *body(&firecrawl),
        json!({"query": "rust", "limit": 5, "excludeDomains": ["a.com"], "tbs": "qdr:m"})
    );
    let exa = sent(Service::Exa, "--site a.com --since year rust");
    let start = body(&exa)["startPublishedDate"].as_str().expect("a date");
    let start: Timestamp = start.parse().expect("a date");
    let days = (Timestamp::now().as_second() - start.as_second()) / 86_400;
    assert_eq!(days, 365);
    assert_eq!(body(&exa)["numResults"], 5);
    assert_eq!(body(&exa)["includeDomains"], json!(["a.com"]));
    let access = Access::Server("https://a.com".to_owned());
    let searxng = request(&access, &query("--since day rust")).expect("a request");
    let Sends::Parameters(parameters) = searxng.sends else {
        panic!("parameters");
    };
    let expected = [("format", "json"), ("q", "rust"), ("time_range", "day")];
    assert_eq!(
        parameters,
        expected.map(|(name, value)| (name, value.to_owned()))
    );
}

#[test]
fn the_key_is_only_in_its_header_and_not_in_a_debug_text() {
    for service in [Service::Tavily, Service::Firecrawl, Service::Exa] {
        let request = sent(service, "rust");
        let (name, value) = request.key.as_ref().expect("a key");
        let bare = service == Service::Exa;
        assert_eq!(name, if bare { "x-api-key" } else { "authorization" });
        let expected = if bare { "the-key" } else { "Bearer the-key" };
        assert_eq!(value, expected);
        assert!(!format!("{request:?}").contains("the-key"));
        let broken = Access::Key(service, SecretValue::new("a\nb"));
        assert!(super::request(&broken, &query("rust")).is_none());
    }
}

#[test]
fn only_searxng_lacks_options() {
    let line = |line| Service::Searxng.lacks(&query(line));
    assert_eq!(line("--site a.com rust"), Some("--site"));
    assert_eq!(line("--exclude a.com rust"), Some("--exclude"));
    assert_eq!(line("--since week rust"), Some("--since week"));
    assert_eq!(line("--since year rust"), None);
    let all = query("--site a.com --since week rust");
    for service in [Service::Tavily, Service::Firecrawl, Service::Exa] {
        assert_eq!(service.lacks(&all), None);
    }
}

#[test]
fn each_reply_is_read() {
    let page = |date: Option<&str>| Found::new("T", "https://a.com", date, "E");
    let replies = [
        (
            Service::Tavily,
            json!({"results": [
                {"title": "T", "url": "https://a.com", "content": "E", "score": 0.9,
                 "published_date": "2026-01-02"},
                {"title": "bad", "url": "mailto:a@a.com", "content": ""},
            ]}),
            Some("2026-01-02"),
        ),
        (
            Service::Firecrawl,
            json!({"success": true, "data": {"web": [
                {"title": "T", "url": "https://a.com", "description": "E", "position": 1}
            ]}}),
            None,
        ),
        (
            Service::Exa,
            json!({"results": [
                {"title": "T", "url": "https://a.com", "highlights": ["E"],
                 "publishedDate": "2026-01-02T00:00:00.000Z", "id": "x"}
            ]}),
            Some("2026-01-02"),
        ),
        (
            Service::Searxng,
            json!({"query": "q", "results": [
                {"title": "T", "url": "https://a.com", "content": "E", "publishedDate": null}
            ]}),
            None,
        ),
    ];
    for (service, reply, date) in replies {
        let read = results(service, &reply, 5).expect("a reply");
        assert_eq!(read, [page(date).expect("a page")], "{service:?}");
        assert_eq!(results(service, &reply, 0), Some(Vec::new()));
        for other in [json!({}), json!([]), json!({"results": 1, "data": 1})] {
            assert_eq!(results(service, &other, 5), None, "{service:?} {other}");
        }
    }
    let empty = json!({"success": true, "data": {}});
    assert_eq!(results(Service::Firecrawl, &empty, 5), Some(Vec::new()));
}
