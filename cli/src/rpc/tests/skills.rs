use super::settings::{is_trusted, trusted};
use super::*;

#[test]
fn an_app_writes_changes_and_deletes_the_owners_skills() {
    at_home(
        "rpc::tests::skills::an_app_writes_changes_and_deletes_the_owners_skills",
        |root| async move {
            let folder = root.join("home/.servo/skills/notes");
            let mut other = Other::greeting(&app(&root)).await;
            let mut skill = json!({
                "name": "notes", "description": "Writes notes", "instructions": "Read it.",
                "starts": "owner", "argument_hint": "[version]",
            });
            let written = other.call("skills.write", skill.clone()).await;
            let path = folder.join("SKILL.md");
            assert_eq!(written["result"]["path"], json!(path), "{written}");
            let again = other.call("skills.write", skill.clone()).await;
            assert_eq!(again["error"]["data"]["code"], "changed", "{again}");

            std::fs::write(folder.join("more.md"), "More").expect("written");
            let listed = other.call("skills.list", json!({})).await;
            let row = &listed["result"]["skills"][0];
            assert_eq!(row["editable"], true, "{listed}");
            assert_eq!(row["scope"], "user", "{listed}");
            assert_eq!(row["files"], 1, "{listed}");
            assert_eq!(row["starts"], "owner", "{listed}");
            let read = other.call("skills.read", json!({"path": path})).await;
            assert_eq!(read["result"]["instructions"], "Read it.", "{read}");
            assert_eq!(
                read["result"]["skill"]["argument_hint"], "[version]",
                "{read}"
            );
            assert_eq!(read["result"]["hash"], written["result"]["hash"], "{read}");

            skill["hash"] = read["result"]["hash"].clone();
            skill["starts"] = json!("both");
            let changed = other.call("skills.write", skill).await;
            let hash = &changed["result"]["hash"];
            let stale = json!({"path": path, "hash": read["result"]["hash"]});
            let stale = other.call("skills.delete", stale).await;
            assert_eq!(stale["error"]["data"]["code"], "changed", "{stale}");
            let gone = json!({"path": path, "hash": hash});
            let gone = other.call("skills.delete", gone).await;
            assert_eq!(gone["result"], json!({}), "{gone}");
            assert!(!path.exists());
            // What the owner put beside it stays.
            assert!(folder.join("more.md").exists());

            let away = json!({
                "name": "../config", "description": "Out", "instructions": "",
            });
            let refused = other.call("skills.write", away).await;
            assert_eq!(refused["error"]["data"]["code"], "invalid", "{refused}");
            let outside = json!({"path": root.join("home/SKILL.md"), "hash": hash});
            let refused = other.call("skills.delete", outside).await;
            assert_eq!(refused["error"]["data"]["code"], "denied", "{refused}");
        },
    );
}

#[test]
fn a_projects_skill_keeps_its_trust_and_is_written_through_no_link() {
    at_home(
        "rpc::tests::skills::a_projects_skill_keeps_its_trust_and_is_written_through_no_link",
        |root| async move {
            let (project, store) = trusted(&root);
            let mut other = Other::greeting(&app(&root)).await;
            let skill = json!({
                "name": "deploy", "description": "Deploys", "instructions": "Run it.",
                "scope": "project", "cwd": project,
            });
            let written = other.call("skills.write", skill.clone()).await;
            let path = project.join(".servo/skills/deploy/SKILL.md");
            assert_eq!(written["result"]["path"], json!(path), "{written}");
            assert!(is_trusted(&project, &store));
            let listed = other.call("skills.list", json!({"cwd": project})).await;
            assert_eq!(
                listed["result"]["skills"][0]["scope"], "project",
                "{listed}"
            );
            let gone = json!({
                "path": path, "hash": written["result"]["hash"], "cwd": project,
            });
            let gone = other.call("skills.delete", gone).await;
            assert_eq!(gone["result"], json!({}), "{gone}");
            assert!(!path.parent().expect("a folder").exists());
            assert!(is_trusted(&project, &store));

            // The files beside it are no part of the project's trust without it.
            let written = other.call("skills.write", skill.clone()).await;
            let folder = path.parent().expect("a folder");
            std::fs::write(folder.join("notes.md"), "Notes").expect("written");
            let gone = json!({
                "path": path, "hash": written["result"]["hash"], "cwd": project,
            });
            let gone = other.call("skills.delete", gone).await;
            assert_eq!(gone["result"], json!({}), "{gone}");
            assert!(folder.join("notes.md").exists());
            assert!(is_trusted(&project, &store));
            let refused = other.call("skills.write", skill.clone()).await;
            assert_eq!(refused["error"]["data"]["code"], "denied", "{refused}");
            assert!(!path.exists());
            std::fs::remove_dir_all(folder).expect("removed");

            let elsewhere = root.join("elsewhere");
            std::fs::create_dir(&elsewhere).expect("made");
            std::os::unix::fs::symlink(&elsewhere, project.join(".servo/skills/deploy"))
                .expect("linked");
            let refused = other.call("skills.write", skill).await;
            let code = refused["error"]["data"]["code"].as_str();
            assert!(matches!(code, Some("denied" | "untrusted")), "{refused}");
            assert_eq!(std::fs::read_dir(&elsewhere).expect("read").count(), 0);
        },
    );
}

#[test]
fn an_app_is_told_the_colors_of_the_owners_themes() {
    at_home(
        "rpc::tests::skills::an_app_is_told_the_colors_of_the_owners_themes",
        |root| async move {
            let folder = root.join("home/.servo/themes");
            std::fs::create_dir_all(&folder).expect("made");
            let text = r##"{"extends": "dark", "app": {"sidebar": "#1d3327"}}"##;
            std::fs::write(folder.join("forest.json"), text).expect("written");
            let mut other = Other::greeting(&app(&root)).await;
            let listed = other.call("themes.list", json!({})).await;
            let forest = &listed["result"]["themes"][2];
            assert_eq!(forest["name"], "forest", "{listed}");
            assert_eq!(forest["app"]["sidebar.background"], "#1d3327", "{listed}");
            assert_eq!(listed["result"]["folder"], json!(folder), "{listed}");
        },
    );
}
