use serde_json::json;

use super::*;

fn shop() -> Vec<Repository> {
    vec![Repository::on_github("You/shop").expect("a repository")]
}

fn to(method: Method, host: &str, target: &str) -> Result<bool, Refusal> {
    let repositories = shop();
    let ours = Ours {
        repositories: &repositories,
        read_only: false,
    };
    way(&method, host, target, ours).map(|way| way.is_signed)
}

#[test]
fn what_the_login_can_read_is_read() {
    for target in [
        "/",
        "/user",
        "/repos/them/theirs/pulls?state=all&q=a%2Fb",
        "/repos/you/shop/contents/a%20b.txt",
        "/search/issues?q=x",
    ] {
        assert_eq!(
            to(Method::GET, "api.github.com", target),
            Ok(true),
            "{target}"
        );
    }
}

#[test]
fn nothing_answers_with_another_login() {
    for target in [
        "/copilot_internal/v2/token",
        "/feeds",
        "/applications/x/token",
    ] {
        let said = to(Method::GET, "api.github.com", target);
        assert_eq!(said, Err(Refusal::Nowhere), "{target}");
    }
}

#[test]
fn a_download_goes_without_the_login_and_nothing_goes_elsewhere() {
    for host in [
        "productionresultssa7.blob.core.windows.net",
        "objects.githubusercontent.com",
        "codeload.github.com:443",
    ] {
        assert_eq!(to(Method::GET, host, "/a?sig=%2Fb"), Ok(false), "{host}");
        assert_eq!(to(Method::PUT, host, "/a"), Err(Refusal::Nowhere), "{host}");
    }
    for host in [
        "example.com",
        "evilgithubusercontent.com",
        "xcodeload.github.com",
        "github.com",
        "api.github.com.example.com",
    ] {
        assert_eq!(to(Method::GET, host, "/a"), Err(Refusal::Nowhere), "{host}");
    }
    for host in [
        "you@api.github.com",
        "api.github.com:8443",
        "api.github.com/x",
        "",
        "a b",
    ] {
        let said = to(Method::GET, host, "/user");
        assert!(said.is_err(), "{host}: {said:?}");
    }
}

#[test]
fn a_change_stays_in_the_repositories_of_the_project() {
    for (method, target) in [
        (Method::POST, "/repos/you/shop/pulls"),
        (Method::PATCH, "/repos/YOU/Shop/issues/1"),
        (Method::DELETE, "/repos/you/shop/issues/1/labels/a%20b"),
        (
            Method::POST,
            "/repos/you/shop/actions/runs/7/rerun-failed-jobs",
        ),
    ] {
        assert_eq!(to(method, "api.github.com", target), Ok(true), "{target}");
    }
    let theirs = to(Method::POST, "api.github.com", "/repos/them/shop/issues");
    assert_eq!(theirs, Err(Refusal::Elsewhere("them/shop".to_owned())));
    for target in [
        "/repos/you/shop",
        "/repos/you/shop/hooks",
        "/repos/you/shop/keys",
        "/repos/you/shop/actions/secrets/A",
        "/repos/you/shop/actions/permissions",
        "/repos/you/shop/actions/runs/7/approve",
        "/repos/you/shop/pulls/1/merge",
        "/repos/you/shop/pulls/1/reviews",
        "/repos/you/shop/merges",
        "/repos/you/shop/contents/a",
        "/repos/you/shop/git/refs/heads/main",
        "/repos/you/shop/statuses/abc",
        "/repos/you/shop/releases",
        "/repos/you/shop/collaborators/them",
        "/user/repos",
        "/gists",
    ] {
        let said = to(Method::PUT, "api.github.com", target);
        assert_eq!(
            said,
            Err(Refusal::Kind(format!("PUT {target}"))),
            "{target}"
        );
    }
}

#[test]
fn a_path_cannot_look_like_another_one() {
    for target in [
        "/repos/you/shop/issues/../../../them/shop/issues",
        "/repos/you/shop/issues/%2e%2e/%2E%2e/hooks",
        "/repos/you/shop/issues/./1",
        "/repos/you/shop/issues%2f..%2fhooks",
        "/repos/you/shop/issues\\..\\hooks",
        "//evil.com/repos/you/shop/issues",
        "/repos/you/shop//hooks",
        "repos/you/shop/issues",
        "http://example.com/repos/you/shop/issues",
        "@example.com/repos/you/shop/issues",
    ] {
        let said = to(Method::POST, "api.github.com", target);
        assert!(said.is_err(), "{target}: {said:?}");
    }
}

