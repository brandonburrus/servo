use std::path::Path;

use servo_agent_plugin_sdk::packages::Packages;

use super::*;
use crate::testing::resolved;

fn stdio(program: PackageValue, args: Vec<PackageValue>, cwd: &Path) -> PackageTransport {
    PackageTransport::Stdio {
        program,
        args,
        env: vec![("MADE_FOR_IT".to_owned(), PackageValue::text("yes"))],
        cwd: cwd.to_path_buf(),
    }
}

fn http(url: Vec<PackagePiece>) -> PackageTransport {
    PackageTransport::Http {
        url: PackageValue(url),
        headers: vec![(
            "Authorization".to_owned(),
            PackageValue(vec![
                PackagePiece::Text("Bearer ".to_owned()),
                PackagePiece::Env("PATH".to_owned()),
            ]),
        )],
        sse: false,
    }
}

fn text(text: &str) -> PackagePiece {
    PackagePiece::Text(text.to_owned())
}

/// What `servers` of a package `demo` come to beside the owner's own `demo-mine`.
fn added(servers: Vec<(&str, Result<PackageTransport, PackageWarning>)>) -> Resolved {
    let mut package = Package::new("demo", "/p/demo", "/d/demo");
    let servers = servers.into_iter();
    package.servers = servers
        .map(|(name, transport)| PackageServer::new(format!("mcp-demo-{name}"), name, transport))
        .collect();
    let host = HostContext::new().with_extension(Packages::new(vec![package], Vec::new()));
    let mut resolved = resolved(&["demo-mine"]);
    add(&mut resolved, &host);
    resolved
}

#[test]
fn a_server_is_added_and_one_that_cannot_start_is_told() {
    let unset = PackageWarning::new("it needs the variable KEY", "set it");
    let program = || stdio(PackageValue::text("x"), Vec::new(), Path::new("/p"));
    let resolved = added(vec![
        ("a", Ok(program())),
        ("b", Err(unset.clone())),
        ("mine", Ok(program())),
        ("c", Ok(http(vec![text("not an address")]))),
    ]);
    let names: Vec<&String> = resolved.servers.keys().collect();
    assert_eq!(names, ["demo-a", "demo-mine"]);
    let entry = &resolved.servers["demo-a"];
    assert_eq!(entry.def.command_name(), "mcp-demo-a");
    assert!(entry.approved);
    assert!(resolved.servers["demo-mine"].def.packaged.is_none());
    assert_eq!(resolved.left_out[0], unset);
    assert!(resolved.left_out[1].problem.contains("called demo-mine"));
    assert!(resolved.left_out[2].problem.contains("is not one"));

    let refused = refuse_change(&resolved, "demo-a").unwrap_err();
    assert!(refused.hint().contains("servo plugin disable demo"));
    refuse_change(&resolved, "demo-mine").unwrap();
    refuse_change(&resolved, "other").unwrap();
}

#[test]
fn a_listing_shows_names_and_no_values() {
    let resolved = added(vec![
        (
            "a",
            Ok(http(vec![
                text("https://x.org/"),
                PackagePiece::Secret("k".to_owned()),
            ])),
        ),
        ("b", Ok(http(vec![PackagePiece::Env("PATH".to_owned())]))),
    ]);
    let shown = resolved.servers["demo-a"].def.to_json().to_string();
    assert!(
        shown.contains("secret%20k") && shown.contains("Bearer ${PATH}"),
        "{shown}"
    );
    assert_eq!(resolved.left_out.len(), 1, "PATH is no address");
}

#[tokio::test]
async fn values_are_looked_up_when_a_server_starts() {
    let secrets = SecretsHandle::default();
    let ready = |transport| {
        let secrets = secrets.clone();
        async move {
            let package = "demo".to_owned();
            Packaged { package, transport }
                .ready("demo-a", &secrets)
                .await
        }
    };
    let Ok(Ready::Http { url, headers, .. }) = ready(http(vec![text("https://x.org/m")])).await
    else {
        panic!("it is ready");
    };
    assert_eq!(url.as_str(), "https://x.org/m");
    assert_eq!(
        headers[0].1,
        format!("Bearer {}", std::env::var("PATH").unwrap())
    );
    for (url, problem) in [
        (vec![text("http://x.org")], "not https"),
        (
            vec![PackagePiece::Env("SERVO_TEST_UNSET".to_owned())],
            "SERVO_TEST_UNSET is not set",
        ),
        (vec![PackagePiece::Secret("k".to_owned())], "secret"),
    ] {
        let Err(error) = ready(http(url)).await else {
            panic!("{problem}");
        };
        assert!(error.problem().contains(problem), "{error}");
    }
    let here = http(vec![text("http://127.0.0.1:1/x")]);
    assert!(ready(here).await.is_ok());
}

#[tokio::test]
async fn a_program_gets_nothing_of_the_environment_that_it_was_not_given() {
    use std::sync::Arc;

    use crate::connection::{StartContext, Starter as _, Transports};

    let tmp = tempfile::tempdir().unwrap();
    let script = PackageValue::text("env > said; exit 1");
    let args = vec![PackageValue::text("-c"), script];
    let resolved = added(vec![(
        "a",
        Ok(stdio(PackageValue::text("sh"), args, tmp.path())),
    )]);
    let started = Transports
        .start(StartContext {
            def: &resolved.servers["demo-a"].def,
            cwd: Path::new("/"),
            project_root: None,
            lock_dir: None,
            pid_dir: None,
            secrets: &SecretsHandle::default(),
            stale: Arc::default(),
            elicitation: Arc::default(),
            outside: true,
            confinement: None,
        })
        .await;
    assert!(started.is_err(), "it speaks no MCP");
    let said = std::fs::read_to_string(tmp.path().join("said")).unwrap();
    assert!(
        said.contains("PATH=") && said.contains("MADE_FOR_IT=yes"),
        "{said}"
    );
    assert!(
        !said.contains("CARGO") && !said.contains("NEXTEST"),
        "{said}"
    );
}
