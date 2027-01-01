use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use servo_agent_plugin_sdk::{GitHubProblem, GitHubRepository, SecretValue};

use super::*;
use crate::branch::To;
use crate::branch::tests::{git, repository};
use crate::suggest::Edit;

/// GitHub, which makes the objects that it is sent in a repository here.
#[derive(Clone)]
pub(crate) struct Hub {
    root: std::path::PathBuf,
    pub(crate) sent: Arc<Mutex<Vec<(String, Value)>>>,
    /// What it has of the branch.
    pub(crate) head: Arc<Mutex<Option<String>>>,
    /// What it answers in place of the commit that it makes.
    pub(crate) makes: Option<String>,
    pub(crate) refuses: bool,
}

impl Hub {
    pub(crate) fn of(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            sent: Arc::default(),
            head: Arc::default(),
            makes: None,
            refuses: false,
        }
    }

    pub(crate) fn paths(&self) -> Vec<String> {
        let sent = self.sent.lock().unwrap();
        sent.iter().map(|(path, _)| path.clone()).collect()
    }
}

#[async_trait]
impl GitHubReader for Hub {
    async fn repository(&self) -> Option<GitHubRepository> {
        GitHubRepository::new("github.com", "ada", "shop")
    }

    async fn get(&self, path: &str) -> Result<Value, GitHubProblem> {
        let branch = path.strip_prefix("git/matching-refs/heads/").unwrap();
        let head = self.head.lock().unwrap().clone();
        let found = head.map(|id| {
            json!([{ "ref": format!("refs/heads/{branch}-more"), "object": { "sha": "0" } },
                   { "ref": format!("refs/heads/{branch}"), "object": { "sha": id } }])
        });
        Ok(found.unwrap_or_else(|| json!([])))
    }

    async fn query(&self, _: &str, _: Option<u64>) -> Result<Value, GitHubProblem> {
        Ok(json!({ "repository": { "defaultBranchRef": { "name": "trunk" } } }))
    }

    async fn job_log(&self, _: u64, _: usize) -> Result<String, GitHubProblem> {
        Err(GitHubProblem::NoSuch)
    }

    async fn owners_writer(&self) -> Result<Arc<dyn GitHubWriter>, GitHubProblem> {
        Ok(Arc::new(self.clone()))
    }
}

#[async_trait]
impl GitHubWriter for Hub {
    async fn send(&self, _: GitHubMethod, path: &str, body: Value) -> Result<Value, GitHubRefusal> {
        self.sent
            .lock()
            .unwrap()
            .push((path.to_owned(), body.clone()));
        if self.refuses {
            let answer = json!({ "message": "Validation Failed",
                "errors": [{ "message": "No commits between them" }] });
            return Err(GitHubRefusal::new(
                GitHubProblem::NoSuch,
                Some(422),
                Some(answer),
            ));
        }
        let field = |name: &str| body[name].as_str().unwrap_or_default().to_owned();
        Ok(match path {
            "git/trees" => {
                // What it was told of the files has to lead to the same tree.
                let index = self.root.join(".git/hub-index");
                let run = |args: &[&str], input: &str| {
                    use std::io::Write as _;
                    let mut git = std::process::Command::new("git");
                    git.args(args)
                        .current_dir(&self.root)
                        .env("GIT_INDEX_FILE", &index);
                    let pipe = std::process::Stdio::piped;
                    let mut child = git.stdin(pipe()).stdout(pipe()).spawn().unwrap();
                    child
                        .stdin
                        .take()
                        .unwrap()
                        .write_all(input.as_bytes())
                        .unwrap();
                    let said = child.wait_with_output().unwrap().stdout;
                    String::from_utf8(said).unwrap().trim().to_owned()
                };
                run(&["read-tree", &field("base_tree")], "");
                for file in body["tree"].as_array().unwrap() {
                    let text = file["content"].as_str().unwrap();
                    let blob = run(&["hash-object", "-w", "--stdin"], text);
                    let (mode, path) = (&file["mode"], &file["path"]);
                    let info = format!(
                        "{},{blob},{}",
                        mode.as_str().unwrap(),
                        path.as_str().unwrap()
                    );
                    run(&["update-index", "--add", "--cacheinfo", &info], "");
                }
                json!({ "sha": run(&["write-tree"], "") })
            }
            "git/commits" => {
                let who = |name: &str| {
                    let who = &body[name];
                    let at: Timestamp = who["date"].as_str().unwrap().parse().unwrap();
                    format!(
                        "{name} {} <{}> {} +0000",
                        who["name"].as_str().unwrap(),
                        who["email"].as_str().unwrap(),
                        at.as_second()
                    )
                };
                let parent = body["parents"][0].as_str().unwrap();
                let raw = format!(
                    "tree {}\nparent {parent}\n{}\n{}\n\n{}",
                    field("tree"),
                    who("author"),
                    who("committer"),
                    field("message")
                );
                let file = self.root.join(".git/hub-commit");
                std::fs::write(&file, raw).unwrap();
                let id = git(
                    &self.root,
                    &["hash-object", "-t", "commit", file.to_str().unwrap()],
                );
                json!({ "sha": self.makes.clone().unwrap_or(id) })
            }
            "pulls" => json!({ "number": 431 }),
            _ => json!({}),
        })
    }