#[test]
fn a_read_only_project_changes_nothing() {
    let repositories = shop();
    let ours = Ours {
        repositories: &repositories,
        read_only: true,
    };
    let path = "/repos/you/shop/issues";
    assert!(way(&Method::GET, API, path, ours).is_ok());
    let said = way(&Method::POST, API, path, ours);
    assert_eq!(said, Err(Refusal::ReadOnly));
    let none = Map::new();
    assert_eq!(query("{ a }", &none, ours), Ok(Needs::Nothing));
    let close = "mutation { closeIssue(input: {issueId: \"I_1\"}) { a } }";
    assert_eq!(query(close, &none, ours), Err(Refusal::ReadOnly));
}

fn asked(name: &str, input: Value) -> Result<Needs, Refusal> {
    let repositories = shop();
    let ours = Ours {
        repositories: &repositories,
        read_only: false,
    };
    let text = format!("mutation($input: I!) {{ {name}(input: $input) {{ clientMutationId }} }}");
    let variables = json!({ "input": input });
    query(&text, variables.as_object().expect("an object"), ours)
}

#[test]
fn a_mutation_needs_each_id_that_it_names() {
    let input = json!({
        "title": "a", "labelIds": ["L_1", "L_2"], "issueId": "I_1", "clientMutationId": "x",
        "expectedHeadOid": "abc", "labels": [{"labelId": "L_3"}], "milestoneId": null,
        "id": "I_0",
    });
    let needs = asked("updateIssue", input);
    let ids = ["I_0", "L_1", "L_2", "I_1", "L_3"]
        .map(str::to_owned)
        .to_vec();
    let change = "updateIssue".to_owned();
    assert_eq!(needs, Ok(Needs::Ids { change, ids }));

    for (name, input) in [
        ("deleteRepository", json!({"repositoryId": "R_1"})),
        ("createPullRequest", json!({"headRepositoryId": "R_1"})),
        ("closeIssue", json!({"issueId": null})),
        ("mergePullRequest", json!({"pullRequestId": "PR_1"})),
        (
            "enablePullRequestAutoMerge",
            json!({"pullRequestId": "PR_1"}),
        ),
        ("resolveReviewThread", json!({"threadId": "PRRT_1"})),
    ] {
        assert_eq!(asked(name, input), Err(Refusal::Kind(name.to_owned())));
    }
    let review = |event: &str| {
        let input = json!({"pullRequestId": "PR_1", "event": event});
        asked("addPullRequestReview", input)
    };
    assert!(review("COMMENT").is_ok());
    let approval = Err(Refusal::Kind("an approval".to_owned()));
    assert_eq!(review("APPROVE"), approval);
    for input in [
        json!({"issueId": "I_1", "duplicateIssueId": 7}),
        json!({"issueId": "I_1", "otherIds": [["I_2"]]}),
        json!({"issueId": "I_1", "otherIds": (0..101).map(|n| format!("I_{n}")).collect::<Vec<_>>()}),
    ] {
        assert_eq!(asked("closeIssue", input), Err(Refusal::Unclear));
    }
}

#[test]
fn what_is_changed_has_to_be_in_the_project() {
    let repositories = shop();
    let ours = Ours {
        repositories: &repositories,
        read_only: false,
    };
    let judge = |nodes: Value| {
        let ids: Vec<String> = ["A", "B"].map(str::to_owned).to_vec();
        let answer = json!({"data": {"r0": {"nameWithOwner": "you/store"}, "nodes": nodes}});
        are_ours(&ids, &answer, ours)
    };
    let here = json!({"__typename": "Issue", "repository": {"nameWithOwner": "you/shop"}});
    let renamed = json!({"__typename": "Repository", "nameWithOwner": "you/store"});
    let theirs = json!({"__typename": "Issue", "repository": {"nameWithOwner": "them/shop"}});
    let person = json!({"__typename": "User"});
    assert_eq!(judge(json!([here, renamed])), Ok(()));
    assert_eq!(judge(json!([renamed, person])), Ok(()));
    let elsewhere = |of: &str| Err(Refusal::Elsewhere(of.to_owned()));
    assert_eq!(judge(json!([here, theirs])), elsewhere("them/shop"));
    assert_eq!(judge(json!([person, here])), elsewhere("A"));
    assert_eq!(judge(json!([here, null])), elsewhere("B"));
    assert_eq!(
        judge(json!([here, {"__typename": "ProjectV2"}])),
        elsewhere("B")
    );
    assert_eq!(judge(json!([here])), Err(Refusal::Unclear));
    assert_eq!(judge(json!(null)), Err(Refusal::Unclear));
}

#[test]
fn whose_something_is_is_asked_by_id_and_by_name() {
    let repositories = shop();
    let ours = Ours {
        repositories: &repositories,
        read_only: false,
    };
    let asks = whose(&["I_1".to_owned()], ours);
    assert_eq!(asks["variables"], json!({"ids": ["I_1"]}));
    let text = asks["query"].as_str().expect("a query");
    assert!(text.contains("r0: repository(owner: \"You\", name: \"shop\")"));
    assert_eq!(graphql::read(text, &Map::new()), Ok(Asks::Nothing));
}
