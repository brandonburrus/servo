use super::settings::{is_trusted, trusted};
use super::*;

#[test]
fn an_app_writes_changes_and_deletes_the_owners_agents() {
    at_home(
        "rpc::tests::agents::an_app_writes_changes_and_deletes_the_owners_agents",
        |root| async move {
            let folder = root.join("home/.servo/agents");
            let mut other = Other::greeting(&app(&root)).await;
            let mut agent = json!({
                "name": "reviewer", "description": "Reviews a diff", "instructions": "Read it.",
                "read_only": true, "limits": {"requests": 4},
            });
            let written = other.call("agents.write", agent.clone()).await;
            let path = folder.join("reviewer.md");
            assert_eq!(written["result"]["path"], json!(path), "{written}");
            let again = other.call("agents.write", agent.clone()).await;
            assert_eq!(again["error"]["data"]["code"], "changed", "{again}");

            let listed = other.call("agents.list", json!({})).await;
            let row = &listed["result"]["agents"][0];
            assert_eq!(row["editable"], true, "{listed}");
            assert_eq!(row["scope"], "user", "{listed}");
            assert_eq!(row["limits"]["requests"], 4, "{listed}");
            let read = other.call("agents.read", json!({"path": path})).await;
            assert_eq!(read["result"]["instructions"], "Read it.", "{read}");
            assert_eq!(read["result"]["hash"], written["result"]["hash"], "{read}");

            agent["hash"] = read["result"]["hash"].clone();
            agent["read_only"] = json!(false);
            let changed = other.call("agents.write", agent).await;
            let hash = &changed["result"]["hash"];
            let stale = json!({"path": path, "hash": read["result"]["hash"]});
            let stale = other.call("agents.delete", stale).await;
            assert_eq!(stale["error"]["data"]["code"], "changed", "{stale}");
            let gone = json!({"path": path, "hash": hash});
            let gone = other.call("agents.delete", gone).await;
            assert_eq!(gone["result"], json!({}), "{gone}");
            assert!(!path.exists());

            let away = json!({
                "name": "../config", "description": "Out", "instructions": "",
            });
            let refused = other.call("agents.write", away).await;
            assert_eq!(refused["error"]["data"]["code"], "invalid", "{refused}");
        },
    );
}

#[test]
fn a_projects_agent_keeps_its_trust_and_is_written_through_no_link() {
    at_home(
        "rpc::tests::agents::a_projects_agent_keeps_its_trust_and_is_written_through_no_link",
        |root| async move {
            let (project, store) = trusted(&root);
            let mut other = Other::greeting(&app(&root)).await;
            let agent = json!({
                "name": "tester", "description": "Tests", "instructions": "Run them.",
                "scope": "project", "cwd": project,
            });
            let written = other.call("agents.write", agent.clone()).await;
            let path = project.join(".servo/agents/tester.md");
            assert_eq!(written["result"]["path"], json!(path), "{written}");
            assert!(is_trusted(&project, &store));
            let listed = other.call("agents.list", json!({"cwd": project})).await;
            assert_eq!(
                listed["result"]["agents"][0]["scope"], "project",
                "{listed}"
            );
            let gone = json!({
                "path": path, "hash": written["result"]["hash"], "cwd": project,
            });
            let gone = other.call("agents.delete", gone).await;
            assert_eq!(gone["result"], json!({}), "{gone}");
            assert!(is_trusted(&project, &store));

            let elsewhere = root.join("elsewhere");
            std::fs::create_dir(&elsewhere).expect("made");
            std::fs::remove_dir(project.join(".servo/agents")).expect("removed");
            std::os::unix::fs::symlink(&elsewhere, project.join(".servo/agents")).expect("linked");
            let refused = other.call("agents.write", agent.clone()).await;
            let code = refused["error"]["data"]["code"].as_str();
            assert!(matches!(code, Some("denied" | "untrusted")), "{refused}");
            assert_eq!(std::fs::read_dir(&elsewhere).expect("read").count(), 0);

            std::fs::remove_file(project.join(".servo/agents")).expect("removed");
            std::fs::write(project.join(".servo.json"), "{}").expect("written");
            let refused = other.call("agents.write", agent).await;
            assert_eq!(refused["error"]["data"]["code"], "untrusted", "{refused}");
            assert!(!path.exists());
        },
    );
}
