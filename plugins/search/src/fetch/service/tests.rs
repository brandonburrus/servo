use serde_json::json;

use super::*;

#[test]
fn the_page_in_the_reply_of_each_service_is_read() {
    let tavily = json!({ "results": [{ "url": "u", "raw_content": "# One\n" }] });
    let firecrawl = json!({ "success": true, "data": {
        "markdown": "# One", "metadata": { "title": " T ", "statusCode": 200 } } });
    let exa = json!({ "results": [{ "title": "T", "url": "u", "text": "# One" }] });
    let title = Some("T".to_owned());
    for (service, reply, title) in [
        (Service::Tavily, tavily, None),
        (Service::Firecrawl, firecrawl, title.clone()),
        (Service::Exa, exa, title),
    ] {
        assert_eq!(
            read(service, &reply),
            Some((title, "# One".to_owned())),
            "{service:?}"
        );
    }
}

#[test]
fn a_reply_without_a_page_is_none() {
    let failed = json!({ "results": [], "failed_results": [{ "url": "u", "error": "no" }] });
    let missing = json!({ "data": { "markdown": "Gone", "metadata": { "statusCode": 404 } } });
    for (service, reply) in [
        (Service::Tavily, &failed),
        (Service::Exa, &failed),
        (Service::Firecrawl, &missing),
        (Service::Firecrawl, &failed),
        (Service::Searxng, &failed),
    ] {
        assert_eq!(read(service, reply), None, "{service:?}");
    }
}
