//! The branches of a project, and moving a session to a worktree.

use std::path::Path;

use servo_agent_core::{ProjectContent, TRUST_FILE, TrustStore};

use super::*;
use crate::worktree::testing::{commit, git_in, repository};

/// A repository with a second branch, which the session [`STORED`] works in a folder of.
fn project(root: &Path) -> PathBuf {
    let project = root.join("project").canonicalize().expect("a folder");
    repository(&project, false);
    git_in(&project, &["switch", "--quiet", "-c", "feature/sheds"]);
    commit(&project, "shed", "red\n");
    git_in(&project, &["switch", "--quiet", "main"]);
    let folder = project.join("docs");
    std::fs::create_dir(&folder).expect("a folder");
    store_session(root, STORED, folder.to_str().expect("UTF-8"));
    project
}

fn trust(root: &Path, project: &Path) {
    let store = TrustStore::at(root.join("home/.servo").join(TRUST_FILE));
    let content = ProjectContent::resolve(project).expect("read");
    store.grant(&content).expect("granted");
}

/// The code of the error that `method` is refused with.
async fn refused(other: &mut Other, method: &str, params: Value) -> Value {
    let refused = other.call(method, params).await;
    refused["error"]["data"]["code"].clone()
}

#[test]
fn a_trusted_project_switches_its_branch() {
    at_home(
        "rpc::tests::branching::a_trusted_project_switches_its_branch",
        |root| async move {
            let project = project(&root);
            let folder = project.join("docs");
            let mut other = Other::greeting(&app(&root)).await;
            let ask = json!({"folder": folder, "changes": true});
            let listed = other.call("workspaces.branches", ask.clone()).await;
            let found = &listed["result"];
            assert_eq!(found["root"], json!(project), "{listed}");
            assert_eq!(found["repository"], true, "{listed}");
            assert_eq!(found["current"], "main", "{listed}");
            assert_eq!(found["branches"][0]["name"], "feature/sheds", "{listed}");
            assert_eq!(found["changed"], Value::Null, "git runs what it says");

            let go = json!({"folder": folder, "branch": "feature/sheds"});
            let code = refused(&mut other, "workspaces.switch", go.clone()).await;
            assert_eq!(code, "untrusted");
            trust(&root, &project);
            let listed = other.call("workspaces.branches", ask).await;
            assert_eq!(listed["result"]["changed"], 0, "{listed}");
            let went = other.call("workspaces.switch", go).await;
            assert_eq!(went["result"]["current"], "feature/sheds", "{went}");
            assert_eq!(went["result"]["branches"][0]["name"], "main", "{went}");
            assert!(project.join("shed").is_file());

            // A new one takes along what is not committed, and going back would lose it.
            std::fs::write(project.join("shed"), "blue\n").expect("written");
            let new = json!({"folder": folder, "branch": "blue", "new": true});
            let made = other.call("workspaces.switch", new.clone()).await;
            assert_eq!(made["result"]["current"], "blue", "{made}");
            assert_eq!(made["result"]["changed"], 1, "{made}");
            for (branch, new, code) in [
                ("blue", true, "other"),
                ("-x", true, "other"),
                ("no-such", false, "not_found"),
                ("main", false, "other"),
            ] {
                let go = json!({"folder": folder, "branch": branch, "new": new});
                let was = refused(&mut other, "workspaces.switch", go).await;
                assert_eq!(was, code, "{branch}");
            }
            let shed = std::fs::read_to_string(project.join("shed"));
            assert_eq!(shed.expect("still there"), "blue\n");
        },
    );
}

