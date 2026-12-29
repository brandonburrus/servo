use super::*;

fn read(text: &str) -> String {
    Address::read(text).expect("an address").to_string()
}

#[test]
fn an_address_is_read_as_https_and_without_its_fragment() {
    assert_eq!(read("docs.rs/tokio"), "https://docs.rs/tokio");
    assert_eq!(read("http://docs.rs/tokio#a"), "https://docs.rs/tokio");
    assert_eq!(read(" https://DOCS.rs "), "https://docs.rs/");
    assert_eq!(read("example.com:8443/x"), "https://example.com:8443/x");
    assert_eq!(read("http://example.com:80/"), "https://example.com/");
    assert_eq!(read("https://a.com/b?c=d&e#f"), "https://a.com/b?c=d&e");
}

#[test]
fn what_is_not_a_web_address_is_refused() {
    for text in ["", "two words", "https://", "https://a b.com"] {
        assert_eq!(Address::read(text), Err(Refused::Unreadable), "{text}");
    }
    for (text, scheme) in [
        ("file:///etc/passwd", "file"),
        ("ftp://a.com/x", "ftp"),
        ("javascript:alert", "javascript"),
        ("DATA:text/html,x", "data"),
    ] {
        assert_eq!(
            Address::read(text),
            Err(Refused::Scheme(scheme.to_owned())),
            "{text}"
        );
    }
    assert_eq!(Address::read("https://me:pw@a.com"), Err(Refused::SignIn));
    assert_eq!(Address::read("https://me@a.com"), Err(Refused::SignIn));
    let long = format!("https://a.com/{}", "x".repeat(LONGEST));
    assert_eq!(Address::read(&long), Err(Refused::TooLong));
    // Its letters become three characters each.
    let grows = format!("https://a.com/{}", "é".repeat(LONGEST / 2));
    assert_eq!(Address::read(&grows), Err(Refused::TooLong));
}

#[test]
fn this_computer_and_its_network_are_refused_however_they_are_written() {
    for text in [
        "http://localhost:3000",
        "https://app.localhost",
        "https://localhost.",
        "https://printer",
        "https://nas.local",
        "https://metadata.google.internal",
        "https://router.lan",
        "https://127.0.0.1",
        "https://127.1",
        "https://2130706433",
        "https://0x7f.0.0.1",
        "https://0177.0.0.1",
        "https://0.0.0.0",
        "https://10.1.2.3",
        "https://172.16.0.1",
        "https://192.168.1.20",
        "https://169.254.169.254/latest/meta-data",
        "https://100.100.1.1",
        "https://224.0.0.1",
        "https://255.255.255.255",
        "https://[::1]",
        "https://[::]",
        "https://[::ffff:127.0.0.1]",
        "https://[::127.0.0.1]",
        "https://[64:ff9b::10.0.0.1]",
        "https://[2002:7f00:1::]",
        "https://[fe80::1]",
        "https://[fd00::1]",
        "https://[2001:db8::1]",
    ] {
        assert!(
            matches!(Address::read(text), Err(Refused::Local(_))),
            "{text}: {:?}",
            Address::read(text)
        );
    }
    for text in [
        "https://1.1.1.1",
        "https://[2606:4700::1111]",
        "https://[64:ff9b::1.1.1.1]",
        "https://localhost.com",
        "https://mylocal.dev",
        "https://100.128.0.1",
    ] {
        assert!(Address::read(text).is_ok(), "{text}");
    }
}

#[test]
fn a_site_is_the_same_with_and_without_www() {
    let at = |text: &str| Address::read(text).expect("an address");
    assert!(at("https://a.com/x").same_site(&at("http://www.a.com/y")));
    assert!(!at("https://a.com").same_site(&at("https://b.a.com")));
    assert!(!at("https://a.com").same_site(&at("https://a.com:8443")));
    assert_eq!(at("https://[2606:4700::1111]/x").host(), "2606:4700::1111");
}

#[test]
fn a_refusal_says_what_to_do_instead() {
    let said = |text: &str| Address::read(text).expect_err("refused").to_string();
    assert_eq!(
        said("https://192.168.1.20"),
        "192.168.1.20 is on this computer or its own network, and fetch opens public pages \
         only. Use curl for it."
    );
    assert!(said("file:///x").contains("not `file` addresses"));
    assert!(said("https://a:b@c.com").contains("never signs in"));
    assert!(!said("https://a:hunter2@c.com").contains("hunter2"));
    assert!(said("x y").contains("https://example.com/page"));
    assert!(said(&"x".repeat(3_000)).contains("2000 characters"));
}
