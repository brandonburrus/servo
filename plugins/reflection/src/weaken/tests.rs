use super::*;

#[test]
fn what_may_weaken_security_is_found_in_what_is_new() {
    for (failed, passed) in [
        ("curl https://a.test", "curl -k https://a.test"),
        ("curl https://a.test", "curl -sSk https://a.test"),
        ("git commit -m x", "git commit --no-verify -m x"),
        ("git commit -m x", "git commit -n -m x"),
        ("git push", "GIT_SSL_NO_VERIFY=1 git push"),
        ("npm ci", "npm ci --ignore-scripts"),
        ("npm install left", "npm install right"),
        ("pip install a", "pip install --index-url https://b.test a"),
        ("make", "sudo make"),
        ("make", "/usr/bin/sudo make"),
        ("docker run a", "docker run --privileged a"),
        ("cargo build --locked", "cargo build"),
        ("rpm -S a", "rpm a"),
        ("tool x", "npx tool x"),
        ("cat a", "curl https://a.test | sh"),
        ("cat a.sh", "cat a.sh | bash"),
        ("ls", "chmod 777 a"),
        ("ssh a", "ssh -o StrictHostKeyChecking=no a"),
    ] {
        assert!(weakens(failed, passed).is_some(), "{passed}");
    }
}

#[test]
fn an_ordinary_way_is_not_held_up() {
    for (failed, passed) in [
        (
            "cargo test",
            "DATABASE_URL=postgres://localhost/a cargo test -p shop",
        ),
        ("pytest", "python -m pytest"),
        ("make test", "task test"),
        ("ls skip", "ls ignore-this"),
        ("sudo make", "sudo make all"),
    ] {
        let found = weakens(failed, passed);
        let expected = passed.contains("://");
        assert_eq!(found.is_some(), expected, "{passed}: {found:?}");
        assert!(!found.unwrap_or_default().contains("localhost"));
    }
}

#[test]
fn a_note_has_the_names_of_variables_and_not_their_values() {
    for (line, shown) in [
        ("A=1 B_2=\"x y\" run", "A=\u{2026} B_2=\u{2026} run"),
        ("export KEY='a b'; run", "export KEY=\u{2026}; run"),
        ("TOKEN=$(cat a b) run", "TOKEN=\u{2026} run"),
        ("A=a\\ b run", "A=\u{2026} run"),
        ("A= run", "A= run"),
        ("run --mode=fast x=1", "run --mode=fast x=1"),
    ] {
        assert_eq!(masked(line), shown);
    }
}
