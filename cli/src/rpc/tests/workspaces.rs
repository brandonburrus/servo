use std::fs;
use std::path::Path;
use std::process::Command;

use super::*;

const LATER: &str = "01JR0000000000000000000009";

fn git(dir: &Path, args: &[&str]) {
    let mut git = Command::new("git");
    let git = git.arg("-C").arg(dir);
    let git = git.args(["-c", "user.name=t", "-c", "user.email=t@example.com"]);
    let git = git.args(args);
    assert!(git.output().expect("git runs").status.success(), "{args:?}");
}

/// The roots of the projects that are listed.
async fn roots(other: &mut Other) -> Vec<String> {
    let listed = other.call("workspaces.list", json!({})).await;
    let rows = listed["result"]["workspaces"].as_array().expect("rows");
    let root = |row: &Value| row["root"].as_str().expect("a root").to_owned();
    rows.iter().map(root).collect()
}

fn code(answer: &Value) -> &str {
    answer["error"]["data"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("{answer} is no refusal"))
}

#[test]
fn a_project_is_named_hidden_and_shown_again() {
    at_home(
        "rpc::tests::workspaces::a_project_is_named_hidden_and_shown_again",
        |root| async move {
            let root = root.canonicalize().expect("it is there");
            let project = root.join("project");
            fs::create_dir_all(project.join("deep/.git")).expect("made");
            store_session(&root, STORED, &project.to_string_lossy());
            let mut other = Other::greeting(&app(&root)).await;
            let listed = other.call("workspaces.list", json!({})).await;
            let row = json!({"root": project, "name": "project"});
            assert_eq!(listed["result"], json!({"workspaces": [row]}));

            let set = json!({"root": project, "name": " Mine ", "icon": "leaf", "color": "teal"});
            let set = other.call("workspaces.set", set).await;
            assert_eq!(set["result"], json!({}), "{set}");
            let told = other.hears().await.expect("something is told");
            assert_eq!(told["method"], "workspaces.changed", "{told}");
            let set = json!({"root": project, "color": ""});
            other.call("workspaces.set", set).await;
            let listed = other.call("workspaces.list", json!({})).await;
            let row = json!({"root": project, "name": "Mine", "icon": "leaf"});
            assert_eq!(listed["result"], json!({"workspaces": [row]}));

            for wrong in [
                json!({"root": project, "name": "two\nlines"}),
                json!({"root": project, "icon": "a b"}),
                json!({"root": project, "name": "a".repeat(81)}),
                json!({"root": root, "name": "nobody worked here"}),
            ] {
                let refused = other.call("workspaces.set", wrong).await;
                assert!(refused.get("error").is_some(), "{refused}");
            }

            let hide = json!({"root": project, "hidden": true});
            other.call("workspaces.set", hide).await;
            assert_eq!(roots(&mut other).await, Vec::<String>::new());
            let sessions = other.call("sessions.list", json!({})).await;
            assert_eq!(sessions["result"]["sessions"], json!([]), "{sessions}");
            let there = json!({"cwd": project});
            let sessions = other.call("sessions.list", there).await;
            let session = &sessions["result"]["sessions"][0];
            assert_eq!(session["root"], json!(project), "{sessions}");

            // One that starts there shows it again.
            let marks = root.join("home/.servo/workspaces.json");
            let text = fs::read_to_string(&marks).expect("read");
            let mut said: Value = serde_json::from_str(&text).expect("JSON");
            said["workspaces"][project.to_str().expect("UTF-8")]["hidden_at"] = json!("2000");
            fs::write(&marks, said.to_string()).expect("written");
            store_session(&root, LATER, &project.to_string_lossy());
            assert_eq!(roots(&mut other).await, [project.to_string_lossy()]);
            let sessions = other.call("sessions.list", json!({})).await;
            let sessions = sessions["result"]["sessions"].as_array().map(Vec::len);
            assert_eq!(sessions, Some(2));

            fs::write(&marks, "{").expect("written");
            let listed = other.call("workspaces.list", json!({})).await;
            let listed = &listed["result"];
            assert_eq!(listed["workspaces"][0]["name"], "project", "{listed}");
            assert!(listed["warnings"][0]["hint"].is_string(), "{listed}");
        },
    );
}

