use super::*;

const HOME: &str = "/nowhere/me";

fn told(operation: &str, target: &str, output: &str) -> Vec<String> {
    let denials = [Denial::new(operation, target)];
    worth_a_word(&denials, output, Some(Path::new(HOME)))
        .into_iter()
        .map(|denial| denial.target)
        .collect()
}

#[test]
fn a_login_is_named_from_the_home_when_something_failed() {
    let login = "/nowhere/me/.config/gh/hosts.yml";
    let failed = "open hosts.yml: operation not permitted";
    assert_eq!(
        told("file-read-data", login, failed),
        ["~/.config/gh/hosts.yml"]
    );
    assert!(told("file-read-data", login, "all is well").is_empty());

    let keychain = "/nowhere/me/Library/Keychains/login.keychain-db";
    assert_eq!(told("file-read-data", keychain, failed).len(), 1);
}

#[test]
fn a_key_counts_only_when_no_agent_signed_for_it() {
    let key = "/nowhere/me/.ssh/id_ed25519";
    let warning = "no such identity: id_ed25519: Operation not permitted\n";
    assert!(told("file-read-data", key, warning).is_empty());
    for failed in [
        "git@github.com: Permission denied (publickey).",
        "fatal: failed to write commit object",
    ] {
        let output = format!("{warning}{failed}");
        assert_eq!(told("file-read-data", key, &output), ["~/.ssh/id_ed25519"]);
    }
}

#[test]
fn what_a_program_goes_on_without_is_not_named() {
    let failed = "Operation not permitted";
    for (operation, target) in [
        ("file-read-data", "/nowhere/me/.zsh_history"),
        ("file-read-data", "/nowhere/me/.zsh_sessions/a"),
        ("file-read-data", "/nowhere/me/Library/Safari/History.db"),
        ("file-write-create", "/opt/out/a"),
        ("file-read-data", "/work/.git/config"),
        ("network-outbound", "example.com:443"),
        ("network-bind", "*:3000"),
    ] {
        assert!(told(operation, target, failed).is_empty(), "{target}");
    }
}

#[test]
fn the_config_of_the_repository_and_a_socket_are_named() {
    let failed = "could not write config file .git/config: Operation not permitted";
    for (operation, target) in [
        ("file-write-create", "/work/.git/config.lock"),
        ("file-write-unlink", "/work/.git/config"),
        ("network-outbound", "/private/tmp/agent.sock"),
    ] {
        assert_eq!(told(operation, target, failed), [target]);
    }
    // Without a home too.
    let denials = [Denial::new("file-write-data", "/work/.git/config")];
    assert_eq!(worth_a_word(&denials, failed, None), denials);
}
