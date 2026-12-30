use super::*;
use crate::gh::tests::scripted;
use std::path::PathBuf;

/// Answers as GitHub does through `gh` with its filters: a list for each state, and issue 123,
/// pull request 45, and issue 7, which says nothing. Each request is a line of `asked`.
const GITHUB_SCRIPT: &str = r#"
echo "$*" >> asked
case "$6" in
  *state=open*) echo '[{"number":123,"title":"Crash on\u202e startup","state":"open"},{"number":45,"title":"Add retry","state":"open","draft":true,"pull_request":{"merged_at":null}}]' ;;
  *state=closed*) echo '[{"number":12,"title":"Old crash","state":"closed","state_reason":null},{"number":4,"title":"Old change","state":"closed","pull_request":{"merged_at":"2026-01-05T10:00:00Z"}}]' ;;
  */issues/123) echo '{"number":123,"state":"open","title":"Crash on startup","html_url":"https://github.com/acme/api/issues/123","body":"It exits."}' ;;
  */issues/45) echo '{"number":45,"state":"open","title":"Add retry","html_url":"javascript:x","body":null,"pull_request":{"merged_at":null}}' ;;
  */issues/7) echo '{"number":7,"state":"closed","state_reason":"not_planned","title":"Odd","html_url":"https://github.com/acme/api/issues/7","body":" "}' ;;
  */issues/99) echo '{"number":99,"title":"Long ago","state":"closed","pull_request":{"merged_at":null}}' ;;
  */issues/8) echo 'not what was asked for' ;;
  *) echo 'gh: Not Found (HTTP 404)' >&2; exit 1 ;;
esac"#;

struct Desk {
    folder: tempfile::TempDir,
}

impl Desk {
    fn new() -> Self {
        Self {
            folder: tempfile::tempdir().expect("a folder"),
        }
    }

    fn path(&self) -> &Path {
        self.folder.path()
    }

    fn references(&self, script: &str, include_body: bool) -> References {
        let named = Repository::on_github("acme/api");
        let finder = Arc::new(Finder::new(self.path(), named));
        References::new(
            finder,
            scripted(self.path(), script).into(),
            self.path(),
            include_body,
        )
    }

    /// One whose repository is that of the remote `url`.
    fn of_remote(&self, url: &str, script: &str) -> References {
        for args in [&["init", "-q"][..], &["remote", "add", "origin", url]] {
            let done = std::process::Command::new("git")
                .arg("-C")
                .arg(self.path())
                .args(args)
                .output();
            assert!(done.expect("git runs").status.success());
        }
        let finder = Arc::new(Finder::new(self.path(), None));
        References::new(
            finder,
            scripted(self.path(), script).into(),
            self.path(),
            true,
        )
    }

    fn asked(&self) -> Vec<String> {
        let asked = std::fs::read_to_string(self.asked_in()).unwrap_or_default();
        asked.lines().map(str::to_owned).collect()
    }

    fn asked_in(&self) -> PathBuf {
        self.path().join("asked")
    }
}

