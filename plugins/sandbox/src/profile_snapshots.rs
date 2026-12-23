//! Snapshots of the whole rendered profile, so that a change to any rule, or to
//! rule order, is reviewed as a diff.

use std::path::PathBuf;

use servo_agent_sdk::{
    Capabilities, ExecutorContext, FileAccess, FileRule, HostPort, NetworkMode, NetworkPolicy,
    PathGlob, PermissionAccess, PermissionVerdict,
};

use super::*;
use crate::layout::regex_escape;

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

    /// The profile with the tree's location, which differs by machine, replaced
    /// by `<root>`. The folders above the tree are pinned too, but how many
    /// there are depends on the platform, so their rules are checked and left
    /// out.
    fn portable(&self, profile: &str) -> String {
        let mut out = profile.to_owned();
        let above = self.root.ancestors().skip(1);
        for folder in above.filter(|folder| folder.parent().is_some()) {
            let folder = folder.to_str().expect("utf-8");
            let rule =
                format!("(deny file-write* (literal \"{folder}\") (with message \"{TAG}\"))\n");
            assert!(out.contains(&rule), "{folder} is not pinned");
            out = out.replace(&rule, "");
        }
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
    .render(socket, TAG, grant)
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

#[test]
fn the_profile_of_a_linked_worktree_matches_its_snapshot() {
    let tree = Tree::new();
    tree.write("main/.git/HEAD", "ref: refs/heads/main\n");
    tree.write("main/.git/worktrees/wt/commondir", "../..\n");
    let pointer = tree.root.join("wt/.git");
    tree.write(
        "main/.git/worktrees/wt/gitdir",
        &format!("{}\n", pointer.display()),
    );
    let gitdir = tree.root.join("main/.git/worktrees/wt");
    tree.write("wt/.git", &format!("gitdir: {}\n", gitdir.display()));
    let allowlist = NetworkPolicy::default()
        .with_mode(NetworkMode::Allowlist)
        .with_allow(vec![HostPort::parse("example.com:443").expect("rule")]);
    let context = tree.context("wt", allowlist);

    let profile = render(&context, Some(4242), None, None);

    insta::assert_snapshot!("linked_worktree", tree.portable(&profile));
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
