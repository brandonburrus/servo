use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use tokio::io::AsyncReadExt as _;
use tokio::net::{TcpListener, TcpStream};

use super::*;

/// How Chromium gives a password.
fn proof(password: &Value) -> String {
    let password = password.as_str().expect("a password");
    format!("Basic {}", BASE64.encode(format!("servo:{password}")))
}

/// Say `asked` to the proxy, and give back all that it answers.
async fn through(address: &Value, asked: &str) -> String {
    let address = address.as_str().expect("an address");
    let mut proxy = TcpStream::connect(address).await.expect("connected");
    proxy.write_all(asked.as_bytes()).await.expect("written");
    let mut answer = String::new();
    let read = tokio::time::timeout(SOON, proxy.read_to_string(&mut answer)).await;
    read.expect("it ends").expect("read");
    answer
}

/// A server that says what it was asked, once for each connection.
async fn echo() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("a port");
    let port = listener.local_addr().expect("an address").port();
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let mut heard = vec![0; 4096];
            let read = client.read(&mut heard).await.expect("read");
            let heard = String::from_utf8_lossy(&heard[..read]).into_owned();
            let says = format!(
                "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nConnection: keep-alive\r\n\r\n{heard}"
            );
            client.write_all(says.as_bytes()).await.expect("written");
        }
    });
    port
}

#[tokio::test]
async fn a_profile_gets_through_with_its_password_and_only_to_its_sites() {
    let root = tempfile::tempdir().expect("a folder");
    let mut other = Other::greeting(&app(root.path())).await;
    let (yes, no) = (echo().await, echo().await);
    let project = root.path().to_str().expect("a path");
    let asked = json!({"project": project, "allow": [format!("localhost:{yes}")]});
    let admitted = other.call("browser.proxy", asked).await["result"].clone();
    let address = &admitted["address"];
    let proof = proof(&admitted["password"]);

    let ask = |port: u16, proof: &str| {
        format!(
            "POST http://localhost:{port}/a HTTP/1.1\r\nProxy-Authorization: {proof}\r\nContent-Length: 2\r\n\r\nhi"
        )
    };
    let answer = through(address, &ask(yes, &proof)).await;
    assert!(
        answer.contains("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nPOST /a HTTP/1.1"),
        "{answer}"
    );
    assert!(
        !answer.contains("Basic") && !answer.contains("keep-alive"),
        "{answer}"
    );

    let answer = through(address, &ask(no, &proof)).await;
    assert!(answer.starts_with("HTTP/1.1 403 "), "{answer}");
    let told = other.hears().await.expect("told");
    assert_eq!(told["method"], "browser.refused");
    let refused = json!({
        "profile": admitted["profile"], "site": format!("localhost:{no}"), "why": "nearby",
    });
    assert_eq!(told["params"], refused);

    for wrong in ["", "Basic", "Basic c2Vydm86", "Basic !", "Bearer x"] {
        let answer = through(address, &ask(yes, wrong)).await;
        assert!(answer.starts_with("HTTP/1.1 407 "), "{wrong}: {answer}");
        assert!(answer.contains("Proxy-Authenticate: Basic"), "{answer}");
    }
    let answer = through(address, "GET / HTTP/1.1\r\n\r\n").await;
    assert!(answer.starts_with("HTTP/1.1 400 "), "{answer}");
}

#[tokio::test]
async fn a_tunnel_carries_both_ways() {
    let root = tempfile::tempdir().expect("a folder");
    let mut other = Other::greeting(&app(root.path())).await;
    let port = echo().await;
    let asked = json!({"project": root.path(), "allow": [format!("127.0.0.1:{port}")]});
    let admitted = other.call("browser.proxy", asked).await["result"].clone();
    let proof = proof(&admitted["password"]);
    let asked = format!(
        "CONNECT 127.0.0.1:{port} HTTP/1.1\r\nProxy-Authorization: {proof}\r\n\r\nright behind it"
    );
    let answer = through(&admitted["address"], &asked).await;
    let (made, said) = answer.split_once("\r\n\r\n").expect("a head");
    assert_eq!(made, "HTTP/1.1 200 Connection Established");
    assert!(said.ends_with("right behind it"), "{said}");
}

#[tokio::test]
async fn each_profile_has_its_own_name_and_password() {
    let root = tempfile::tempdir().expect("a folder");
    let mut other = Other::greeting(&app(root.path())).await;
    let port = echo().await;
    let site = format!("localhost:{port}");
    let project = json!({"project": root.path()});
    let first = other.call("browser.proxy", project.clone()).await["result"].clone();
    let mut server = json!({
        "project": root.path(), "session": STORED, "server": site, "allow": [site],
    });
    let second = other.call("browser.proxy", server.clone()).await["result"].clone();
    server["server"] = json!("localhost:1");
    let third = other.call("browser.proxy", server).await["result"].clone();
    for part in ["profile", "password"] {
        assert_ne!(first[part], second[part]);
        assert_ne!(second[part], third[part]);
    }
    assert_eq!(first["address"], second["address"]);
    let name = second["profile"].as_str().expect("a name");
    assert!(
        name.len() <= 80
            && name
                .chars()
                .all(|it| it.is_ascii_alphanumeric() || it == '-'),
        "{name}"
    );

    // One does not get further with what another may reach.
    let ask =
        |proof: String| format!("CONNECT {site} HTTP/1.1\r\nProxy-Authorization: {proof}\r\n\r\n");
    let answer = through(&first["address"], &ask(proof(&first["password"]))).await;
    assert!(answer.starts_with("HTTP/1.1 403 "), "{answer}");

    // What it may reach is replaced, and it keeps its password.
    let mut more = project;
    more["allow"] = json!([site]);
    let again = other.call("browser.proxy", more).await["result"].clone();
    assert_eq!(again, first);
}