#[test]
fn what_is_not_committed_can_be_read_without_a_session() {
    at_home(
        "rpc::tests::branching::what_is_not_committed_can_be_read_without_a_session",
        |root| async move {
            let project = project(&root);
            std::fs::write(project.join("README"), "changed\n").expect("written");
            std::fs::write(project.join("docs/new.md"), "new\n").expect("written");
            let before = git_in(&project, &["status", "--porcelain"]);
            let mut other = Other::greeting(&app(&root)).await;
            let ask = json!({"folder": project.join("docs")});
            let code = refused(&mut other, "workspaces.changes", ask.clone()).await;
            assert_eq!(code, "untrusted");
            trust(&root, &project);

            let read = other.call("workspaces.changes", ask).await;
            let set = &read["result"];
            assert_eq!(set["root"], json!(project), "{read}");
            assert_eq!(set["view"]["kind"], "uncommitted", "{read}");
            let files = set["files"].as_array().expect("files");
            let paths: Vec<_> = files.iter().map(|file| &file["path"]).collect();
            assert_eq!(paths, ["README", "docs/new.md"], "{read}");
            let ask = json!({"folder": project, "file": files[0]});
            let diff = other.call("workspaces.file_changes", ask).await;
            let lines = diff["result"]["hunks"][0]["lines"].as_array();
            let lines = lines.unwrap_or_else(|| panic!("{diff}"));
            let new = json!({"side": "after", "text": "changed"});
            assert!(lines.contains(&new), "{diff}");
            for (side, text, offset) in [
                ("before", "", 99),
                ("after", "Y2hhbmdlZAo=", 0),
                ("after", "ZWQK", 5),
            ] {
                let ask =
                    json!({"folder": project, "file": files[0], "side": side, "offset": offset});
                let part = other.call("workspaces.file_content", ask).await;
                assert_eq!(part["result"]["data_b64"], text, "{part}");
            }
            assert_eq!(git_in(&project, &["status", "--porcelain"]), before);

            let plain = root.canonicalize().expect("a folder").join("plain");
            std::fs::create_dir(&plain).expect("a folder");
            let ask = json!({"folder": plain});
            let code = refused(&mut other, "workspaces.changes", ask.clone()).await;
            assert_eq!(code, "denied", "the app did not open it");
            other.call("folders.open", json!({"path": plain})).await;
            let code = refused(&mut other, "workspaces.changes", ask).await;
            assert_eq!(code, "invalid", "it has no repository");
        },
    );
}

#[test]
fn what_a_reply_names_is_found_in_its_project() {
    at_home(
        "rpc::tests::branching::what_a_reply_names_is_found_in_its_project",
        |root| async move {
            let project = project(&root);
            std::fs::write(project.join("docs/new.md"), "new\n").expect("written");
            std::fs::create_dir_all(project.join("src/ui")).expect("a folder");
            std::fs::write(project.join("src/ui/page.ts"), "1\n").expect("written");
            let head = git_in(&project, &["rev-parse", "HEAD"]);
            let (head, whole) = (head.trim(), project.join("README"));
            let mut other = Other::greeting(&app(&root)).await;
            // The project is not trusted, and nothing of it runs for this.
            let names = [
                "new.md",
                "README",
                "../README",
                "docs/",
                "ui/page.ts",
                &head[..8],
                "feature/sheds",
                "main",
                "../../project/README",
                "/etc/hosts",
                "no-such",
                whole.to_str().expect("UTF-8"),
            ];
            let ask = json!({"folder": project.join("docs"), "names": names});
            let said = other.call("workspaces.named", ask).await;
            assert_eq!(said["result"]["root"], json!(project), "{said}");
            let of = |name: &str| {
                let found = said["result"]["found"].as_array().expect("names");
                let it = found.iter().find(|it| it["name"] == name);
                it.map(|it| it["thing"].clone()).unwrap_or_default()
            };
            for (name, is, path) in [
                ("new.md", "file", "docs/new.md"),
                ("README", "file", "README"),
                ("../README", "file", "README"),
                (names[11], "file", "README"),
                ("docs/", "folder", "docs"),
                ("ui/page.ts", "file", "src/ui/page.ts"),
            ] {
                assert_eq!(of(name), json!({"is": is, "path": path}), "{name}");
            }
            let commit = of(&head[..8]);
            assert_eq!(
                (&commit["is"], &commit["id"]),
                (&json!("commit"), &json!(head))
            );
            assert_eq!(commit["changed"]["files"], 1, "{commit}");
            let branch = of("feature/sheds");
            assert_eq!(
                (&branch["is"], &branch["local"]),
                (&json!("branch"), &json!(true))
            );
            assert_eq!(branch["current"], Value::Null, "{branch}");
            assert_eq!(of("main")["current"], true);
            for no in ["../../project/README", "/etc/hosts", "no-such"] {
                assert_eq!(of(no), Value::Null, "{no}");
            }

            let many = vec!["a"; 201];
            let ask = json!({"folder": project, "names": many});
            assert_eq!(
                refused(&mut other, "workspaces.named", ask).await,
                "invalid"
            );
            let plain = root.canonicalize().expect("a folder").join("plain");
            std::fs::create_dir(&plain).expect("a folder");
            let ask = json!({"folder": plain, "names": ["a"]});
            assert_eq!(refused(&mut other, "workspaces.named", ask).await, "denied");
        },
    );
}