#[test]
fn a_folder_that_was_opened_can_be_changed_before_a_session_works_in_it() {
    at_home(
        "rpc::tests::workspaces::a_folder_that_was_opened_can_be_changed_before_a_session_works_in_it",
        |root| async move {
            let root = root.canonicalize().expect("it is there");
            let project = root.join("added");
            fs::create_dir(&project).expect("made");
            let mut other = Other::greeting(&app(&root)).await;
            let teal = json!({"root": project, "color": "teal"});
            let refused = other.call("workspaces.set", teal.clone()).await;
            assert_eq!(code(&refused), "not_found", "{refused}");

            other.call("folders.open", json!({"path": project})).await;
            let set = other.call("workspaces.set", teal).await;
            assert_eq!(set["result"], json!({}), "{set}");
            let named = json!({"root": project, "name": "Mine", "icon": "cog"});
            let set = other.call("workspaces.set", named).await;
            assert_eq!(set["result"], json!({}), "{set}");
            let listed = other.call("workspaces.list", json!({})).await;
            let row = json!({"root": project, "name": "Mine", "icon": "cog", "color": "teal"});
            assert_eq!(listed["result"]["workspaces"], json!([row]), "{listed}");
        },
    );
}

#[test]
fn the_worktrees_of_a_repository_are_one_project() {
    at_home(
        "rpc::tests::workspaces::the_worktrees_of_a_repository_are_one_project",
        |root| async move {
            let root = root.canonicalize().expect("it is there");
            let project = root.join("repository");
            fs::create_dir_all(project.join("src")).expect("made");
            git(&root, &["init", "-q", "repository"]);
            fs::write(project.join("a"), "").expect("written");
            git(&project, &["add", "a"]);
            git(&project, &["commit", "-qm", "a"]);
            git(&project, &["worktree", "add", "-q", "../beside"]);
            let gone = project.join(".worktrees/gone");
            for (id, dir) in [
                (STORED, root.join("beside")),
                (LATER, project.join("src")),
                ("01JR0000000000000000000008", gone),
            ] {
                store_session(&root, id, &dir.to_string_lossy());
            }
            let mut other = Other::greeting(&app(&root)).await;
            assert_eq!(roots(&mut other).await, [project.to_string_lossy()]);

            let list = |root: &Path| json!({"root": root});
            let beside = other.call("files.list", list(&root.join("beside"))).await;
            let entries = beside["result"]["entries"].as_array().expect("entries");
            assert!(entries.iter().any(|entry| entry["name"] == "a"), "{beside}");
            // One that only claims to be a worktree of it is not.
            let claims = root.join("claims");
            fs::create_dir(&claims).expect("made");
            fs::copy(root.join("beside/.git"), claims.join(".git")).expect("copied");
            for foreign in [&claims, &root, &project.join("src")] {
                let refused = other.call("files.list", list(foreign)).await;
                assert_eq!(code(&refused), "denied", "{refused}");
            }
        },
    );
}

#[test]
fn a_project_that_is_made_is_trusted_and_listed() {
    at_home(
        "rpc::tests::workspaces::a_project_that_is_made_is_trusted_and_listed",
        |root| async move {
            let root = root.canonicalize().expect("it is there");
            let mut other = Other::greeting(&app(&root)).await;
            let path = root.join("fresh");
            let make = json!({"path": path, "name": "New", "git": true});
            let made = other.call("workspaces.create", make.clone()).await;
            assert_eq!(made["result"], json!({"root": path}), "{made}");
            assert!(path.join(".git/HEAD").exists());
            let listed = other.call("workspaces.list", json!({})).await;
            let row = json!({"root": path, "name": "New", "trusted": true});
            assert_eq!(listed["result"]["workspaces"], json!([row]));

            let again = other.call("workspaces.create", make).await;
            assert_eq!(code(&again), "exists");
            let home = root.join("home/.servo");
            for (path, git, said) in [
                (root.join("none/here"), true, "not_found"),
                (home.join("mine"), true, "denied"),
                (home.join("sessions/mine"), true, "denied"),
                (path.join("inside"), false, "invalid"),
                ("here".into(), true, "invalid"),
                (root.join("a/../b"), true, "invalid"),
            ] {
                fs::create_dir_all(home.join("sessions")).expect("made");
                let make = json!({"path": path, "git": git});
                let refused = other.call("workspaces.create", make).await;
                assert!(refused.get("error").is_some(), "{refused}");
                if said != "invalid" {
                    assert_eq!(code(&refused), said, "{refused}");
                }
                assert!(!path.exists(), "{}", path.display());
            }
        },
    );
}