#[tokio::test]
async fn what_names_no_profile_is_refused() {
    let root = tempfile::tempdir().expect("a folder");
    let mut other = Other::greeting(&app(root.path())).await;
    for wrong in [
        json!({"project": root.path(), "session": STORED}),
        json!({"project": root.path(), "server": "localhost:1"}),
        json!({"project": root.path(), "session": STORED, "server": "a b"}),
        json!({"project": root.path(), "allow": ["https://example.com/"]}),
        json!({"project": root.path().join("gone")}),
    ] {
        let answer = other.call("browser.proxy", wrong.clone()).await;
        assert!(answer["error"]["message"].is_string(), "{wrong}: {answer}");
    }
}

#[tokio::test]
async fn the_proxy_starts_where_an_earlier_one_was() {
    let root = tempfile::tempdir().expect("a folder");
    let free = TcpListener::bind(("127.0.0.1", 0)).await.expect("a port");
    let before = free.local_addr().expect("an address").to_string();
    let asked = json!({"project": root.path(), "address": before});
    let mut other = Other::greeting(&app(root.path())).await;
    // Somebody else has it, and Chromium would talk to them.
    let taken = other.call("browser.proxy", asked.clone()).await;
    assert!(taken["error"]["message"].is_string(), "{taken}");
    drop(free);
    let admitted = other.call("browser.proxy", asked).await["result"].clone();
    assert_eq!(admitted["address"], before);
    let wrong = json!({"project": root.path(), "address": "nowhere"});
    let wrong = other.call("browser.proxy", wrong).await;
    assert!(wrong["error"]["message"].is_string(), "{wrong}");
}

#[tokio::test]
async fn tabs_are_kept_for_as_long_as_their_session() {
    let root = tempfile::tempdir().expect("a folder");
    let app = app(root.path());
    let session = app.home.join("sessions").join(STORED);
    std::fs::create_dir_all(&session).expect("a session");
    let mut other = Other::greeting(&app).await;
    let none = other.call("browser.tabs", json!({"id": STORED})).await["result"].clone();
    assert_eq!(none, json!({"names": 0, "opened": 0}));
    let kept = json!({"names": 7, "opened": 2, "tabs": [
        {"id": "t2", "address": "http://localhost:5173/", "title": "Shop", "is_shared": true},
    ]});
    let keep = json!({"id": STORED, "kept": kept});
    let done = other.call("browser.keep", keep.clone()).await;
    assert_eq!(done["result"], json!({}), "{done}");
    let read = other.call("browser.tabs", json!({"id": STORED})).await["result"].clone();
    assert_eq!(read, kept);
    let folder = app.home.join("browser/tabs");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let file = std::fs::metadata(folder.join(format!("{STORED}.json"))).expect("a file");
        assert_eq!(
            file.permissions().mode() & 0o077,
            0,
            "only the owner reads it"
        );
    }

    let outside = json!({"id": "../tabs", "kept": kept});
    other.call("browser.keep", outside).await;
    assert_eq!(std::fs::read_dir(&folder).expect("the folder").count(), 1);

    std::fs::remove_dir_all(&session).expect("deleted");
    other.call("browser.keep", keep).await;
    assert_eq!(std::fs::read_dir(folder).expect("the folder").count(), 0);
}

#[tokio::test]
async fn sessions_know_of_a_browser_only_while_an_app_lends_it() {
    use servo_agent_core::host::BrowserLender;

    let root = tempfile::tempdir().expect("a folder");
    let app = app(root.path());
    let mut other = Other::greeting(&app).await;
    assert!(!BrowserLender::is_there(&app.home));
    for on in [true, true, false, false, true] {
        let done = other.call("browser.lend", json!({"on": on})).await;
        assert_eq!(done["result"], json!({}), "{done}");
        assert_eq!(BrowserLender::is_there(&app.home), on);
    }
}

#[tokio::test]
async fn a_browser_that_no_session_needs_says_so() {
    let root = tempfile::tempdir().expect("a folder");
    let app = app(root.path());
    let mut other = Other::greeting(&app).await;
    let project = root.path().join("empty");
    std::fs::create_dir_all(&project).expect("a project");
    let asked = json!({"projects": [project]});
    let read = other.call("browser.projects", asked).await["result"].clone();
    assert_eq!(read["projects"][0]["is_unused"], json!(true), "{read}");
}