#[test]
fn only_folders_the_app_may_read_have_branches() {
    at_home(
        "rpc::tests::branching::only_folders_the_app_may_read_have_branches",
        |root| async move {
            project(&root);
            let elsewhere = root.canonicalize().expect("a folder").join("elsewhere");
            repository(&elsewhere, false);
            let plain = elsewhere.with_file_name("plain");
            std::fs::create_dir(&plain).expect("a folder");
            let mut other = Other::greeting(&app(&root)).await;
            for folder in [&elsewhere, &plain] {
                let ask = json!({"folder": folder});
                let code = refused(&mut other, "workspaces.branches", ask.clone()).await;
                assert_eq!(code, "denied", "{folder:?}");
                other.call("folders.open", json!({"path": folder})).await;
                let listed = other.call("workspaces.branches", ask).await;
                assert_eq!(listed["result"]["root"], json!(folder), "{listed}");
            }
            // The first session of one can have a worktree before it is listed.
            let tree = elsewhere.with_file_name("tree");
            let path = tree.to_str().expect("UTF-8");
            git_in(&elsewhere, &["worktree", "add", "-q", "-b", "beside", path]);
            let listed = other
                .call("workspaces.branches", json!({"folder": tree}))
                .await;
            assert_eq!(listed["result"]["root"], json!(tree), "{listed}");
            assert_eq!(listed["result"]["linked"], true, "{listed}");
            let go = json!({"folder": plain, "branch": "main"});
            let code = refused(&mut other, "workspaces.switch", go).await;
            assert_eq!(code, "invalid");
        },
    );
}

#[test]
fn a_session_goes_on_in_a_worktree_with_what_is_not_committed() {
    at_home(
        "rpc::tests::branching::a_session_goes_on_in_a_worktree_with_what_is_not_committed",
        |root| async move {
            let project = project(&root);
            trust(&root, &project);
            std::fs::write(project.join("README"), "changed\n").expect("written");
            std::fs::write(project.join("docs/new.md"), "new\n").expect("written");
            let before = git_in(&project, &["status", "--porcelain"]);
            let mut other = Other::greeting(&app(&root)).await;
            // That writes the index, which says where it is.
            let name = json!({"id": STORED, "name": "The shed"});
            other.call("sessions.rename", name).await;
            let ask = json!({"id": STORED});
            let moved = other.call("sessions.move_to_worktree", ask.clone()).await;
            let place = &moved["result"];
            let top = PathBuf::from(place["root"].as_str().unwrap_or_else(|| panic!("{moved}")));
            assert_eq!(place["cwd"], json!(top.join("docs")), "{moved}");
            assert_eq!(place["notes"], Value::Null, "{moved}");
            assert_eq!(git_in(&top, &["status", "--porcelain"]), before);
            assert_eq!(git_in(&project, &["status", "--porcelain"]), before);
            let heads = [&top, &project].map(|dir| git_in(dir, &["rev-parse", "HEAD"]));
            assert_eq!(heads[0], heads[1], "nothing was committed for it");
            assert_eq!(git_in(&project, &["for-each-ref", "refs/servo"]), "");

            let listed = other.call("sessions.list", json!({})).await;
            let row = &listed["result"]["sessions"][0];
            assert_eq!(row["cwd"], json!(top.join("docs")), "{listed}");
            let ask_there = json!({"folder": top.join("docs"), "changes": true});
            let there = other.call("workspaces.branches", ask_there).await;
            assert_eq!(there["result"]["linked"], true, "{there}");
            assert_eq!(there["result"]["current"], place["branch"], "{there}");
            assert_eq!(there["result"]["changed"], 2, "{there}");
            assert_eq!(there["result"]["worktrees"], Value::Null, "{there}");
            let ask_here = json!({"folder": project});
            let here = other.call("workspaces.branches", ask_here).await;
            let trees = json!([{"path": top, "branch": place["branch"]}]);
            assert_eq!(here["result"]["worktrees"], trees, "{here}");
            let code = refused(&mut other, "sessions.move_to_worktree", ask).await;
            assert_eq!(code, "invalid", "it has one");
        },
    );
}

#[test]
fn a_new_worktree_starts_from_the_branch_that_was_chosen() {
    at_home(
        "rpc::tests::branching::a_new_worktree_starts_from_the_branch_that_was_chosen",
        |root| async move {
            let project = project(&root);
            trust(&root, &project);
            let mut other = Other::greeting(&app(&root)).await;
            let without = json!({"new": {"cwd": project, "base": "feature/sheds"}});
            let code = refused(&mut other, "sessions.open", without).await;
            assert_eq!(code, "invalid", "it would not be used");
            let new =
                json!({"cwd": project, "worktree": {"new": "sheds"}, "base": "feature/sheds"});
            let opened = other.call("sessions.open", json!({"new": new})).await;
            let id = opened["result"]["opened"]["id"].clone();
            assert!(id.is_string(), "{opened}");
            let heads = git_in(&project, &["worktree", "list", "--porcelain"]);
            let sheds = git_in(&project, &["rev-parse", "feature/sheds"]);
            assert!(heads.contains(sheds.trim()), "{heads}");
            assert!(!project.join("shed").exists(), "the checkout stays on main");
            other.call("sessions.stop", json!({"id": id})).await;
        },
    );
}
