use super::*;

/// A GitHub that answers by the path that it is asked for.
struct Answering<A>(A);

fn writer(
    answers: impl Fn(&str) -> Result<Value, GitHubRefusal> + Send + Sync + 'static,
) -> Writer {
    Writer(Arc::new(Answering(answers)))
}

#[async_trait::async_trait]
impl<A> GitHubWriter for Answering<A>
where
    A: Fn(&str) -> Result<Value, GitHubRefusal> + Send + Sync + 'static,
{
    async fn send(&self, _: GitHubMethod, path: &str, _: Value) -> Result<Value, GitHubRefusal> {
        (self.0)(path)
    }

    async fn mutate(&self, _: &str, _: Value) -> Result<Value, GitHubRefusal> {
        (self.0)("graphql")
    }

    async fn password(&self) -> Result<servo_agent_plugin_sdk::SecretValue, GitHubProblem> {
        Err(GitHubProblem::NoSuch)
    }
}

#[tokio::test]
async fn each_answer_to_a_merge_is_told_apart() {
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
        ("null", Err(unreadable())),
    ] {
        let said: Value = serde_json::from_str(answer).expect("an answer");
        let writer = writer(move |_| Ok(said.clone()));
        assert_eq!(writer.merge(312, "abc", "squash").await, means, "{answer}");
    }
}

#[tokio::test]
async fn an_old_server_merges_while_it_is_asked() {
    let writer = writer(|path| match path.ends_with("merge-async") {
        true => Err(GitHubRefusal::new(GitHubProblem::NoSuch, Some(404), None)),
        false => Ok(json!({ "sha": "abc" })),
    });
    let merged = writer.merge(312, "abc", "squash").await;
    assert_eq!(merged, Ok(Merging::Merged("abc".to_owned())));
}

#[tokio::test]
async fn a_name_from_github_is_no_path() {
    let writer = writer(|_| Ok(json!({ "status": "merged" })));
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

/// Servo's sign-in as a GitHub that says no to everything in one way.
struct Refusing(GitHubRefusal);

#[async_trait::async_trait]
impl GitHubWriter for Refusing {
    async fn send(&self, _: GitHubMethod, _: &str, _: Value) -> Result<Value, GitHubRefusal> {
        Err(self.0.clone())
    }

    async fn mutate(&self, _: &str, _: Value) -> Result<Value, GitHubRefusal> {
        Err(self.0.clone())
    }

    async fn password(&self) -> Result<servo_agent_plugin_sdk::SecretValue, GitHubProblem> {
        Err(self.0.problem.clone())
    }
}

#[tokio::test]
async fn a_refusal_of_the_sign_in_has_githubs_reason_too() {
    let ended = GitHubProblem::NotSignedIn("github.com".to_owned());
    let stale = json!({ "message": "Base branch was modified" });
    let graph = json!({ "errors": [{ "message": "Not a thread" }] });
    for (problem, status, answer, says) in [
        (
            GitHubProblem::NoSuch,
            Some(409),
            Some(stale),
            "Base branch was modified",
        ),
        (
            GitHubProblem::NoSuch,
            Some(200),
            Some(graph),
            "Not a thread",
        ),
        (GitHubProblem::NoSuch, Some(422), None, "GitHub refused it"),
        (
            ended,
            Some(401),
            None,
            "not signed in to GitHub: run /github",
        ),
        (
            GitHubProblem::TimedOut,
            None,
            None,
            "GitHub didn't answer in time",
        ),
        (
            GitHubProblem::Unreachable,
            None,
            None,
            "couldn't reach GitHub",
        ),
    ] {
        let refusal = GitHubRefusal::new(problem, status, answer);
        let writer = Writer(Arc::new(Refusing(refusal)));
        for refused in [writer.resolve("T_1").await, writer.comment(312, "Hi").await] {
            let refusal = refused.expect_err("refused");
            assert_eq!((refusal.status, refusal.says.as_str()), (status, says));
        }
    }
}