#[test]
fn an_app_reads_the_files_of_a_folder_that_was_chosen() {
    at_home(
        "rpc::tests::workspaces::an_app_reads_the_files_of_a_folder_that_was_chosen",
        |root| async move {
            let root = root.canonicalize().expect("it is there");
            let project = root.join("chosen");
            fs::create_dir_all(project.join("src")).expect("made");
            let key = project.join("key.pem");
            fs::write(&key, "s3cret").expect("written");
            fs::write(project.join("src/main.rs"), "fn main() {}\n").expect("written");
            let config = json!({"sandbox": {"read_deny": [key]}});
            fs::write(project.join(".servo.json"), config.to_string()).expect("written");
            let mut other = Other::greeting(&app(&root)).await;
            let read = json!({"root": project, "path": "src/main.rs"});
            let refused = other.call("files.read", read.clone()).await;
            assert_eq!(code(&refused), "denied");

            let folders = other.call("folders.list", json!({"path": root})).await;
            let folders = folders["result"]["folders"].as_array().expect("folders");
            assert!(folders.contains(&json!({"path": project})), "{folders:?}");
            let start = other.call("folders.list", json!({})).await;
            let home = &start["result"]["folders"][0]["path"];
            assert!(home.as_str().expect("a path").ends_with("home"), "{start}");
            let opened = other.call("folders.open", json!({"path": project})).await;
            assert_eq!(opened["result"], json!({"root": project}), "{opened}");

            let said = other.call("files.read", read).await;
            assert_eq!(said["result"]["text"], "fn main() {}\n", "{said}");
            let hash = &said["result"]["sha256"];
            let write = |root: &Path, path: &str, text: &str| json!({"root": root, "path": path, "text": text, "sha256": hash});
            let main = "src/main.rs";
            let saved = other
                .call("files.write", write(&project, main, "fn it() {}\n"))
                .await;
            assert!(saved["result"]["sha256"].is_string(), "{saved}");
            let refused = other
                .call("files.write", write(&project, main, "late"))
                .await;
            assert_eq!(code(&refused), "changed");
            let refused = other
                .call("files.write", write(&project, "key.pem", "x"))
                .await;
            assert_eq!(code(&refused), "denied");
            let refused = other.call("files.write", write(&root, "x", "x")).await;
            assert_eq!(code(&refused), "denied");
            let text = fs::read_to_string(project.join(main)).expect("read");
            assert_eq!(text, "fn it() {}\n");
            fs::write(project.join(main), "fn main() {}\n").expect("written");
            let listed = other.call("files.list", json!({"root": project})).await;
            let entries = &listed["result"]["entries"];
            assert_eq!(entries[0], json!({"name": "src", "kind": "folder"}));
            let denied = json!({"name": "key.pem", "kind": "file", "bytes": 6, "denied": true});
            assert_eq!(entries[2], denied, "{listed}");
            let read = json!({"root": project, "path": "key.pem"});
            let refused = other.call("files.read", read).await;
            assert_eq!(code(&refused), "denied");
            assert!(!refused.to_string().contains("s3cret"));
            let attach = |path: &str| json!({"folder": project, "path": path});
            let said = other.call("files.attach", attach("src/main.rs")).await;
            assert_eq!(said["result"]["name"], "main.rs", "{said}");
            assert_eq!(said["result"]["content"]["text"], "fn main() {}\n");
            let refused = other.call("files.attach", attach("key.pem")).await;
            assert_eq!(code(&refused), "denied");
            let refused = other.call("files.attach", attach("src")).await;
            assert_eq!(code(&refused), "invalid", "{refused}");
            let find = json!({"root": project, "text": "ma"});
            let found = other.call("files.find", find).await;
            assert_eq!(found["result"], json!({"paths": ["src/main.rs"]}));

            let secrets = json!({"path": root.join("home/.ssh")});
            fs::create_dir_all(root.join("home/.ssh")).expect("made");
            for method in ["folders.open", "folders.list"] {
                let refused = other.call(method, secrets.clone()).await;
                assert_eq!(code(&refused), "denied", "{method}");
            }
        },
    );
}