/// What it offers once it has read what there is.
async fn read(references: &References, typed: &str) -> Completions {
    for _ in 0..2_000 {
        let offered = references.complete(typed).await;
        if !offered.reading {
            return offered;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("it is still reading");
}

fn labels(offered: &Completions) -> Vec<String> {
    let rows = offered.rows.iter();
    rows.map(|row| {
        format!(
            "{} | {}",
            row.label.as_deref().unwrap_or_default(),
            row.detail
        )
    })
    .collect()
}

/// Two requests are the whole list, for every key that is typed after.
#[tokio::test]
async fn the_issues_are_listed_open_ones_first_and_read_once() {
    let desk = Desk::new();
    let references = desk.references(GITHUB_SCRIPT, true);
    let first = references.complete("").await;
    assert!(first.reading && first.rows.is_empty() && !first.absent);
    let all = read(&references, "").await;
    assert_eq!(
        labels(&all),
        [
            "#123: Crash on startup | issue",
            "#45: Add retry | draft PR",
            "#12: Old crash | closed issue",
            "#4: Old change | merged PR",
        ]
    );
    let some = read(&references, "12").await;
    let names: Vec<&str> = some.rows.iter().map(|row| row.value.as_str()).collect();
    assert_eq!(names, ["123", "12"]);
    let mut asked = desk.asked();
    asked.sort();
    assert_eq!(asked.len(), 2, "{asked:?}");
    let path = "api --method GET --hostname github.com repos/acme/api/issues?state=";
    for (asked, state) in asked.iter().zip(["closed", "open"]) {
        let whole = format!("{path}{state}&sort=updated&direction=desc&per_page=100");
        assert_eq!(*asked, whole);
    }
}

/// A number that is not in the list is looked up by itself once it stands for a moment, and
/// remembered. The first digits of a longer one are not asked about.
#[tokio::test]
async fn a_number_beside_the_list_is_looked_up() {
    let desk = Desk::new();
    let references = desk.references(GITHUB_SCRIPT, true);
    read(&references, "").await;
    assert!(references.complete("9").await.reading);
    let found = read(&references, "99").await;
    assert_eq!(labels(&found), ["#99: Long ago | closed PR"]);
    assert_eq!(found.rows[0].state, Some(GithubState::Closed));
    let missing = read(&references, "404").await;
    assert_eq!(missing, Completions::default());
    read(&references, "99").await;
    read(&references, "404").await;
    let asked = desk.asked();
    assert_eq!(asked.len(), 4, "{asked:?}");
}

#[test]
fn each_state_is_told_from_what_github_says() {
    let stands = |said: &str, pull_request: bool| {
        let pull = if pull_request {
            ""
        } else {
            r#""pull_request":null,"#
        };
        let whole = format!(r#"{{"number":1,"title":"t",{pull}{said}}}"#);
        let listed: Listed = serde_json::from_str(&whole).expect("an issue");
        listed.stands()
    };
    let closed = r#""state":"closed","state_reason":"#;
    for (said, pull_request, state) in [
        (r#""state":"open""#.to_owned(), false, GithubState::Open),
        (
            r#""state":"open","draft":false,"pull_request":{"merged_at":null}"#.to_owned(),
            true,
            GithubState::Open,
        ),
        (
            r#""state":"open","draft":true,"pull_request":{"merged_at":null}"#.to_owned(),
            true,
            GithubState::Draft,
        ),
        (
            r#""state":"closed","pull_request":{"merged_at":"2026-01-05T10:00:00Z"}"#.to_owned(),
            true,
            GithubState::Merged,
        ),
        (
            r#""state":"closed","pull_request":{"merged_at":null}"#.to_owned(),
            true,
            GithubState::Closed,
        ),
        (format!("{closed}null"), false, GithubState::Completed),
        (
            format!(r#"{closed}"completed""#),
            false,
            GithubState::Completed,
        ),
        (
            format!(r#"{closed}"not_planned""#),
            false,
            GithubState::NotPlanned,
        ),
        (
            format!(r#"{closed}"duplicate""#),
            false,
            GithubState::NotPlanned,
        ),
    ] {
        assert_eq!(stands(&said, pull_request), state, "{said}");
    }
}

/// A list that is old is read again, and one that failed is after a while, with the reason
/// in between.
#[tokio::test]
async fn a_list_is_read_again_when_it_is_old() {
    let desk = Desk::new();
    let references = desk.references("echo x >> asked; exit 4", true);
    let failed = read(&references, "").await;
    assert_eq!(
        failed.problem.as_deref(),
        Some("not signed in to GitHub: run /github")
    );
    assert!(!failed.absent);
    let count = desk.asked().len();
    assert!(read(&references, "1").await.problem.is_some());
    assert_eq!(desk.asked().len(), count, "not with every key");

    let ago = |time: Duration| Instant::now().checked_sub(time).expect("the clock runs");
    scripted(desk.path(), GITHUB_SCRIPT);
    *references.asks.list() = List::Failed(ago(FAILED), Problem::Unreachable);
    assert_eq!(read(&references, "").await.rows.len(), 4);
    *references.asks.list() = List::Known(ago(FRESH), Vec::new());
    assert_eq!(read(&references, "").await.rows.len(), 4);
}

fn attributes(reference: &Reference) -> Vec<(&str, &str)> {
    let attributes = reference.attributes.iter();
    attributes
        .map(|(name, value)| (name.as_ref(), value.as_ref()))
        .collect()
}

async fn resolved(references: &References, name: &str) -> Reference {
    let resolved = references.resolve(name).await.expect("it is read");
    resolved.expect("it is a reference")
}

#[tokio::test]
async fn a_number_is_read_as_its_issue_or_pull_request() {
    let desk = Desk::new();
    let references = desk.references(GITHUB_SCRIPT, true);
    let issue = resolved(&references, "123").await;
    assert_eq!(issue.tag, "github-reference");
    assert_eq!(
        attributes(&issue),
        [
            ("kind", "issue"),
            ("number", "123"),
            ("state", "open"),
            ("url", "https://github.com/acme/api/issues/123"),
            ("title", "Crash on startup"),
        ]
    );
    assert_eq!(issue.body.as_deref(), Some("It exits."));
    let manual = issue.manual.as_deref().expect("whose words it has");
    assert!(manual.contains("quoted from GitHub"), "{manual}");
    let pull = resolved(&references, "45").await;
    let said = [
        ("kind", "pull_request"),
        ("number", "45"),
        ("state", "open"),
        ("title", "Add retry"),
    ];
    assert_eq!(
        attributes(&pull),
        said,
        "an address that is none is left out"
    );
    assert_eq!(pull.body, None);
    assert_eq!(
        resolved(&references, "7").await.body,
        None,
        "it says nothing"
    );
    let refused = async |name: &str| {
        let refused = references.resolve(name).await.expect_err("it is not there");
        refused.to_string()
    };
    let missing = refused("404").await;
    assert!(
        missing.contains("no such issue or PR, or no access"),
        "{missing}"
    );
    assert!(
        refused("8")
            .await
            .contains("GitHub's answer couldn't be read")
    );
    assert_eq!(references.resolve("0").await.expect("no question"), None);
}

#[tokio::test]
async fn a_body_that_is_not_wanted_is_left_out() {
    let desk = Desk::new();
    let references = desk.references(GITHUB_SCRIPT, false);
    let issue = resolved(&references, "123").await;
    assert_eq!(issue.body, None);
    assert_eq!(attributes(&issue).len(), 5);
}

/// Four are asked at a time.
#[tokio::test]
async fn only_a_few_are_read_at_once() {
    let desk = Desk::new();
    let script = r#"mkdir -p now; : > "now/$$"; ls now | wc -l >> most; sleep 0.2; rm "now/$$"
echo '{"number":1,"state":"open","title":"t","html_url":"https://github.com/a","body":null}'"#;
    let references = desk.references(script, true);
    let ask = |number: &'static str| references.resolve(number);
    let read = tokio::join!(
        ask("1"),
        ask("2"),
        ask("3"),
        ask("4"),
        ask("5"),
        ask("6"),
        ask("7")
    );
    assert!(read.0.is_ok() && read.6.is_ok());
    let most = std::fs::read_to_string(desk.path().join("most")).expect("counts");
    let most = most
        .lines()
        .map(|line| line.trim().parse::<usize>().expect("a count"));
    assert!(most.max().expect("one") <= AT_ONCE);
}

/// On a host that `gh` has no login for, a number is only a word: nothing is listed, read,
/// or said. It is asked about once.
#[tokio::test]
async fn a_host_that_is_not_githubs_has_no_issues() {
    let desk = Desk::new();
    let remote = "git@git.example.test:acme/api.git";
    let references = desk.of_remote(remote, "echo x >> asked; echo 0");
    assert!(references.holds("1", false), "nobody looked yet");
    assert!(read(&references, "").await.absent);
    assert_eq!(references.resolve("1").await.expect("no question"), None);
    assert!(read(&references, "1").await.absent);
    assert_eq!(desk.asked().len(), 1);

    let desk = Desk::new();
    let known = format!("if [ \"$1\" = auth ]; then echo 1; exit; fi; {GITHUB_SCRIPT}");
    let references = desk.of_remote(remote, &known);
    assert_eq!(read(&references, "").await.rows.len(), 4);
    let asked = desk.asked();
    assert!(
        asked[0].contains("--hostname git.example.test"),
        "{asked:?}"
    );
}

/// Without a repository nothing is run at all.
#[tokio::test]
async fn a_folder_without_a_repository_has_no_issues() {
    let desk = Desk::new();
    let references = desk.of_remote("/somewhere/else", GITHUB_SCRIPT);
    assert!(references.complete("").await.absent);
    assert!(!references.holds("1", false));
    assert_eq!(references.resolve("1").await.expect("no question"), None);
    assert_eq!(desk.asked(), Vec::<String>::new());
}
