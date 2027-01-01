use servo_agent_plugin_sdk::protocol::rpc::SecretKey;

use super::*;

#[test]
fn only_the_named_hosts_are_reached() {
    let rules = only(&["example.com".to_owned(), "*.shop.example:8443".to_owned()]);
    let reached = |host: &str, port: u16| rules.allows(host, port);
    assert!(reached("example.com", 443));
    assert!(reached("a.shop.example", 8443));
    assert!(!reached("a.shop.example", 443));
    assert!(!reached("example.org", 443));
    assert!(
        !only(&[]).allows("example.com", 443),
        "an empty list is no list of all"
    );
}

#[test]
fn a_service_needs_a_key_or_an_address() {
    let exa = |key: &str| DescribedSearch::Exa {
        key: SecretKey::new(key),
    };
    assert_eq!(check(&exa("key")), Ok(()));
    assert!(check(&exa(" ")).expect_err("no key").contains("empty"));
    let searxng = |url: &str| DescribedSearch::Searxng {
        url: url.to_owned(),
    };
    assert_eq!(check(&searxng("http://localhost:8080/")), Ok(()));
    let why = check(&searxng("localhost")).expect_err("no address");
    assert!(why.starts_with("the address of SearXNG"), "{why}");
}
