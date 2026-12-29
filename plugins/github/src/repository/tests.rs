use super::*;

fn repository(host: &str, owner: &str, name: &str) -> Repository {
    Repository {
        host: host.to_owned(),
        owner: owner.to_owned(),
        name: name.to_owned(),
    }
}

#[test]
fn a_remote_names_its_repository() {
    let api = repository("github.com", "acme", "api");
    for url in [
        "https://github.com/acme/api",
        "https://github.com/acme/api.git",
        "https://GitHub.com/acme/api.git",
        "ssh://git@github.com/acme/api.git",
        "git@github.com:acme/api.git",
        "git@github.com:acme/api",
    ] {
        assert_eq!(Repository::of_remote(url), Some(api.clone()), "{url}");
    }
    assert_eq!(
        Repository::of_remote("git@git.acme-corp.test:team/a.b_c-d.git"),
        Some(repository("git.acme-corp.test", "team", "a.b_c-d"))
    );
}

/// Whatever holds a login, has another path, or could put something else into a request
/// names none.
#[test]
fn any_other_address_names_none() {
    let long = format!("https://{}/acme/api", "a.".repeat(200) + "com");
    for url in [
        "",
        "https://user@github.com/acme/api",
        "https://user:token@github.com/acme/api",
        "https://github.com:8443/acme/api",
        "https://github.com/acme",
        "https://github.com/acme/",
        "https://github.com//api",
        "https://github.com/acme/api/",
        "https://github.com/acme/api/tree",
        "https://github.com/acme/..",
        "https://github.com/../api",
        "https://github.com/acme/api?x=1",
        "https://github.com/acme/%2e%2e",
        "https://-github.com/acme/api",
        "https://github.com./acme/api",
        "https://github..com/acme/api",
        "https:///acme/api",
        "http://github.com/acme/api",
        "git://github.com/acme/api",
        "ssh://someone@github.com/acme/api",
        "ssh://git@github.com:22/acme/api",
        "someone@github.com:acme/api",
        "git@github.com:/acme/api",
        "file:///home/acme/api",
        "/home/acme/api",
        "../api",
        &long,
    ] {
        assert_eq!(Repository::of_remote(url), None, "{url}");
    }
}

#[test]
fn a_configured_repository_is_an_owner_and_a_name() {
    assert_eq!(
        Repository::on_github("acme/api.v2"),
        Some(repository("github.com", "acme", "api.v2"))
    );
    for other in [
        "",
        "acme",
        "acme/",
        "/api",
        "acme/api/x",
        "a b/c",
        "./api",
        "https://github.com/acme/api",
    ] {
        assert_eq!(Repository::on_github(other), None, "{other}");
    }
}

pub(super) fn git(folder: &Path, args: &[&str]) {
    let done = std::process::Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .expect("git runs");
    assert!(done.status.success(), "{args:?}: {done:?}");
}

/// The remote that the branch follows comes before `origin`, and what the project's config
/// names before both.
#[tokio::test]
async fn the_branch_decides_which_remote_it_is() {
    let folder = tempfile::tempdir().expect("a folder");
    let found = async |named: Option<Repository>| {
        let finder = Finder::new(folder.path(), named);
        let found = finder.repository().await.cloned();
        assert_eq!(finder.has_none(), found.is_none());
        found
    };
    assert_eq!(found(None).await, None, "no repository of git");
    git(folder.path(), &["init", "-q", "-b", "main"]);
    assert_eq!(found(None).await, None, "no remote");
    let named = |url| ["remote", "add", "origin", url];
    git(folder.path(), &named("git@github.com:me/api.git"));
    let mine = Some(repository("github.com", "me", "api"));
    assert_eq!(found(None).await, mine);
    git(
        folder.path(),
        &["remote", "add", "upstream", "https://github.com/acme/api"],
    );
    assert_eq!(found(None).await, mine);
    git(folder.path(), &["config", "branch.main.remote", "upstream"]);
    assert_eq!(
        found(None).await,
        Some(repository("github.com", "acme", "api"))
    );
    git(folder.path(), &["config", "branch.main.remote", "."]);
    assert_eq!(found(None).await, mine, "one that follows a branch here");
    let named = Repository::on_github("other/one");
    assert_eq!(found(named.clone()).await, named);
}