#[test]
fn an_app_hears_of_the_files_it_watches() {
    at_home(
        "rpc::tests::workspaces::an_app_hears_of_the_files_it_watches",
        |root| async move {
            let root = root.canonicalize().expect("it is there");
            let project = root.join("project");
            fs::create_dir_all(project.join("src")).expect("made");
            let mut other = Other::greeting(&app(&root)).await;
            other.call("folders.open", json!({"path": project})).await;
            let watch = |paths: Value| json!({"root": project, "paths": paths});
            let first = watch(json!(["src", "notes"]));
            let answer = other.call("files.watch", first).await;
            assert_eq!(answer["result"], json!({}), "{answer}");
            fs::write(project.join("notes"), "").expect("written");
            let told = other.hears().await.expect("something is told");
            let changed = json!({"root": project, "paths": ["notes"]});
            assert_eq!(told["method"], "files.changed");
            assert_eq!(told["params"], changed);

            // The next one takes its place, also when both are asked at once.
            other.ask("files.watch", watch(json!(["notes"]))).await;
            other.call("files.watch", watch(json!(["src"]))).await;
            fs::write(project.join("notes"), "more").expect("written");
            fs::write(project.join("src/a"), "").expect("written");
            let told = loop {
                let told = other.hears().await.expect("something is told");
                if told.get("method").is_some() {
                    break told;
                }
            };
            assert_eq!(told["params"]["paths"], json!(["src"]), "{told}");

            let many = watch(json!(vec!["a"; 201]));
            for wrong in [many, watch(json!(["../out"]))] {
                let refused = other.call("files.watch", wrong).await;
                assert!(refused.get("error").is_some(), "{refused}");
            }
        },
    );
}

