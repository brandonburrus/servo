use std::path::Path;

use super::*;
use crate::testing::{Fake, eventually, resolved};
use servo_agent_sdk::{SecretsHandle, reference_block};

async fn listed() -> Resources {
    let source = unlisted(Fake::offering());
    let docs = source.connections.get("docs").expect("the server");
    docs.current_offers(Path::new("/work"))
        .await
        .expect("listed");
    source
}

fn unlisted(fake: Fake) -> Resources {
    let mut servers = resolved(&["docs", "deploys"]);
    servers
        .servers
        .get_mut("deploys")
        .expect("the server")
        .approved = false;
    let connections = Connections::new(servers, &SecretsHandle::new(), Arc::new(fake));
    Resources::new(Arc::new(connections))
}

fn values(completions: &Completions) -> Vec<&str> {
    let rows = completions.rows.iter();
    rows.map(|row| row.value.as_str()).collect()
}

#[tokio::test]
async fn a_name_is_a_resource_only_after_a_server_that_may_be_used() {
    let source = listed().await;
    assert!(source.holds("docs:guide://money", false));
    assert!(source.holds("docs:", false));
    assert!(!source.holds("docs", false));
    assert!(!source.holds("./docs:notes", false));
    assert!(!source.holds("other:guide://money", false));
    assert!(
        !source.holds("deploys:guide://money", false),
        "not approved"
    );
}

#[tokio::test]
async fn resources_are_found_by_title_name_and_address() {
    let source = listed().await;
    assert_eq!(
        values(&source.complete("round").await),
        ["docs:guide://money"]
    );
    assert_eq!(
        values(&source.complete("logo").await),
        ["docs:guide://logo"]
    );
    assert_eq!(
        values(&source.complete("docs:guide").await),
        ["docs:guide://money", "docs:guide://logo"]
    );
    assert_eq!(values(&source.complete("do").await), ["docs:"]);
    let row = &source.complete("round").await.rows[0];
    assert_eq!(row.label.as_deref(), Some("Money and rounding"));
    assert_eq!(row.detail, "docs: How prices are stored and rounded.");
}

#[tokio::test]
async fn the_server_suggests_what_goes_in_an_address() {
    let source = listed().await;
    assert_eq!(values(&source.complete("api").await), ["docs:api://"]);
    let first = source.complete("docs:api://ord").await;
    assert!(first.reading, "the server is being asked");
    eventually("the server has answered", || async {
        values(&source.complete("docs:api://ord").await)
            == ["docs:api://orders", "docs:api://order-lines"]
    })
    .await;
}

#[tokio::test]
async fn typing_the_name_of_a_server_starts_it() {
    let source = unlisted(Fake::offering());
    assert!(source.complete("doc").await.rows.is_empty());
    assert!(source.complete("docs:").await.reading);
    eventually("the server has listed them", || async {
        source.complete("docs:").await.rows.len() == 3
    })
    .await;
}

#[tokio::test]
async fn a_resource_goes_with_a_message_as_a_block() {
    let source = listed().await;
    let money = source
        .resolve("docs:guide://money")
        .await
        .expect("read")
        .expect("a resource");
    assert_eq!(
        reference_block(&money),
        "\n\n<resource server=\"docs\" uri=\"guide://money\" title=\"Money and rounding\">\n\
         # Money\n\nRound once, on the total.\n</resource>"
    );
    let page = source
        .resolve("docs:api://orders")
        .await
        .expect("read")
        .expect("a resource");
    assert_eq!(page.body.as_deref(), Some("The page of orders."));
    let logo = source
        .resolve("docs:guide://logo")
        .await
        .expect("named")
        .expect("a resource");
    assert_eq!(
        reference_block(&logo),
        "\n\n<resource server=\"docs\" uri=\"guide://logo\" title=\"logo\" type=\"image/png\" \
         size=\"8 bytes\"/>"
    );
    let missing = source.resolve("docs:nowhere").await.unwrap_err();
    assert!(missing.to_string().contains("there is no resource nowhere"));
    assert!(source.resolve("docs:").await.is_err());
}

#[test]
fn the_place_being_typed_is_found_in_an_address() {
    let place = |template, typed| {
        place(template, typed).map(|place| (place.before, place.name, place.value))
    };
    assert_eq!(
        place("api://{name}", "api://or"),
        Some(("api://", "name", "or"))
    );
    assert_eq!(place("api://{name}", "api:/"), None);
    assert_eq!(
        place("db://{table}/{+row}", "db://orders/4"),
        Some(("db://orders/", "row", "4"))
    );
    assert_eq!(
        place("db://{table}/rows", "db://ord"),
        Some(("db://", "table", "ord"))
    );
    // It is finished, so nothing is left to suggest.
    assert_eq!(place("db://{table}/rows", "db://orders/rows"), None);
    assert_eq!(place("search{?q}", "search"), None);
}

#[test]
fn an_address_that_cannot_be_typed_is_not_suggested() {
    assert!(nameable("guide://money and rounding"));
    assert!(!nameable("a\"b"));
    assert!(!nameable("a\nb"));
    assert!(!nameable("a\u{202e}b"));
}
