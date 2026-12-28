use super::*;
use crate::gh::tests::scripted;

fn reader(folder: &Path, named: &str, script: &str) -> Reader {
    let finder = Finder::new(folder, Repository::on_github(named));
    Reader::new(Arc::new(finder), scripted(folder, script), folder)
}

#[tokio::test]
async fn it_asks_about_the_repository_of_the_project_only() {
    let folder = tempfile::tempdir().expect("a folder");
    let said = r#"printf '['; for word; do printf '"%s",' "$word"; done; printf '0]'"#;
    let reader = reader(folder.path(), "you/shop", said);
    let repository = reader.repository().await.expect("a repository");
    assert_eq!(repository.to_string(), "you/shop");
    let asked = reader.get("pulls?state=all", ".").await.expect("an answer");
    assert_eq!(asked[5], "repos/you/shop/pulls?state=all");
    let asked = reader.query("query { viewer }", Some(7)).await;
    let asked = asked.expect("an answer");
    assert_eq!(asked[1], "graphql");
    assert_eq!(asked[5], "query=query { viewer }");
    assert_eq!(asked[7], "owner=you");
    assert_eq!(asked[9], "name=shop");
    assert_eq!(asked[11], "number=7");
}

#[tokio::test]
async fn it_refuses_what_leaves_the_repository_or_changes_something() {
    let folder = tempfile::tempdir().expect("a folder");
    let reader = reader(folder.path(), "you/shop", "echo 1");
    for path in [
        "",
        "../other",
        "a/../../b",
        "a/%2E%2e/b",
        "a b",
        "/user",
        "a#b",
    ] {
        assert_eq!(
            reader.get(path, ".").await,
            Err(GitHubProblem::NoSuch),
            "{path}"
        );
    }
    for query in [
        "mutation { mergePullRequest }",
        "query { a } mutation { b }",
        "subscription { a }",
        "{ viewer }",
        "query { a(b: \"\"\"x\"\"\") } mutation { b }",
        "query { a(b: \"\\\") } mutation { b } query { a(b: \"\") }",
        "query { a # \"\n } mutation { b } # \"",
        "query { a(b: \"no end) }",
    ] {
        let asked = reader.query(query, None).await;
        assert_eq!(asked, Err(GitHubProblem::NoSuch), "{query}");
    }
}

#[test]
fn a_text_in_a_query_may_hold_any_word() {
    assert!(only_reads(
        r##"query { a(b: "mutation/#1 \" subscription") { c } }"##
    ));
}

#[tokio::test]
async fn an_answer_that_cannot_be_read_says_so() {
    let folder = tempfile::tempdir().expect("a folder");
    let reader = reader(folder.path(), "you/shop", "echo not json");
    assert_eq!(
        reader.get("pulls", ".").await,
        Err(GitHubProblem::Unreadable)
    );
}

#[tokio::test]
async fn of_a_log_only_the_end_is_kept() {
    let folder = tempfile::tempdir().expect("a folder");
    let script = "i=0; while [ $i -lt 60000 ]; do echo 1234567; i=$((i+1)); done; echo the end";
    let reader = reader(folder.path(), "you/shop", script);
    let log = reader.job_log(5, 16).await.expect("a log");
    assert_eq!(log, "567\n1234567\nthe end\n"[4..].to_owned());
}

#[tokio::test]
async fn without_a_repository_there_is_nothing_to_ask() {
    let folder = tempfile::tempdir().expect("a folder");
    let finder = Arc::new(Finder::new(folder.path(), None));
    let reader = Reader::new(finder, scripted(folder.path(), "echo 1"), folder.path());
    assert_eq!(reader.repository().await, None);
    assert_eq!(reader.get("pulls", ".").await, Err(GitHubProblem::NoSuch));
}
