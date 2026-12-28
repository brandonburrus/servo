use super::*;
use crate::testing::write_program;

fn writer(folder: &Path, script: &str) -> Writer {
    let gh = folder.join("gh");
    write_program(&gh, script);
    Writer {
        gh,
        folder: folder.to_owned(),
        repository: GitHubRepository::new("github.com", "you", "shop").expect("a repository"),
    }
}

#[tokio::test]
async fn each_answer_to_a_merge_is_told_apart() {
    let folder = tempfile::tempdir().expect("a folder");
    let refused = |says: &str| Ok(Merging::Refused(says.to_owned()));
    for (answer, means) in [
        (
            r#"{"status":"merged","details":{"sha":"abc"}}"#,
            Ok(Merging::Merged("abc".to_owned())),
        ),
        (r#"{"status":"enqueued"}"#, Ok(Merging::Queued)),
        (
            r#"{"status":"failed","details":{"message":"No\nway"}}"#,
            refused("No way"),
        ),
        (
            r#"{"status":"pending","details":{"uuid":"a-1"}}"#,
            Ok(Merging::Pending("a-1".to_owned())),
        ),
        (r#"{"status":"pending"}"#, Err(unreadable())),
        ("what", Err(unreadable())),
    ] {
        let writer = writer(folder.path(), &format!("echo '{answer}'"));
        assert_eq!(writer.merge(312, "abc", "squash").await, means, "{answer}");
    }
}

#[tokio::test]
async fn an_old_server_merges_while_it_is_asked() {
    let folder = tempfile::tempdir().expect("a folder");
    let script = "case \"$*\" in *merge-async*) echo 'gh: Not Found (HTTP 404)' >&2; exit 1;; \
                  esac; echo '{\"sha\":\"abc\"}'";
    let merged = writer(folder.path(), script)
        .merge(312, "abc", "squash")
        .await;
    assert_eq!(merged, Ok(Merging::Merged("abc".to_owned())));
}

#[tokio::test]
async fn a_refusal_has_githubs_reason() {
    let folder = tempfile::tempdir().expect("a folder");
    for (script, status, says) in [
        (
            "echo '{\"message\":\"Validation Failed\",\"errors\":[{\"message\":\"No commits\"}]}'; \
             echo 'gh: Validation Failed (HTTP 422)' >&2; exit 1",
            Some(422),
            "Validation Failed: No commits",
        ),
        (
            "echo 'gh: Bad (HTTP 401)' >&2; exit 1",
            Some(401),
            "gh is not signed in",
        ),
        ("exit 4", None, "gh is not signed in"),
        ("echo 'gh: no route' >&2; exit 1", None, "no route"),
        ("exit 1", None, "GitHub refused it"),
    ] {
        let refused = writer(folder.path(), script).resolve("T_1").await;
        let refusal = refused.expect_err("refused");
        assert_eq!((refusal.status, refusal.says.as_str()), (status, says));
    }
    let mut gone = writer(folder.path(), "exit 0");
    gone.gh = folder.path().join("none");
    let refusal = gone.comment(1, "Hi").await.expect_err("refused");
    assert_eq!(refusal.says, "gh is not installed");
}

#[tokio::test]
async fn a_name_from_github_is_no_path() {
    let folder = tempfile::tempdir().expect("a folder");
    let writer = writer(folder.path(), "echo '{\"status\":\"merged\"}'");
    for name in ["", "../../x", "a/b", "a?b"] {
        assert!(writer.merged(312, name).await.is_err(), "{name}");
    }
}

#[test]
fn nothing_that_is_posted_starts_something() {
    for (text, harmless_) in [
        ("@bors r+", "@\u{200b}bors r+"),
        (
            "a&#64;b &#x40;c &commat;d &amp;",
            "a&#64;\u{200b}b &#x40;\u{200b}c &commat;\u{200b}d &amp;",
        ),
        ("Hi\n/deploy", "Hi\n\u{200b}/deploy"),
        ("> - /deploy", "> - \u{200b}/deploy"),
        ("see a/b & c", "see a/b & c"),
    ] {
        assert_eq!(harmless(text), harmless_);
    }
}

#[test]
fn a_program_is_found_by_its_whole_path() {
    assert!(program("sh").expect("there is one").is_absolute());
    assert_eq!(program("no-such-program"), None);
}