#[test]
fn a_project_without_pull_requests_says_why() {
    at_home(
        "rpc::tests::workspaces::a_project_without_pull_requests_says_why",
        |root| async move {
            let root = root.canonicalize().expect("it is there");
            let (project, _) = settings::trusted(&root);
            let other_project = root.join("other");
            fs::create_dir_all(&other_project).expect("made");
            git(&other_project, &["init", "-q"]);
            fs::write(other_project.join(".servo.json"), "{}").expect("written");
            store_session(&root, STORED, &project.to_string_lossy());
            store_session(&root, LATER, &other_project.to_string_lossy());
            let mut other = Other::greeting(&app(&root)).await;

            let asked = json!({"root": project});
            let said = other.call("workspaces.pulls", asked.clone()).await;
            let none = json!({"pulls": [], "why": "no_repository"});
            assert_eq!(said["result"], none, "{said}");
            let said = other.call("pulls.list", asked.clone()).await;
            assert_eq!(said["result"], none, "{said}");
            let one = json!({"root": project, "number": 7});
            let said = other.call("pulls.read", one).await;
            assert_eq!(said["result"], json!({"why": "no_repository"}), "{said}");
            for method in ["workspaces.pulls", "pulls.list", "pulls.read"] {
                let asked = json!({"root": other_project, "number": 7});
                let said = other.call(method, asked).await;
                assert_eq!(said["result"]["why"], "untrusted", "{said}");
            }
            for root in [&project, &other_project] {
                let typed = json!({"root": root, "typed": ""});
                let said = other.call("workspaces.references", typed).await;
                let none = json!({"absent": true});
                assert_eq!(said["result"], none, "{said}");
            }
            let said = other.call("workspaces.pulls", json!({"root": root})).await;
            assert_eq!(code(&said), "not_found");

            let config = root.join("home/.servo/config.json");
            fs::write(config, r#"{"github": {"disabled": true}}"#).expect("written");
            let said = other.call("workspaces.pulls", asked).await;
            assert_eq!(said["result"]["why"], "off", "{said}");
        },
    );
}

#[test]
fn an_app_lists_the_scripts_of_a_project_and_shares_one() {
    at_home(
        "rpc::tests::workspaces::an_app_lists_the_scripts_of_a_project_and_shares_one",
        |root| async move {
            let project = root.canonicalize().expect("it is there").join("project");
            fs::create_dir_all(project.join("docs")).expect("made");
            fs::create_dir_all(project.join("node_modules/a")).expect("made");
            fs::write(project.join(".gitignore"), "node_modules\n").expect("written");
            let package = r#"{"scripts": {"dev": "astro dev"}}"#;
            for file in ["docs/package.json", "node_modules/a/package.json"] {
                fs::write(project.join(file), package).expect("written");
            }
            let mut other = Other::greeting(&app(&root)).await;
            let asked = json!({"root": project});
            let refused = other.call("scripts.list", asked.clone()).await;
            assert_eq!(code(&refused), "denied", "{refused}");
            other.call("folders.open", json!({"path": project})).await;
            let found = json!({"name": "dev", "command": "npm run dev", "does": "astro dev", "file": "docs/package.json", "folder": "docs"});
            let said = other.call("scripts.list", asked).await;
            assert_eq!(said["result"]["scripts"], json!([found]), "{said}");

            let set = |was: Option<&str>, script: Value| json!({"root": project, "was": was, "script": script});
            let one = |name: &str| json!({"name": name, "command": "ls"});
            for asked in [
                set(None, one("One")),
                set(None, one("Two")),
                set(Some("One"), one("Zero")),
            ] {
                let said = other.call("scripts.set", asked).await;
                assert!(said.get("error").is_none(), "{said}");
            }
            let file = project.join(".servo/scripts.json");
            let text = fs::read_to_string(&file).expect("read");
            assert_eq!(
                text,
                "{\n  \"scripts\": {\n    \"Zero\": \"ls\",\n    \"Two\": \"ls\"\n  }\n}\n"
            );
            for wrong in [set(None, one("Two")), set(None, one(" "))] {
                let refused = other.call("scripts.set", wrong).await;
                assert_eq!(code(&refused), "invalid", "{refused}");
            }
            other
                .call("scripts.set", set(Some("Zero"), Value::Null))
                .await;
            let text = fs::read_to_string(&file).expect("read");
            assert_eq!(text, "{\n  \"scripts\": {\n    \"Two\": \"ls\"\n  }\n}\n");
            fs::write(&file, "{").expect("written");
            let refused = other.call("scripts.set", set(None, one("Three"))).await;
            assert_eq!(code(&refused), "invalid", "{refused}");
            assert_eq!(fs::read_to_string(&file).expect("read"), "{");
        },
    );
}

#[test]
fn an_app_asks_whether_a_server_here_has_a_page() {
    at_home(
        "rpc::tests::workspaces::an_app_asks_whether_a_server_here_has_a_page",
        |root| async move {
            use std::io::{Read as _, Write as _};
            let server = std::net::TcpListener::bind("127.0.0.1:0").expect("bound");
            let port = server.local_addr().expect("bound").port();
            std::thread::spawn(move || {
                for stream in server.incoming() {
                    let mut stream = stream.expect("connected");
                    let mut asked = [0; 1024];
                    let size = stream.read(&mut asked).expect("read");
                    let said = match &asked[..size] {
                        it if it.starts_with(b"GET /page") => {
                            "200 OK\r\ncontent-type: text/html; charset=utf-8"
                        }
                        it if it.starts_with(b"GET /here") => "302 Found\r\nlocation: /page",
                        it if it.starts_with(b"GET /away") => {
                            "302 Found\r\nlocation: https://example.com/"
                        }
                        _ => "200 OK\r\ncontent-type: application/json",
                    };
                    let said = format!(
                        "HTTP/1.1 {said}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                    );
                    stream.write_all(said.as_bytes()).expect("written");
                }
            });
            let mut other = Other::greeting(&app(&root)).await;
            for (path, page) in [
                ("page", true),
                ("here", true),
                ("away", false),
                ("api", false),
            ] {
                let asked = json!({"address": format!("http://127.0.0.1:{port}/{path}")});
                let said = other.call("scripts.try", asked).await;
                assert_eq!(
                    said["result"],
                    json!({"answers": true, "page": page}),
                    "{path}"
                );
            }
            let nobody = std::net::TcpListener::bind("127.0.0.1:0").expect("bound");
            let free = nobody.local_addr().expect("bound").port();
            drop(nobody);
            let asked = json!({"address": format!("http://localhost:{free}")});
            let said = other.call("scripts.try", asked).await;
            assert_eq!(said["result"], json!({"answers": false, "page": false}));
            for address in [
                "http://example.com",
                "http://localhost.example.com",
                "file:///etc/hosts",
                "x",
            ] {
                let refused = other.call("scripts.try", json!({"address": address})).await;
                assert_eq!(code(&refused), "invalid", "{refused}");
            }
        },
    );
}
