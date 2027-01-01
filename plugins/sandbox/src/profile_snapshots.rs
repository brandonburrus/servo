//! Snapshots of the whole rendered profile, so that a change to any rule, or to
//! rule order, is reviewed as a diff.

use std::path::PathBuf;

use servo_agent_plugin_sdk::{
    Capabilities, ExecutorContext, FileAccess, FileRule, HostPort, NetworkMode, NetworkPolicy,
    PathGlob, PermissionAccess, PermissionVerdict, ReadScope,
};

use super::*;
use crate::layout::regex_escape;
use crate::profile::{CLOSED_SYSTEM, Own};

const TAG: &str = "servo-t-0";

/// A temporary tree with every symlink above it resolved, so that the paths in
/// a profile all start with it.
struct Tree {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Tree {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonical");
        Self { _dir: dir, root }
    }

    fn write(&self, relative: &str, contents: &str) {
        let path = self.root.join(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        std::fs::write(path, contents).expect("write");
    }

    /// A repository at `main` with a linked worktree at `path`, as git lays one out.
    fn link_worktree(&self, path: &str) {
        self.write("main/.git/HEAD", "ref: refs/heads/main\n");
        self.write("main/.git/worktrees/wt/commondir", "../..\n");
        let pointer = self.root.join(path).join(".git");
        self.write(
            "main/.git/worktrees/wt/gitdir",
            &format!("{}\n", pointer.display()),
        );
        let gitdir = self.root.join("main/.git/worktrees/wt");
        self.write(
            &format!("{path}/.git"),
            &format!("gitdir: {}\n", gitdir.display()),
        );
    }

    fn context(&self, workspace: &str, policy: NetworkPolicy) -> ExecutorContext {
        let home = self.root.join("home");
        ExecutorContext::new(
            self.root.join(workspace),
            Some(home.clone()),
            Some(home.join(".servo")),
            Some(home.join(".config/servo/config.jsonc")),
            PathBuf::from("/zz-servo-snapshot/tmp"),
        )
        .with_session_dir(Some(home.join(".servo/sessions/s")))
        .with_read_deny(vec![self.root.join("private")])
        .with_policy(policy)
    }

    /// [`portable`](Self::portable) for a profile with a list of what can be read, which names the
    /// folders above for a look at them too.
    fn closed(&self, profile: &str) -> String {
        let above: Vec<_> = self.root.ancestors().skip(1).collect();
        let lines = profile.lines().filter(|line| {
            let is = |folder: &&Path| {
                (line.contains("file-read-metadata") || line.contains("(deny file-write* (literal"))
                    && line.contains(&format!("\"{}\"", folder.display()))
            };
            !above.iter().any(is) || CLOSED_SYSTEM.contains(line)
        });
        self.root_named(&lines.collect::<Vec<_>>().join("\n"))
    }

    /// The profile with the tree's location, which differs by machine, replaced
    /// by `<root>`. The folders above the tree are pinned too, but how many
    /// there are depends on the platform, so their rules are checked and left
    /// out.
    fn portable(&self, profile: &str) -> String {
        let mut out = profile.to_owned();
        let above = self.root.ancestors().skip(1);
        for folder in above.filter(|folder| folder.parent().is_some()) {
            let folder = folder.to_str().expect("utf-8");
            for operation in ["file-write*", "file-write-unlink", "file-clone"] {
                let rule =
                    format!("(deny {operation} (literal \"{folder}\") (with message \"{TAG}\"))\n");
                assert!(out.contains(&rule), "{folder} is not pinned");
                out = out.replace(&rule, "");
            }
        }
        self.root_named(&out)
    }

    fn root_named(&self, out: &str) -> String {
        let root = self.root.to_str().expect("utf-8");
        // A pattern carries the path regex-escaped, and then quoted.
        let in_pattern = regex_escape(root).replace('\\', "\\\\");
        out.replace(&in_pattern, "<root>").replace(root, "<root>")
    }
}

fn render(
    context: &ExecutorContext,
    broker_port: Option<u16>,
    socket: Option<&str>,
    grant: Option<&Capabilities>,
) -> String {
    Profile {
        layout: Layout::from_context(context),
        policy: context.policy.clone(),
        broker_port,
    }
    .render(socket, TAG, grant, Own::default())
}

#[test]
fn the_default_profile_of_a_checkout_matches_its_snapshot() {
    let tree = Tree::new();
    tree.write("work/.git/HEAD", "ref: refs/heads/main\n");
    let context = tree.context("work", NetworkPolicy::default());

    // The dispatcher's fallback socket, which lives in shared temp.
    let profile = render(&context, None, Some("/tmp/zz-servo-snapshot/s.sock"), None);

    insta::assert_snapshot!("default_checkout", tree.portable(&profile));
}

/// The profile of a session as it is by default, and of a spawn in it that gets no network.
fn with_the_network(tree: &Tree, offline: bool) -> String {
    tree.write("work/.git/HEAD", "ref: refs/heads/main\n");
    tree.write("home/.cargo/config.toml", "");
    let open = NetworkPolicy::default().with_mode(NetworkMode::Open);
    let context = tree.context("work", open);
    let mut grant = Capabilities::default();
    grant.network = Some(servo_agent_plugin_sdk::NetworkGrant::Open);
    Profile {
        layout: Layout::from_context(&context),
        policy: context.policy.clone(),
        broker_port: None,
    }
    .render(
        None,
        TAG,
        offline.then_some(&grant),
        Own {
            web: &[5470, 7612],
            offline,
            ..Own::default()
        },
    )
}

#[test]
fn the_profile_with_the_network_matches_its_snapshot() {
    let tree = Tree::new();
    let profile = with_the_network(&tree, false);
    insta::assert_snapshot!("open_network", tree.portable(&profile));
}

/// Whatever the policy or a grant says.
#[test]
fn a_spawn_that_is_offline_has_no_network_and_no_cache() {
    let tree = Tree::new();
    let open = with_the_network(&tree, false);
    let offline = with_the_network(&tree, true);
    let gone: Vec<_> = open
        .lines()
        .filter(|line| !offline.contains(line))
        .collect();
    assert!(offline.lines().all(|line| open.contains(line)));
    assert!(!offline.contains("(allow network"), "{offline}");
    insta::assert_snapshot!("lost_offline", tree.root_named(&gone.join("\n")));
}

#[test]
fn the_profile_of_a_linked_worktree_matches_its_snapshot() {
    let tree = Tree::new();
    tree.link_worktree("wt");
    let allowlist = NetworkPolicy::default()
        .with_mode(NetworkMode::Allowlist)
        .with_allow(vec![HostPort::parse("example.com:443").expect("rule")]);
    let context = tree.context("wt", allowlist);

    let profile = render(&context, Some(4242), None, None);

    insta::assert_snapshot!("linked_worktree", tree.portable(&profile));
}

#[test]
fn the_profile_of_a_worktree_under_the_servo_home_matches_its_snapshot() {
    let tree = Tree::new();
    tree.write("main/.git/HEAD", "ref: refs/heads/main\n");
    tree.write("main/.git/worktrees/wt/commondir", "../..\n");
    let workspace = "home/.servo/worktrees/main/agents/wt";
    let pointer = tree.root.join(workspace).join(".git");
    tree.write(
        "main/.git/worktrees/wt/gitdir",
        &format!("{}\n", pointer.display()),
    );
    let gitdir = tree.root.join("main/.git/worktrees/wt");
    tree.write(
        &format!("{workspace}/.git"),
        &format!("gitdir: {}\n", gitdir.display()),
    );
    let context = tree.context(workspace, NetworkPolicy::default());

    let profile = render(&context, None, None, None);

    insta::assert_snapshot!("servo_home_worktree", tree.portable(&profile));
}

#[test]
fn the_profile_with_a_granted_folder_matches_its_snapshot() {
    let tree = Tree::new();
    tree.write("work/.git/HEAD", "ref: refs/heads/main\n");
    let context = tree.context("work", NetworkPolicy::default());
    let mut grant = Capabilities::default();
    let granted = tree.root.join("outside/shared");
    grant
        .write
        .push(granted.to_str().expect("utf-8").to_owned());

    let profile = render(&context, None, None, Some(&grant));

    insta::assert_snapshot!("granted_folder", tree.portable(&profile));
}

#[test]
fn the_rules_added_for_guarded_files_match_their_snapshot() {
    let rule = |glob: &str, access, verdict| {
        FileRule::new(PathGlob::parse(glob).expect("a glob"), access, verdict)
    };
    let write = PermissionAccess::Write;
    let context = ExecutorContext::new(
        "/zz/work",
        Some("/zz/home".into()),
        Some("/zz/home/.servo".into()),
        None,
        "/zz/tmp",
    )
    .with_file_rules(vec![
        rule("migrations/**", write, PermissionVerdict::Ask),
        rule("db/**/*.sql", write, PermissionVerdict::Deny),
        rule("**/*.pem", PermissionAccess::Read, PermissionVerdict::Deny),
        rule("**", write, PermissionVerdict::Ask),
    ]);
    let layout = Layout::from_context(&context);
    let files = FileRules::new(&context, &layout).expect("rules");
    let spec = SpawnSpec::new("bash", "/zz/work");
    let approved = PathGlob::literal(Path::new("/zz/work/migrations/1.sql"));
    let approved = FileRule::new(approved, write, PermissionVerdict::Allow);
    let past = spec
        .clone()
        .with_files(FileAccess::enforced(vec![approved]));

    let usual = files.render(&spec, &[], TAG).expect("denies");
    let approved = files.render(&past, &[], TAG).expect("denies");

    // A letter is spelled in both cases only where file names ignore it.
    let mut plain = format!("{usual}\nwith a path approved\n\n{approved}");
    for letter in 'a'..='z' {
        let both = format!("[{letter}{}]", letter.to_ascii_uppercase());
        plain = plain.replace(&both, &letter.to_string());
    }
    insta::assert_snapshot!("file_rules", plain);
}

/// The grant names the project, and the rules that refuse it come later.
#[test]
fn the_profile_of_a_read_only_checkout_matches_its_snapshot() {
    let tree = Tree::new();
    tree.write("work/.git/HEAD", "ref: refs/heads/main\n");
    let context = tree
        .context("work", NetworkPolicy::default())
        .with_read_only(true);
    let mut grant = Capabilities::default();
    let granted = tree.root.join("work");
    grant
        .write
        .push(granted.to_str().expect("utf-8").to_owned());

    let profile = render(&context, None, None, Some(&grant));

    insta::assert_snapshot!("read_only_checkout", tree.portable(&profile));
}

#[test]
fn the_profile_of_a_held_checkout_matches_its_snapshot() {
    let tree = Tree::new();
    tree.link_worktree("home/.servo/worktrees/main/wt");
    tree.write("home/.servo/worktrees/main/wt/target/file", "built");
    let work = tree.root.join("home/.servo/worktrees/main/wt");
    let context = tree
        .context("home/.servo/worktrees/main/wt", NetworkPolicy::default())
        .with_read_only(true)
        .with_read_only_except(Some(vec![work.join("target"), work.join("gone")]));

    let profile = render(&context, None, None, None);

    insta::assert_snapshot!("held_checkout", tree.portable(&profile));
}

#[test]
fn the_profile_of_a_read_only_linked_worktree_matches_its_snapshot() {
    let tree = Tree::new();
    tree.link_worktree("home/.servo/worktrees/main/wt");
    let context = tree
        .context("home/.servo/worktrees/main/wt", NetworkPolicy::default())
        .with_read_only(true);

    let profile = render(&context, None, None, None);

    insta::assert_snapshot!("read_only_linked_worktree", tree.portable(&profile));
}

#[test]
fn the_profile_of_a_check_that_reads_only_what_it_is_given_matches_its_snapshot() {
    let tree = Tree::new();
    tree.write("tools/3.14.2/python", "");
    tree.write("home/data/prices.csv", "");
    #[cfg(unix)]
    std::os::unix::fs::symlink("3.14.2", tree.root.join("tools/current")).expect("a link");
    let check = "home/.servo/automations/checks/prices";
    tree.write(&format!("{check}/tmp/notes"), "");
    let reads = ["tools/current/python", "home/data/prices.csv"].map(|path| tree.root.join(path));
    let allowlist = NetworkPolicy::default().with_mode(NetworkMode::Allowlist);
    let context = tree
        .context(&format!("{check}/tmp"), allowlist)
        .with_session_dir(Some(tree.root.join(check)))
        .with_reads(ReadScope::Only(reads.to_vec()));
    // A grant changes nothing.
    let mut grant = Capabilities::default();
    grant.write.push("/granted".to_owned());

    let profile = render(&context, Some(4242), None, Some(&grant));

    insta::assert_snapshot!("closed_check", tree.closed(&profile));
}

#[test]
fn the_profile_of_the_shell_of_an_agent_in_a_workspace_matches_its_snapshot() {
    let tree = Tree::new();
    tree.write("work/file", "");
    tree.write("given/SKILL.md", "");
    let session = "home/.servo/sessions/s";
    tree.write(&format!("{session}/tmp/notes"), "");
    let context = tree
        .context("work", NetworkPolicy::default())
        .with_session_dir(Some(tree.root.join(session)))
        .with_reads(ReadScope::Workspace(vec![tree.root.join("given")]));

    let profile = render(&context, None, Some("/run/servo/socket"), None);

    insta::assert_snapshot!("agent_in_workspace", tree.closed(&profile));
}

#[test]
fn the_profile_of_the_shell_of_an_agent_without_a_workspace_matches_its_snapshot() {
    let tree = Tree::new();
    let chat = "home/.servo/app/chats/s";
    tree.write(&format!("{chat}/file"), "");
    let session = "home/.servo/sessions/s";
    tree.write(&format!("{session}/tmp/notes"), "");
    let context = tree
        .context(chat, NetworkPolicy::default())
        .with_session_dir(Some(tree.root.join(session)))
        .with_reads(ReadScope::Workspace(Vec::new()));

    let profile = render(&context, None, None, None);

    insta::assert_snapshot!("agent_in_its_own_folder", tree.closed(&profile));
}

#[test]
fn only_a_real_worktree_in_the_servo_home_is_reopened() {
    let tree = Tree::new();
    tree.link_worktree("home/.servo/worktrees/main/wt");
    tree.write("home/.servo/worktrees/main/plain/file", "");
    tree.write("home/.servo/worktrees/main/wt/deep/file", "");
    tree.write(
        "home/.servo/worktrees/main/forged/.git",
        &format!(
            "gitdir: {}\n",
            tree.root.join("main/.git/worktrees/wt").display()
        ),
    );
    let reopened = |workspace: &str| {
        Layout::from_context(&tree.context(workspace, NetworkPolicy::default())).own_folder
    };

    let worktree = "home/.servo/worktrees/main/wt";
    assert_eq!(reopened(worktree), Some(tree.root.join(worktree)));
    let deep = "home/.servo/worktrees/main/wt/deep";
    assert_eq!(reopened(deep), Some(tree.root.join(deep)));
    for closed in [
        "home/.servo",
        "home/.servo/worktrees/main",
        "home/.servo/worktrees/main/plain",
        "home/.servo/worktrees/main/forged",
        "main",
    ] {
        assert_eq!(reopened(closed), None, "{closed}");
    }
}

#[test]
fn a_worktree_inside_a_protected_folder_stays_closed() {
    let tree = Tree::new();
    tree.link_worktree("home/.servo/sessions/s/wt");
    let context = tree.context("home/.servo/sessions/s/wt", NetworkPolicy::default());

    assert_eq!(Layout::from_context(&context).own_folder, None);
}

#[test]
fn a_chat_may_write_in_its_own_folder_and_in_no_other_chat() {
    let tree = Tree::new();
    tree.write("home/.servo/app/chats/one/deep/file", "");
    tree.write("home/.servo/app/chats/two/file", "");
    let own = |workspace: &str| {
        Layout::from_context(&tree.context(workspace, NetworkPolicy::default())).own_folder
    };

    let chat = "home/.servo/app/chats/one";
    assert_eq!(own(chat), Some(tree.root.join(chat)));
    for closed in [
        "home/.servo/app",
        "home/.servo/app/chats",
        "home/.servo/app/chats/one/deep",
    ] {
        assert_eq!(own(closed), None, "{closed}");
    }

    std::os::unix::fs::symlink(
        tree.root.join("home/.servo/app/chats/two"),
        tree.root.join("home/.servo/app/chats/led"),
    )
    .expect("a link");
    let led =
        Layout::from_context(&tree.context("home/.servo/app/chats/led", NetworkPolicy::default()));
    assert_ne!(
        led.own_folder,
        Some(tree.root.join("home/.servo/app/chats/led"))
    );
}
