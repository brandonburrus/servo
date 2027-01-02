use std::process::Stdio;

use servo_agent_plugin_sdk::SecretsHandle;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::*;
use crate::api::tests::{Got, Says, Server, json_of};
use crate::gh::tests::scripted;

/// A project of `you/shop`, a `gh` with a login, and a GitHub that answers as it is told to.
struct Room {
    folder: tempfile::TempDir,
    server: Server,
    passage: Option<Passage>,
}

const LOGIN: &str = "echo \"$@\" >> asked; if [ \"$1 $2\" = 'auth token' ]; then cat login; fi";

impl Room {
    async fn new(read_only: bool, says: impl Fn(&Got) -> Says + Send + Sync + 'static) -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let server = Server::start(says).await;
        let mut room = Self {
            folder,
            server,
            passage: None,
        };
        std::fs::create_dir_all(room.at("work/.git/refs")).expect("a folder");
        std::fs::create_dir_all(room.at("work/.git/objects")).expect("a folder");
        std::fs::write(room.at("work/.git/HEAD"), "ref: refs/heads/main\n").expect("written");
        let config = "[remote \"origin\"]\n\turl = git@github.com:you/shop.git\n\
                      [remote \"a b\"]\n\turl = https://github.com/you/fork\n\
                      [remote \"far\"]\n\turl = https://example.com/them/shop\n";
        std::fs::write(room.at("work/.git/config"), config).expect("written");
        std::fs::write(room.at("login"), "gho_1\n").expect("written");
        let socket = room.at("s-1.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).expect("a socket");
        let place =
            PassagePlace::new(listener, &socket, room.at("state")).with_read_only(read_only);
        let relay = Relay {
            gh: scripted(room.folder.path(), LOGIN),
            account: Account::new(SecretsHandle::default(), None),
            folder: room.at("work"),
            named: None,
        };
        let at = Url::parse(&room.server.address).expect("an address");
        room.passage = relay.open_to(place, Some(at));
        assert!(room.passage.is_some());
        room
    }

    fn at(&self, path: &str) -> PathBuf {
        self.folder.path().join(path)
    }

    /// The whole answer to `line`, a request without its version.
    async fn ask(&self, line: &str, host: &str, body: &str) -> String {
        let mut stream = UnixStream::connect(self.at("s-1.sock"))
            .await
            .expect("it listens");
        let sent = format!(
            "{line} HTTP/1.1\r\nHost: {host}\r\nAuthorization: token kept-by-servo\r\n\
             X-HTTP-Method-Override: DELETE\r\nAccept: a/b\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(sent.as_bytes()).await.expect("sent");
        let mut said = String::new();
        stream.read_to_string(&mut said).await.expect("an answer");
        said
    }

    async fn graphql(&self, query: &str, variables: Value) -> String {
        let body = json!({ "query": query, "variables": variables }).to_string();
        self.ask("POST /graphql", allowed::API, &body).await
    }

    fn refused(&self, since: Instant) -> Vec<Denial> {
        let passage = self.passage.as_ref().expect("it is open");
        passage.refused_since(since)
    }
}

#[tokio::test]
async fn a_request_gets_the_login_and_the_command_gets_the_answer() {
    let room = Room::new(false, |_| {
        (200, "x-oauth-scopes: repo\r\n".to_owned(), "[1]".to_owned())
    })
    .await;
    let said = room.ask("GET /repos/them/theirs/pulls?state=all", allowed::API, "");
    let said = said.await;
    assert!(said.starts_with("HTTP/1.1 200 OK\r\n"), "{said}");
    assert!(said.contains("x-oauth-scopes: repo\r\n"), "{said}");
    assert!(said.ends_with("\r\n\r\n[1]"), "{said}");
    room.ask("POST /repos/you/fork/issues", allowed::API, "{}")
        .await;

    let got = room.server.got();
    assert_eq!(
        got[0].line,
        "GET /repos/them/theirs/pulls?state=all HTTP/1.1"
    );
    assert!(got[0].headers.contains("authorization: bearer gho_1"));
    assert!(got[0].headers.contains("accept: a/b"));
    assert!(!got[0].headers.contains("kept-by-servo"));
    assert!(!got[0].headers.contains("override"));
    assert_eq!(got[1].body, "{}");
    let asked = std::fs::read_to_string(room.at("asked")).expect("it was asked");
    assert_eq!(asked, "auth token --hostname github.com\n", "only once");
}

#[tokio::test]
async fn a_change_elsewhere_never_reaches_github_and_can_be_asked_about() {
    let room = Room::new(false, |_| json_of("{}")).await;
    let before = Instant::now();
    let said = room
        .ask("POST /repos/them/shop/issues", allowed::API, "{}")
        .await;
    assert!(said.starts_with("HTTP/1.1 403 "), "{said}");
    let words = "In the sandbox, gh can change only you/shop, you/fork on GitHub. \
                 Run this command by itself to ask the user.";
    assert!(said.contains(words), "{said}");
    room.ask("DELETE /repos/you/shop", allowed::API, "").await;
    room.ask("GET /", "example.com", "").await;
    room.ask("nonsense", allowed::API, "").await;
    assert!(room.server.got().is_empty());
    let denied = [
        Denial::new(CHANGE, "them/shop"),
        Denial::new(CHANGE, "DELETE /repos/you/shop"),
    ];
    assert_eq!(room.refused(before), denied);
    assert!(room.refused(Instant::now()).is_empty());
}

#[tokio::test]
async fn a_mutation_goes_through_when_what_it_changes_is_ours() {
    let room = Room::new(false, |got| {
        if !got.body.contains("nodes(ids:") {
            return json_of(r#"{"data":"done"}"#);
        }
        let of = match got.body.contains("I_ours") {
            true => "you/shop",
            false => "them/shop",
        };
        let node = json!({"__typename": "Issue", "repository": {"nameWithOwner": of}});
        json_of(&json!({"data": {"r0": null, "nodes": [node]}}).to_string())
    })
    .await;
    let close = "mutation($input: I!) { closeIssue(input: $input) { issue { id } } }";
    let said = room.graphql(close, json!({"input": {"issueId": "I_ours"}}));
    assert!(said.await.ends_with(r#"{"data":"done"}"#));
    assert_eq!(room.server.got().len(), 2);

    let before = Instant::now();
    let said = room.graphql(close, json!({"input": {"issueId": "I_theirs"}}));
    assert!(said.await.starts_with("HTTP/1.1 403 "));
    assert_eq!(room.server.got().len(), 3, "only whose it is was asked");
    assert_eq!(room.refused(before), [Denial::new(CHANGE, "them/shop")]);

    let delete = "mutation { deleteRepository(input: {repositoryId: \"R_1\"}) { a } }";
    let said = room.graphql(delete, json!({})).await;
    assert!(said.contains("cannot make this kind of change"), "{said}");
    assert!(
        room.graphql("{ viewer { login } }", json!({}))
            .await
            .contains("done")
    );
}

/// Two names of one thing in a body could be read as either, so it is written anew.
#[tokio::test]
async fn github_reads_the_query_that_was_looked_at() {
    let room = Room::new(false, |_| json_of("{}")).await;
    let body = r#"{"query":"mutation { a }","query":"{ b }","extensions":{"c":1}}"#;
    room.ask("POST /graphql", allowed::API, body).await;
    let got = room.server.got();
    let sent: Value = serde_json::from_str(&got[0].body).expect("JSON");
    assert_eq!(sent, json!({"query": "{ b }", "variables": {}}));
}

#[tokio::test]
async fn a_read_only_project_changes_nothing_and_nobody_is_asked() {
    let room = Room::new(true, |_| json_of("{}")).await;
    let before = Instant::now();
    let said = room.ask("POST /repos/you/shop/issues", allowed::API, "{}");
    assert!(said.await.contains("while the project is read-only"));
    assert!(room.server.got().is_empty());
    assert!(room.refused(before).is_empty());
}

#[tokio::test]
async fn a_login_that_ended_is_asked_for_again() {
    let room = Room::new(false, |got| match got.headers.contains("gho_2") {
        true => json_of("{}"),
        false => (401, String::new(), "{}".to_owned()),
    })
    .await;
    assert!(
        room.ask("GET /user", allowed::API, "")
            .await
            .starts_with("HTTP/1.1 401 ")
    );
    std::fs::write(room.at("login"), "gho_2\n").expect("written");
    assert!(
        room.ask("GET /user", allowed::API, "")
            .await
            .starts_with("HTTP/1.1 200 ")
    );
    std::fs::write(room.at("login"), "").expect("written");
    let other = Room::new(false, |_| json_of("{}")).await;
    std::fs::write(other.at("login"), "").expect("written");
    let said = other.ask("GET /user", allowed::API, "").await;
    assert!(said.contains("Neither gh nor Servo is signed in"), "{said}");
}

#[tokio::test]
async fn a_download_goes_without_the_login() {
    let room = Room::new(false, |_| json_of("zip")).await;
    let host = "productionresultssa1.blob.core.windows.net";
    assert!(room.ask("GET /a?sig=b", host, "").await.ends_with("zip"));
    assert!(!room.server.got()[0].headers.contains("authorization"));
}

#[tokio::test]
async fn it_ends_with_the_session() {
    let mut room = Room::new(false, |_| json_of("{}")).await;
    assert!(room.at("state/s-1/config.yml").exists());
    std::fs::create_dir(room.at("state/gone")).expect("a folder");
    tidy(&room.at("state"), &room.at("s-2.sock"));
    assert!(!room.at("state/gone").exists() && room.at("state/s-1").exists());
    room.passage = None;
    assert!(!room.at("s-1.sock").exists() && !room.at("state/s-1").exists());
}

/// The real program goes by the config that is written for it, in a folder it cannot write.
#[tokio::test]
async fn gh_itself_goes_through_it() {
    let Ok(program) = servo_agent_plugin_sdk::helpers::program::find("gh", Path::new("/nowhere"))
    else {
        return;
    };
    let room = Room::new(false, |got| match got.line.as_str() {
        "GET /user HTTP/1.1" => json_of(r#"{"login":"you"}"#),
        line if line.contains("/graphql") => json_of(r#"{"data":{"viewer":{"login":"you"}}}"#),
        _ => (404, String::new(), "{}".to_owned()),
    })
    .await;
    let run = |args: &[&str]| {
        let mut command = tokio::process::Command::new(&program);
        for (name, _) in std::env::vars_os() {
            let text = name.to_string_lossy();
            if text.starts_with("GH_") || text.starts_with("GITHUB_") {
                command.env_remove(&name);
            }
        }
        let env = &room.passage.as_ref().expect("it is open").env;
        command
            .args(args)
            .env("HOME", room.at("home"))
            .envs(env.iter().map(|(name, value)| (name, value)))
            .current_dir(room.at("work"))
            .stdin(Stdio::null());
        async move { command.output().await.expect("it runs") }
    };
    use std::os::unix::fs::PermissionsExt as _;
    let closed = std::fs::Permissions::from_mode(0o500);
    std::fs::set_permissions(room.at("state/s-1"), closed).expect("a mode");
    for args in [
        &["api", "user", "--jq", ".login"][..],
        &[
            "api",
            "graphql",
            "-f",
            "query={viewer{login}}",
            "--jq",
            ".data.viewer.login",
        ],
    ] {
        let ran = run(args).await;
        let said = String::from_utf8_lossy(&ran.stdout);
        let wrong = String::from_utf8_lossy(&ran.stderr);
        assert_eq!(said.trim(), "you", "{args:?}: {wrong}");
    }
    let ran = run(&[
        "api",
        "-X",
        "POST",
        "repos/them/shop/issues",
        "-f",
        "title=a",
    ])
    .await;
    assert!(!ran.status.success());
    let wrong = String::from_utf8_lossy(&ran.stderr);
    assert!(wrong.contains("gh can change only you/shop"), "{wrong}");
}

#[test]
fn the_owners_protocol_is_kept() {
    let hosts = "github.com:\n    user: you\n    git_protocol: ssh\n";
    assert_eq!(protocol_in(hosts), Some("ssh"));
    assert_eq!(
        protocol_in("# git_protocol: ssh\ngit_protocol: \"https\"\n"),
        Some("https")
    );
    assert_eq!(protocol_in("git_protocol: x\n"), None);
}

/// Over `https`, git asks `gh` for a login. The config of the session has none.
#[test]
fn git_keeps_its_own_way_to_a_login() {
    let folder = tempfile::tempdir().expect("a folder");
    let git = folder.path().join(".git");
    for inside in ["refs", "objects"] {
        std::fs::create_dir_all(git.join(inside)).expect("a folder");
    }
    std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").expect("written");
    let relay = Relay {
        gh: Gh::default(),
        account: Account::new(SecretsHandle::default(), None),
        folder: folder.path().to_owned(),
        named: None,
    };
    let env_for = |url: &str, helper: &str| {
        let config = format!(
            "[remote \"origin\"]\n\turl = {url}\n\
             [credential \"https://github.com\"]\n\thelper = {helper}\n"
        );
        std::fs::write(git.join("config"), config).expect("written");
        relay.git_login()
    };
    let https = "https://github.com/you/shop";
    let set = env_for(https, "!/opt/gh auth git-credential");
    assert_eq!(set.len(), 5);
    assert_eq!(
        set[4].1,
        "!env -u GH_CONFIG_DIR /opt/gh auth git-credential"
    );
    assert!(env_for(https, "osxkeychain").is_empty());
    assert!(env_for("git@github.com:you/shop", "!gh auth git-credential").is_empty());
}
