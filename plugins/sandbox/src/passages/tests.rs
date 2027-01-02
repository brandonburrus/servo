use super::*;
use servo_agent_plugin_sdk::NetworkPolicy;

fn open() -> NetworkPolicy {
    NetworkPolicy::default().with_mode(NetworkMode::Open)
}

fn sockets(context: &ExecutorContext, writable: &[PathBuf], closed: &[PathBuf]) -> Vec<PathBuf> {
    let passages = Passages::new(context, writable, closed);
    passages.sockets().map(Path::to_path_buf).collect()
}

/// A home with a config of `ssh`, and a context for it.
fn home(config: &str) -> (tempfile::TempDir, PathBuf, ExecutorContext) {
    let folder = tempfile::tempdir().expect("a folder");
    let home = folder.path().canonicalize().expect("a path");
    std::fs::create_dir(home.join(".ssh")).expect("a folder");
    std::fs::write(home.join(".ssh/config"), config).expect("written");
    let context = ExecutorContext::new("/work", Some(home.clone()), None, None, "/scratch")
        .with_policy(open());
    (folder, home, context)
}

#[test]
fn the_agents_are_those_that_ssh_is_told_of() {
    let config = "Host github.com\n  IdentityFile ~/.ssh/id_ed25519\n\
                  Host *\n\tidentityagent \"~/Group Containers/agent.sock\" # mine\n\
                  Host a\n IdentityAgent=/run/a.sock\n IdentityAgent = %d/b.sock\n\
                  Host b\n IdentityAgent none\n IdentityAgent SSH_AUTH_SOCK\n IdentityAgent\n\
                  # IdentityAgent /run/no.sock\n";
    let (_folder, home, context) = home(config);
    let context = context.with_ssh_agent(Some(PathBuf::from("/run/env.sock")));
    let known = ONE_PASSWORD.map(|socket| home.join(socket));
    let expected = [
        PathBuf::from("/run/env.sock"),
        home.join("Group Containers/agent.sock"),
        PathBuf::from("/run/a.sock"),
        home.join("b.sock"),
        known[0].clone(),
        known[1].clone(),
    ];
    assert_eq!(sockets(&context, &[], &[]), expected);
}

#[test]
fn a_command_keeps_the_agent_that_it_was_given() {
    let (_folder, _, context) = home("");
    let context = context.with_ssh_agent(Some(PathBuf::from("/run/env.sock")));
    let passages = Passages::new(&context, &[], &[]);
    let var = |value: &str| vec![(SSH_AGENT.to_owned(), value.to_owned())];
    let (mut none, mut own) = (Vec::new(), var("/run/own.sock"));
    passages.name_in(&mut none);
    passages.name_in(&mut own);
    assert_eq!((none, own), (var("/run/env.sock"), var("/run/own.sock")));
}

#[test]
fn what_the_owner_closed_or_a_command_can_write_is_no_agent() {
    let (_folder, home, context) =
        home("IdentityAgent /work/a.sock\nIdentityAgent /closed/b.sock\n");
    let closed = [PathBuf::from("/closed"), home];
    assert!(sockets(&context, &[PathBuf::from("/work")], &closed).is_empty());
}

#[test]
fn there_is_none_without_an_open_network_or_with_a_list_of_reads() {
    let (_folder, _, context) = home("IdentityAgent /run/a.sock\n");
    let context = context.with_passages(vec![Passage::new("/run/p.sock")]);
    assert_eq!(sockets(&context, &[], &[]).len(), 4);
    for mode in [NetworkMode::Off, NetworkMode::Allowlist] {
        let policy = NetworkPolicy::default().with_mode(mode);
        assert!(sockets(&context.clone().with_policy(policy), &[], &[]).is_empty());
    }
    let listed = context.clone().with_reads(ReadScope::Only(Vec::new()));
    assert!(sockets(&listed, &[], &[]).is_empty());
    // It keeps what the session brings, which knows that nothing may change.
    let held = context.with_read_only(true);
    assert_eq!(sockets(&held, &[], &[]), [PathBuf::from("/run/p.sock")]);
}