    async fn mutate(&self, _: &str, _: Value) -> Result<Value, GitHubRefusal> {
        unreachable!("nothing asks for it")
    }

    async fn password(&self) -> Result<SecretValue, GitHubProblem> {
        Err(GitHubProblem::NoSuch)
    }
}

fn start(has_origin: bool) -> (tempfile::TempDir, Repository, Hub, String) {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap().join("shop");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("AGENTS.md"), "- Be kind\n").unwrap();
    repository(&root);
    if has_origin {
        git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    }
    let own = Repository::at(&root, &home.path().join("commits"))
        .unwrap()
        .unwrap();
    let edit = Edit {
        file: root.join("AGENTS.md"),
        old: Some("- Be kind\n".to_owned()),
        new: "- Be kind\n- Use hunter2\n".to_owned(),
    };
    let (branch, _) = own.add(To::New, "a", &[edit], "Add it\n\nWhy").unwrap();
    let hub = Hub::of(&root);
    (home, own, hub, branch)
}

fn accepted(own: &Repository, branch: &str) -> Accepted {
    Accepted {
        words: Words {
            title: "Add it".to_owned(),
            body: "Why".to_owned(),
        },
        commits: vec![own.tip(branch).unwrap()],
    }
}

fn plain(text: &str) -> String {
    text.to_owned()
}

#[tokio::test]
async fn the_same_commits_are_made_on_github_before_the_branch() {
    let (_home, own, hub, branch) = start(true);
    let opened = open(&hub, &own, &branch, &accepted(&own, &branch), &plain)
        .await
        .unwrap();
    assert_eq!(opened.number, 431);
    assert_eq!(opened.url, "https://github.com/ada/shop/pull/431");
    assert_eq!(
        hub.paths(),
        ["git/trees", "git/commits", "git/refs", "pulls"]
    );
    let tip = git(&hub.root, &["rev-parse", &branch]);
    let sent = hub.sent.lock().unwrap().clone();
    assert_eq!(
        sent[2].1,
        json!({ "ref": format!("refs/heads/{branch}"), "sha": tip })
    );
    assert_eq!(
        sent[3].1,
        json!({ "head": branch, "base": "main", "title": "Add it", "body": "Why" })
    );
    let known = format!("refs/remotes/origin/{branch}");
    assert_eq!(git(&hub.root, &["rev-parse", &known]), tip);
}

#[tokio::test]
async fn a_branch_that_github_has_is_not_pushed_again() {
    let (_home, own, hub, branch) = start(false);
    *hub.head.lock().unwrap() = Some(git(&hub.root, &["rev-parse", &branch]));
    open(&hub, &own, &branch, &accepted(&own, &branch), &plain)
        .await
        .unwrap();
    assert_eq!(hub.paths(), ["pulls"]);
    assert_eq!(hub.sent.lock().unwrap()[0].1["base"], "trunk");

    *hub.head.lock().unwrap() = Some("1".repeat(40));
    let why = open(&hub, &own, &branch, &accepted(&own, &branch), &plain)
        .await
        .unwrap_err();
    assert!(why.starts_with("GitHub has another branch called"), "{why}");
}

#[tokio::test]
async fn nothing_reaches_a_branch_when_something_is_wrong() {
    let (_home, own, mut hub, branch) = start(true);
    let hides = |text: &str| text.replace("hunter2", "[hidden]");
    let why = open(&hub, &own, &branch, &accepted(&own, &branch), &hides)
        .await
        .unwrap_err();
    assert!(why.starts_with("There is something like a secret"), "{why}");
    assert!(hub.paths().is_empty());

    hub.makes = Some("2".repeat(40));
    let why = open(&hub, &own, &branch, &accepted(&own, &branch), &plain)
        .await
        .unwrap_err();
    assert!(why.starts_with("GitHub made another commit"), "{why}");
    assert!(!hub.paths().contains(&"git/refs".to_owned()));

    hub.refuses = true;
    let why = open(&hub, &own, &branch, &accepted(&own, &branch), &plain)
        .await
        .unwrap_err();
    assert_eq!(why, "GitHub refused it: No commits between them");
}
