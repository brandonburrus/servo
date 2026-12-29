use std::fs;
use std::path::PathBuf;

use super::*;

const REVIEW: &str = "\
---
name: review
description: Review a change
inputs:
  files (list): The files to read
  goal (text, optional): What it is for
limits: { cost: 2, time: 1h }
---

# Look
- for each: file in files

Look at {{file}}.

# Count
- run: wc -l notes.md
";

fn plain(headers: Vec<String>, rows: Vec<Vec<String>>) -> String {
    let lines = std::iter::once(headers).chain(rows);
    lines.map(|line| line.join(" | ") + "\n").collect()
}

struct Place {
    _dir: tempfile::TempDir,
    project: PathBuf,
    home: PathBuf,
}

impl Place {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        Self {
            project: root.join("project"),
            home: root.join("home"),
            _dir: dir,
        }
    }

    fn write(shelf: &std::path::Path, name: &str, text: &str) {
        fs::create_dir_all(shelf.join(name)).unwrap();
        fs::write(shelf.join(name).join("WORKFLOW.md"), text).unwrap();
    }

    fn host(&self, trusted: bool) -> HostContext {
        HostContext::new()
            .with_servo_home(&self.home)
            .with_project(&self.project, trusted)
    }

    async fn says(&self, trusted: bool, ask: Ask, json: bool) -> String {
        let answer = answer(&self.host(trusted), &ask, json, plain)
            .await
            .unwrap();
        let root = self.project.parent().unwrap().display().to_string();
        answer.text.replace(&root, "")
    }
}

fn filled() -> Place {
    let place = Place::new();
    let ours = place.project.join(".servo/workflows");
    Place::write(&ours, "review", REVIEW);
    Place::write(&ours, "odd", "---\nname: odd\n---\n");
    let theirs = place.home.join("workflows");
    Place::write(&theirs, "review", REVIEW);
    Place::write(
        &theirs,
        "mine",
        &REVIEW.replace("name: review", "name: mine"),
    );
    place
}

#[tokio::test]
async fn a_list_says_what_is_there_and_what_is_left_out() {
    let place = filled();
    let text = place.says(true, Ask::List, false).await;
    assert!(
        text.starts_with(
            "NAME | SCOPE | INPUTS | PATH\n\
             mine | user | files, [goal] | /home/workflows/mine\n\
             review | project | files, [goal] | /project/.servo/workflows/review\n\n\
             shadowed (a project workflow has the name):\n\
             - review /home/workflows/review\n\n\
             broken (servo workflow check <name> says everything):\n- odd: "
        ),
        "{text}"
    );
    let json: Json = serde_json::from_str(&place.says(true, Ask::List, true).await).unwrap();
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["workflows"][1]["inputs"][1]["optional"], true);
    assert_eq!(json["shadowed"][0]["scope"], "user");
    assert_eq!(json["broken"][0]["name"], "odd");

    let text = place.says(false, Ask::List, false).await;
    assert!(
        text.contains("not read: 2 workflow(s) of this project"),
        "{text}"
    );
    assert!(!text.contains("shadowed"), "{text}");
    assert_eq!(workflows(&place.host(false)).len(), 2);
}

#[tokio::test]
async fn nothing_is_said_to_be_nothing() {
    let place = Place::new();
    assert_eq!(
        place.says(true, Ask::List, false).await,
        "no workflows found\n"
    );
}

#[tokio::test]
async fn one_is_shown_with_its_steps() {
    let place = filled();
    let text = place.says(true, Ask::Show("review".into()), false).await;
    assert_eq!(
        text,
        "\
review: Review a change
/project/.servo/workflows/review

Inputs:
  files  list  required  The files to read
  goal   text  optional  What it is for

Steps:
  Look: for each file in files
  Count: runs wc -l notes.md

Limits: $2.00, 1h
"
    );
    let json = place.says(true, Ask::Show("review".into()), true).await;
    let json: Json = serde_json::from_str(&json).unwrap();
    assert_eq!(json["limits"]["cost_usd"], 2.0);
    assert_eq!(json["limits"]["time_s"], 3600);
    assert_eq!(json["steps"][1]["kind"], "command");

    for name in ["none", "odd"] {
        let ask = Ask::Show(name.into());
        assert!(answer(&place.host(true), &ask, false, plain).await.is_err());
    }
}

#[tokio::test]
async fn a_check_says_everything_that_is_wrong() {
    let place = filled();
    let host = place.host(true);
    let right = answer(&host, &Ask::Check("review".into()), false, plain).await;
    assert_eq!(right.unwrap().text, "review is right.\n");

    // Any folder can be named by its path.
    let drafts = place.home.join("drafts");
    let text = REVIEW.replace("{{file}}", "{{fil}}\u{1b}[31m");
    Place::write(&drafts, "review", &text);
    let folder = drafts.join("review").display().to_string();
    let wrong = answer(&host, &Ask::Check(folder.clone()), false, plain)
        .await
        .unwrap();
    assert!(!wrong.is_right);
    assert!(
        wrong.text.starts_with("review/WORKFLOW.md:"),
        "{}",
        wrong.text
    );
    assert!(!wrong.text.contains('\u{1b}'));
    let json = answer(&host, &Ask::Check(folder), true, plain)
        .await
        .unwrap();
    let json: Json = serde_json::from_str(&json.text).unwrap();
    assert_eq!(json["problems"][0]["step"], "Look");

    let none = Ask::Check(drafts.display().to_string());
    let none = answer(&host, &none, false, plain).await.unwrap_err();
    assert!(
        none.message().contains("has no WORKFLOW.md"),
        "{}",
        none.message()
    );
}
