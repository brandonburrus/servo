use super::testing::{commit, repository, run};
use super::*;

fn tree() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let temp = tempfile::tempdir().expect("temp");
    let base = fs::canonicalize(temp.path()).expect("canonical");
    let repo = base.join("proj");
    repository(&repo, false);
    let root = base.join("trees");
    (temp, repo, root)
}

#[test]
fn a_main_checkout_is_found_from_a_subdirectory() {
    let (_temp, repo, _) = tree();
    fs::create_dir_all(repo.join("src/deep")).unwrap();
    let checkout = Checkout::detect(&repo.join("src/deep")).expect("checkout");
    assert_eq!(checkout.root, repo);
    assert!(!checkout.is_linked());
    assert_eq!(checkout.main(), Some(repo.clone()));
    assert_eq!(checkout.branch(), Some("main"));
    assert_eq!(checkout.repo_name(), "proj");
    assert_eq!(branch_at(&repo), Some("main".to_owned()));
}

#[test]
fn an_empty_prefix_draws_a_name_with_no_leading_segment() {
    let (_temp, repo, root) = tree();
    let created = add(&repo, &root, None, "").expect("add");
    let leaf = created
        .path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(validate_name(&leaf), Ok(()));
    assert_eq!(created.path, root.join("proj").join(&leaf));
    assert_eq!(created.branch, leaf);
}

#[test]
fn a_directory_outside_any_repository_is_no_checkout() {
    let temp = tempfile::tempdir().unwrap();
    assert_eq!(Checkout::detect(temp.path()), None);
    assert_eq!(branch_at(temp.path()), None);
}

#[test]
fn a_git_file_pointing_nowhere_is_no_checkout() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join(".git"), "gitdir: /nowhere/at/all\n").unwrap();
    assert_eq!(Checkout::detect(temp.path()), None);
    fs::write(temp.path().join(".git"), "not a pointer\n").unwrap();
    assert_eq!(Checkout::detect(temp.path()), None);
}

#[test]
fn a_linked_worktree_names_its_main_checkout_and_a_detached_head_has_no_branch() {
    let (_temp, repo, root) = tree();
    let created = add(&repo, &root, Some("fix"), "agents").expect("add");
    let checkout = Checkout::detect(&created.path).expect("checkout");
    assert!(checkout.is_linked());
    assert_eq!(checkout.main(), Some(repo.clone()));
    assert_eq!(checkout.branch(), Some("agents/fix"));
    assert_eq!(checkout.repo_name(), "proj");

    run(&created.path, &["switch", "--quiet", "--detach"]);
    let detached = Checkout::detect(&created.path).expect("checkout");
    assert_eq!(detached.branch(), None);
    assert!(matches!(detached.head, Some(Head::Detached(_))));
}

#[test]
fn heads_parse_as_branches_commits_or_nothing() {
    assert_eq!(
        parse_head("ref: refs/heads/a/b\n"),
        Some(Head::Branch("a/b".to_owned()))
    );
    assert_eq!(parse_head("ref: refs/tags/v1"), None);
    assert_eq!(
        parse_head("0123abcd\n"),
        Some(Head::Detached("0123abcd".to_owned()))
    );
    assert_eq!(parse_head(""), None);
    assert_eq!(parse_head("garbage!"), None);
}

#[test]
fn names_follow_the_rules() {
    for good in ["fix", "a", "fix-login.2", "0_x", &"a".repeat(48)] {
        assert_eq!(validate_name(good), Ok(()), "{good}");
    }
    for bad in [
        "",
        "-x",
        ".x",
        "Fix",
        "a/b",
        "a b",
        "a..b",
        "a.",
        "a.lock",
        &"a".repeat(49),
    ] {
        assert!(validate_name(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_drawn_name_is_an_adjective_a_noun_and_three_hex_characters() {
    let name = drawn_name("").unwrap();
    let parts: Vec<&str> = name.split('-').collect();
    assert_eq!(parts.len(), 3, "{name}");
    assert!(ADJECTIVES.contains(&parts[0]), "{name}");
    assert!(NOUNS.contains(&parts[1]), "{name}");
    assert_eq!(parts[2].len(), 3, "{name}");
    assert!(
        parts[2]
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "{name}"
    );
    assert_eq!(validate_name(&name), Ok(()));
    assert_ne!(drawn_name("").unwrap(), drawn_name("").unwrap());
}

#[test]
fn a_drawn_name_is_prefixed_when_a_prefix_is_given_and_bare_when_it_is_empty() {
    assert!(drawn_name("agents").unwrap().starts_with("agents/"));
    assert!(!drawn_name("").unwrap().contains('/'));
}

#[test]
fn the_word_lists_are_the_same_size_so_picking_one_has_no_bias() {
    assert_eq!(ADJECTIVES.len(), 64);
    assert_eq!(NOUNS.len(), 64);
    assert_eq!(
        256 % ADJECTIVES.len(),
        0,
        "a byte mod this count is uniform"
    );
}

#[test]
fn add_creates_a_named_worktree_on_its_own_branch_from_head() {
    let (_temp, repo, root) = tree();
    let head = run(&repo, &["rev-parse", "--short", "HEAD"]);
    let created = add(&repo, &root, Some("fix"), "agents").expect("add");
    assert_eq!(created.path, root.join("proj/agents/fix"));
    assert_eq!(created.branch, "agents/fix");
    assert!(is_servo_branch(&repo, "agents/fix").unwrap(), "marked");
    assert_eq!(created.base, head.trim());
    assert_eq!(created.from, "main");
    assert!(!created.left_changes);
    assert!(created.path.join("README").is_file());
}

#[test]
fn add_without_a_name_draws_one_under_the_prefix_and_says_changes_stayed_behind() {
    let (_temp, repo, root) = tree();
    fs::write(repo.join("README"), "changed\n").unwrap();
    let created = add(&repo, &root, None, "agents").expect("add");
    let leaf = created
        .path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(validate_name(&leaf), Ok(()));
    assert_eq!(
        created.path.parent().and_then(|parent| parent.file_name()),
        Some(std::ffi::OsStr::new("agents"))
    );
    assert_eq!(created.branch, format!("agents/{leaf}"));
    assert!(created.left_changes);
    // The change stayed in the source; the worktree has the commit.
    assert_eq!(
        fs::read_to_string(created.path.join("README")).unwrap(),
        "hello\n"
    );
}

#[test]
fn add_refuses_what_it_cannot_branch() {
    let (_temp, repo, root) = tree();
    let outside = tempfile::tempdir().unwrap();
    let refused = add(outside.path(), &root, None, "agents").unwrap_err();
    assert!(
        refused.problem.contains("not in a git checkout"),
        "{refused}"
    );

    let empty = repo.parent().unwrap().join("empty");
    repository(&empty, true);
    let refused = add(&empty, &root, None, "agents").unwrap_err();
    assert!(refused.problem.contains("no commit"), "{refused}");

    let refused = add(&repo, &root, Some("Bad"), "agents").unwrap_err();
    assert!(refused.problem.contains("not a worktree name"), "{refused}");
}

#[test]
fn add_refuses_a_taken_path_or_branch() {
    let (_temp, repo, root) = tree();
    add(&repo, &root, Some("fix"), "agents").expect("add");
    let refused = add(&repo, &root, Some("fix"), "agents").unwrap_err();
    assert!(refused.problem.contains("already exists"), "{refused}");
    assert!(is_servo_branch(&repo, "agents/fix").unwrap());

    run(&repo, &["branch", "agents/taken"]);
    let refused = add(&repo, &root, Some("taken"), "agents").unwrap_err();
    assert!(refused.problem.contains("branch agents/taken"), "{refused}");
    assert!(!is_servo_branch(&repo, "agents/taken").unwrap());
}

#[test]
fn list_names_the_main_checkout_first_with_each_branch() {
    let (_temp, repo, root) = tree();
    let created = add(&repo, &root, Some("fix"), "agents").expect("add");
    let entries = list(&created.path).expect("list");
    assert_eq!(entries.len(), 2);
    assert!(entries[0].main);
    assert_eq!(entries[0].path, repo);
    assert_eq!(entries[0].branch.as_deref(), Some("main"));
    assert!(!entries[1].main);
    assert_eq!(entries[1].path, created.path);
    assert_eq!(entries[1].branch.as_deref(), Some("agents/fix"));
    assert!(entries[1].head.is_some());
}

#[test]
fn dirty_files_count_untracked_files_only_when_asked() {
    let (_temp, repo, _) = tree();
    assert!(dirty_files(&repo, true).unwrap().is_empty());
    fs::write(repo.join("new"), "x").unwrap();
    assert!(dirty_files(&repo, false).unwrap().is_empty());
    assert_eq!(dirty_files(&repo, true).unwrap(), vec!["?? new".to_owned()]);
    fs::write(repo.join("README"), "edited\n").unwrap();
    assert_eq!(
        dirty_files(&repo, false).unwrap(),
        vec![" M README".to_owned()]
    );
}

/// Git writes what it learned about the files back to the index, under a lock that makes
/// a switch of branches fail meanwhile, unless it is told not to.
#[test]
fn dirty_files_leave_the_index_alone() {
    let (_temp, repo, _) = tree();
    let file = fs::File::options()
        .write(true)
        .open(repo.join("README"))
        .unwrap();
    let earlier = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    file.set_modified(earlier).unwrap();
    let index = repo.join(".git/index");
    let before = fs::read(&index).unwrap();
    assert!(dirty_files(&repo, true).unwrap().is_empty());
    assert_eq!(fs::read(&index).unwrap(), before);
    run(&repo, &["status"]);
    assert_ne!(fs::read(&index).unwrap(), before, "git would have");
}

#[test]
fn list_reads_a_path_with_a_space_without_quoting_it() {
    let (_temp, repo, root) = tree();
    // A name with a space is not one `add` would ever draw or accept, but
    // plain git has no such rule, and `-z` is what keeps this readable.
    let target = root.join("odd name");
    fs::create_dir_all(&root).unwrap();
    run(
        &repo,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "odd",
            &target.to_string_lossy(),
        ],
    );
    let entries = list(&repo).expect("list");
    let odd = entries
        .iter()
        .find(|entry| entry.branch.as_deref() == Some("odd"))
        .expect("the odd worktree is listed");
    assert_eq!(odd.path, fs::canonicalize(&target).unwrap());
}

#[test]
fn ignored_files_never_count_as_dirty() {
    let (_temp, repo, _) = tree();
    commit(&repo, ".gitignore", "secret.env\n", "ignore secrets");
    fs::write(repo.join("secret.env"), "SECRET=1\n").unwrap();
    assert!(
        dirty_files(&repo, false).unwrap().is_empty(),
        "a branch switch never touches an ignored file"
    );
    assert!(
        dirty_files(&repo, true).unwrap().is_empty(),
        "an ignored file is not a change to commit or discard"
    );
    let changes = changes(&repo).unwrap();
    assert!(changes.dirty.is_empty());
    assert_eq!(changes.dirty_count, 0);
    assert_eq!(changes.ignored_count, 1);
    assert!(!changes.truncated);
}

#[test]
fn changes_collapse_large_ignored_directories_and_keep_real_changes_separate() {
    let (_temp, repo, _) = tree();
    commit(
        &repo,
        ".gitignore",
        "secret.env\nnode_modules/\ntarget/\n",
        "ignore generated trees",
    );
    for directory in ["node_modules/pkg", "target/debug"] {
        fs::create_dir_all(repo.join(directory)).unwrap();
        for file in 0..50 {
            fs::write(repo.join(directory).join(format!("file-{file}.tmp")), "x").unwrap();
        }
    }
    fs::write(repo.join("secret.env"), "SECRET=1\n").unwrap();
    fs::write(repo.join("scratch"), "x").unwrap();

    let found = changes(&repo).unwrap();
    assert_eq!(found.dirty, vec!["?? scratch".to_owned()]);
    assert_eq!(found.dirty_count, 1);
    assert_eq!(
        found.ignored_count, 3,
        "directories collapse to one entry each"
    );
    assert!(!found.truncated);
}

#[test]
fn status_parser_skips_rename_sources_and_cuts_only_at_entry_boundaries() {
    let parsed = parse_changes("R  new name\0old name\0?? fresh\0!! target/\0", false);
    assert_eq!(
        parsed.dirty,
        vec!["R  new name".to_owned(), "?? fresh".to_owned()]
    );
    assert_eq!(parsed.dirty_count, 2);
    assert_eq!(parsed.ignored_count, 1);
    assert!(!parsed.truncated);

    let cut = format!("{}?? cut off", "?? one\0".repeat(30));
    let parsed = parse_changes(&cut, false);
    assert_eq!(
        parsed.dirty_count, 30,
        "the unterminated entry was not counted"
    );
    assert_eq!(parsed.dirty.len(), 30);
    assert!(parsed.truncated);

    let marked = parse_changes(&format!("{}?? cut off", "?? one\0".repeat(2)), true);
    assert_eq!(marked.dirty_count, 2);
    assert!(marked.truncated);
}

#[test]
fn an_empty_prefix_leaves_a_given_name_as_it_is() {
    let (_temp, repo, root) = tree();
    let created = add(&repo, &root, Some("fix"), "").expect("add");
    assert_eq!(created.path, root.join("proj/fix"));
    assert_eq!(created.branch, "fix");
    assert!(is_servo_branch(&repo, "fix").unwrap());
}

/// git cannot hold a branch `agents` beside `agents/fix`, and the refused add
/// leaves no mark for a branch that was never made.
#[test]
fn an_add_git_refuses_leaves_no_mark_behind() {
    let (_temp, repo, root) = tree();
    run(&repo, &["branch", "agents"]);
    let refused = add(&repo, &root, Some("fix"), "agents").unwrap_err();
    assert!(refused.problem.contains("git worktree failed"), "{refused}");
    assert!(!is_servo_branch(&repo, "agents/fix").unwrap());
}

#[test]
fn servos_branches_are_the_marked_ones_and_those_under_the_old_prefix() {
    let (_temp, repo, _) = tree();
    assert!(
        is_servo_branch(&repo, "servo/fix").unwrap(),
        "made before the mark"
    );
    assert!(!is_servo_branch(&repo, "agents/theirs").unwrap());
    run(&repo, &["config", "branch.agents/theirs.servo", "false"]);
    assert!(!is_servo_branch(&repo, "agents/theirs").unwrap());
}

/// git drops a branch's config with the branch, so a later branch of the same
/// name made by hand is not taken for Servo's.
#[test]
fn a_deleted_branch_loses_its_mark() {
    let (_temp, repo, root) = tree();
    let created = add(&repo, &root, Some("fix"), "agents").expect("add");
    remove(&repo, &created.path, false).unwrap();
    assert_eq!(delete_branch(&repo, "agents/fix").unwrap(), None);
    assert!(!is_servo_branch(&repo, "agents/fix").unwrap());
}

/// git carries a branch's config to a copy and to a new name, so the mark holds
/// the name it was made for: a branch a person derived from Servo's is theirs.
#[test]
fn a_copied_or_renamed_branch_does_not_carry_the_mark() {
    let (_temp, repo, root) = tree();
    add(&repo, &root, Some("fix"), "agents").expect("add");
    run(&repo, &["branch", "-c", "agents/fix", "feature"]);
    assert!(!is_servo_branch(&repo, "feature").unwrap(), "a copy");
    assert!(is_servo_branch(&repo, "agents/fix").unwrap());

    let other = add(&repo, &root, Some("other"), "agents").expect("add");
    run(&other.path, &["branch", "-m", "mine"]);
    assert!(!is_servo_branch(&repo, "mine").unwrap(), "a rename");
}

#[test]
fn a_real_failure_past_an_already_made_commit_is_not_claimed_as_no_commit() {
    let (_temp, repo, root) = tree();
    // A second commit, detached at, then its object deleted: HEAD already
    // names a commit, so a `rev-parse HEAD^{commit}` failure here is a real
    // problem, not an unborn branch.
    commit(&repo, "two.txt", "two\n", "second");
    let sha = run(&repo, &["rev-parse", "HEAD"]).trim().to_owned();
    run(&repo, &["switch", "--quiet", "--detach", &sha]);
    let object = repo.join(".git/objects").join(&sha[..2]).join(&sha[2..]);
    fs::remove_file(&object).expect("remove the loose object");
    let refused = add(&repo, &root, None, "agents").unwrap_err();
    assert!(!refused.problem.contains("has no commit"), "{refused}");
    assert!(refused.problem.contains("rev-parse"), "{refused}");
}

#[test]
fn unmerged_names_commits_the_main_checkout_does_not_reach() {
    let (_temp, repo, root) = tree();
    let created = add(&repo, &root, Some("fix"), "agents").expect("add");
    assert!(unmerged(&repo, "agents/fix").unwrap().is_empty());
    commit(&created.path, "fix.txt", "fix\n", "fix the thing");
    let commits = unmerged(&repo, "agents/fix").unwrap();
    assert_eq!(commits.len(), 1);
    assert!(commits[0].ends_with("fix the thing"), "{commits:?}");
    assert!(unmerged(&repo, "no/such").is_err());
}

#[test]
fn unreachable_from_main_names_commits_a_detached_worktree_alone_has() {
    let (_temp, repo, root) = tree();
    let created = add(&repo, &root, Some("fix"), "agents").expect("add");
    run(&created.path, &["switch", "--quiet", "--detach"]);
    assert!(
        unreachable_from_main(&repo, run(&created.path, &["rev-parse", "HEAD"]).trim())
            .unwrap()
            .is_empty()
    );
    commit(&created.path, "fix.txt", "fix\n", "fix the thing");
    let head = run(&created.path, &["rev-parse", "HEAD"]).trim().to_owned();
    let commits = unreachable_from_main(&repo, &head).unwrap();
    assert_eq!(commits.len(), 1);
    assert!(commits[0].ends_with("fix the thing"), "{commits:?}");
}

#[test]
fn remove_refuses_a_dirty_worktree_and_removes_a_clean_one() {
    let (_temp, repo, root) = tree();
    let created = add(&repo, &root, Some("fix"), "agents").expect("add");
    fs::write(created.path.join("scratch"), "x").unwrap();
    let refused = remove(&repo, &created.path, false).unwrap_err();
    assert!(refused.problem.contains("git worktree failed"), "{refused}");
    assert!(created.path.exists());
    fs::remove_file(created.path.join("scratch")).unwrap();
    remove(&repo, &created.path, false).expect("remove");
    assert!(!created.path.exists());
}

#[test]
fn a_forced_remove_takes_uncommitted_work_but_never_a_locked_worktree() {
    let (_temp, repo, root) = tree();
    let created = add(&repo, &root, Some("fix"), "agents").expect("add");
    fs::write(created.path.join("scratch"), "x").unwrap();
    fs::write(created.path.join("README"), "edited\n").unwrap();
    run(
        &repo,
        &["worktree", "lock", &created.path.to_string_lossy()],
    );
    assert!(remove(&repo, &created.path, true).is_err(), "locked");
    run(
        &repo,
        &["worktree", "unlock", &created.path.to_string_lossy()],
    );
    remove(&repo, &created.path, true).expect("forced");
    assert!(!created.path.exists());
}

#[test]
fn a_merged_branch_is_deleted_and_an_unmerged_one_kept() {
    let (_temp, repo, root) = tree();
    let merged = add(&repo, &root, Some("merged"), "agents").expect("add");
    remove(&repo, &merged.path, false).unwrap();
    assert_eq!(delete_branch(&repo, "agents/merged").unwrap(), None);

    let ahead = add(&repo, &root, Some("ahead"), "agents").expect("add");
    commit(&ahead.path, "a.txt", "a\n", "ahead");
    remove(&repo, &ahead.path, false).unwrap();
    let kept = delete_branch(&repo, "agents/ahead").unwrap();
    assert!(kept.is_some_and(|why| why.contains("not fully merged")));
}

#[test]
fn switch_moves_to_an_existing_branch_or_creates_one() {
    let (_temp, repo, _) = tree();
    run(&repo, &["branch", "feature"]);
    let switched = switch(&repo, "feature").expect("switch");
    assert_eq!(
        switched,
        Switched {
            branch: "feature".to_owned(),
            created: false,
            unchanged: false,
            upstream: None
        }
    );
    assert_eq!(branch_at(&repo).as_deref(), Some("feature"));

    let created = switch(&repo, "brand-new").expect("switch");
    assert!(created.created);
    assert_eq!(branch_at(&repo).as_deref(), Some("brand-new"));

    let same = switch(&repo, "brand-new").expect("switch");
    assert!(same.unchanged);
}

#[test]
fn option_like_ref_names_are_revisions_not_git_options() {
    let (_temp, repo, _root) = tree();
    commit(&repo, "x.txt", "x\n", "on an option-like branch");
    let sha = run(&repo, &["rev-parse", "HEAD"]).trim().to_owned();
    let branch = "--output=servo-injection-branch";
    let branch_output = Path::new("servo-injection-branch");
    let commit = "--output=servo-injection-commit";
    let commit_output = Path::new("servo-injection-commit");
    run(
        &repo,
        &["update-ref", &format!("refs/heads/{branch}"), &sha],
    );
    run(&repo, &["reset", "--hard", "HEAD~1"]);

    let commits = unmerged(&repo, branch).expect("unmerged");
    assert_eq!(commits.len(), 1, "{commits:?}");
    assert!(commits[0].ends_with("on an option-like branch"));
    assert!(!branch_output.exists(), "the ref name was run as --output");
    assert!(
        unreachable_from_main(&repo, commit).is_err(),
        "a commit argument is a revision, not an option"
    );
    assert!(!commit_output.exists(), "the commit was run as --output");
}

#[test]
fn a_branch_named_like_an_option_is_still_deleted() {
    let (_temp, repo, _root) = tree();
    run(&repo, &["update-ref", "refs/heads/--help", "HEAD"]);
    assert_eq!(delete_branch(&repo, "--help").unwrap(), None);
    assert!(
        !git_ok(
            &repo,
            &["show-ref", "--verify", "--quiet", "--", "refs/heads/--help"]
        )
        .unwrap(),
        "the branch named like an option was left behind"
    );
}

#[cfg(unix)]
#[test]
fn the_git_behind_another_is_the_one_beside_its_commands() {
    use std::os::unix::fs::PermissionsExt as _;
    let temp = tempfile::tempdir().expect("tempdir");
    let commands = temp.path().join("git core");
    let shim = temp.path().join("shim");
    let script = format!("#!/bin/sh\necho '{}'\n", commands.display());
    std::fs::write(&shim, script).expect("shim");
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).expect("mode");
    assert_eq!(behind(&shim), None, "there is no git there");
    std::fs::create_dir(&commands).expect("dir");
    std::fs::write(commands.join("git"), "").expect("git");
    assert_eq!(behind(&shim).as_deref(), commands.join("git").to_str());
    assert_eq!(behind(&temp.path().join("none")), None);
}

#[cfg(unix)]
#[test]
fn a_git_command_that_does_not_finish_times_out() {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "exec sleep 30"]);
    let started = Instant::now();
    let outcome =
        run_command_limited(&mut command, Duration::from_millis(100), None, b"").expect("spawn");
    assert!(matches!(outcome, RunOutcome::TimedOut));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the timeout waited for the command instead of killing it"
    );
}

#[cfg(unix)]
#[test]
fn command_output_larger_than_a_pipe_buffer_is_read_without_deadlock() {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "yes x | head -c 200000"]);
    let RunOutcome::Completed { output, truncated } =
        run_command_limited(&mut command, Duration::from_secs(5), None, b"").expect("spawn")
    else {
        panic!("a command that writes and finishes timed out");
    };
    assert!(output.status.success(), "{:?}", output.status);
    assert_eq!(output.stdout.len(), 200_000);
    assert!(output.stderr.is_empty());
    assert!(!truncated);
}

#[cfg(unix)]
#[test]
fn command_output_over_a_limit_is_capped_and_reports_truncation() {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "yes x | head -c 200000"]);
    let RunOutcome::Completed { output, truncated } =
        run_command_limited(&mut command, Duration::from_secs(5), Some(1_000), b"").expect("spawn")
    else {
        panic!("a capped command timed out");
    };
    assert_eq!(output.stdout.len(), 1_000);
    assert!(truncated);
    assert!(output.stderr.is_empty());
}

#[test]
fn switch_tracks_a_remote_branch_of_that_name() {
    let (_temp, repo, _) = tree();
    let clone = repo.parent().unwrap().join("clone");
    run(
        repo.parent().unwrap(),
        &[
            "clone",
            "--quiet",
            &repo.to_string_lossy(),
            &clone.to_string_lossy(),
        ],
    );
    run(&repo, &["branch", "remote-only"]);
    run(&clone, &["fetch", "--quiet", "origin"]);
    let switched = switch(&clone, "remote-only").expect("switch");
    assert!(switched.created);
    assert_eq!(switched.upstream.as_deref(), Some("origin/remote-only"));
}

#[test]
fn switch_refuses_stranded_changes_a_branch_held_elsewhere_and_a_bad_name() {
    let (_temp, repo, root) = tree();
    let created = add(&repo, &root, Some("fix"), "agents").expect("add");

    let refused = switch(&created.path, "main").unwrap_err();
    assert!(refused.problem.contains("checked out in"), "{refused}");

    fs::write(created.path.join("README"), "edited\n").unwrap();
    let refused = switch(&created.path, "other").unwrap_err();
    assert!(refused.problem.contains("README"), "{refused}");
    assert_eq!(branch_at(&created.path).as_deref(), Some("agents/fix"));

    let refused = switch(&repo, "bad..name").unwrap_err();
    assert!(
        refused.problem.contains("not a valid branch name"),
        "{refused}"
    );
}

#[test]
fn what_is_not_committed_changes_when_a_file_is_added_or_written() {
    let (_temp, repo, root) = tree();
    let created = add(&repo, &root, Some("fix"), "agents").expect("add");
    assert!(uncommitted(&created.path).unwrap().is_empty());

    fs::write(created.path.join("scratch"), "x").unwrap();
    let before = uncommitted(&created.path).unwrap();
    assert_eq!(before, uncommitted(&created.path).unwrap());
    fs::write(created.path.join("scratch"), "longer").unwrap();
    assert_ne!(before, uncommitted(&created.path).unwrap());

    let before = uncommitted(&created.path).unwrap();
    fs::write(created.path.join("another"), "x").unwrap();
    assert_ne!(before, uncommitted(&created.path).unwrap());
}

#[test]
fn a_locked_worktree_is_listed_with_its_reason() {
    let (_temp, repo, root) = tree();
    let created = add(&repo, &root, Some("fix"), "agents").expect("add");
    let locked = |repo: &Path| {
        let entries = list(repo).unwrap();
        let entry = entries.iter().find(|entry| !entry.main).unwrap().clone();
        entry.locked
    };
    assert_eq!(locked(&repo), None);
    let path = created.path.to_string_lossy().into_owned();
    run(&repo, &["worktree", "lock", &path]);
    assert_eq!(locked(&repo).as_deref(), Some(""));
    run(&repo, &["worktree", "unlock", &path]);
    run(
        &repo,
        &["worktree", "lock", "--reason", "on a drive", &path],
    );
    assert_eq!(locked(&repo).as_deref(), Some("on a drive"));
}

/// A command can leave one there, and reading it would never end.
#[cfg(unix)]
#[test]
fn a_head_that_is_no_file_says_nothing() {
    let dir = tempfile::tempdir().expect("temp");
    fs::create_dir(dir.path().join(".git")).expect("mkdir");
    let head = dir.path().join(".git/HEAD");
    let made = std::process::Command::new("mkfifo").arg(&head).status();
    assert!(made.expect("mkfifo runs").success());
    let found = Checkout::detect(dir.path()).expect("a checkout");
    assert_eq!(found.head, None);

    fs::remove_file(&head).expect("rm");
    fs::write(&head, format!("ref: refs/heads/{}\n", "b".repeat(5_000))).expect("written");
    assert_eq!(Checkout::detect(dir.path()).expect("a checkout").head, None);
}

#[test]
fn a_worktree_starts_at_the_branch_tag_or_commit_it_is_asked_to() {
    let (_temp, repo, root) = tree();
    let at = |dir: &Path, name: &str| git(dir, &["rev-parse", name]).expect("a commit");
    git(&repo, &["branch", "old"]).expect("a branch");
    git(&repo, &["tag", "v1"]).expect("a tag");
    git(
        &repo,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "a newer one",
        ],
    )
    .expect("a commit");
    let old = at(&repo, "old");
    assert_ne!(old, at(&repo, "HEAD"));

    for (name, base) in [("branch", "old"), ("tag", "v1"), ("commit", old.trim())] {
        let made = add_from(&repo, &root, Some(name), "", Some(base)).expect("a worktree");
        assert_eq!(at(&made.path, "HEAD"), old, "{base}");
        assert_eq!(made.from, base);
        assert_eq!(made.branch, name);
    }
}

#[test]
fn a_base_git_does_not_know_is_refused_before_anything_is_made() {
    let (_temp, repo, root) = tree();
    for base in ["nowhere", "origin/nowhere", "--help", "HEAD:README"] {
        let refused = add_from(&repo, &root, Some("fix"), "", Some(base)).unwrap_err();
        assert!(refused.to_string().contains(base), "{refused}");
        let hint = refused.hint.as_deref().unwrap_or_default();
        assert!(hint.contains("git fetch"), "{hint}");
    }
    assert!(!root.exists(), "nothing was made");
    assert!(!branch_exists(&repo, "fix").expect("asked"));
}

#[test]
fn branches_are_those_a_checkout_can_switch_to_with_the_newest_commit_first() {
    let (_temp, repo, root) = tree();
    let origin = repo.parent().unwrap().join("origin");
    run(
        &repo,
        &["init", "--quiet", "--bare", origin.to_str().unwrap()],
    );
    run(
        &repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    let dated = |name: &str, date: &str| {
        run(&repo, &["checkout", "--quiet", "-b", name, "main"]);
        std::fs::write(repo.join("README"), name).unwrap();
        run(&repo, &["add", "README"]);
        let output = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["-c", "user.name=T", "-c", "user.email=t@example.invalid"])
            .args(["commit", "--quiet", "-m", name])
            .env("GIT_COMMITTER_DATE", date)
            .output()
            .unwrap();
        assert!(output.status.success());
    };
    dated("older", "2020-01-01T00:00:00Z");
    dated("newer", "2021-01-01T00:00:00Z");
    dated("theirs", "2022-01-01T00:00:00Z");
    run(&repo, &["push", "--quiet", "origin", "older", "theirs"]);
    run(&repo, &["remote", "set-head", "origin", "theirs"]);
    run(&repo, &["checkout", "--quiet", "main"]);
    run(&repo, &["branch", "--quiet", "-D", "theirs"]);
    add(&repo, &root, Some("held"), "").unwrap();

    let found = branches(&repo).unwrap();

    let names: Vec<_> = found.iter().map(|b| (b.name.as_str(), b.remote)).collect();
    assert_eq!(
        names,
        [("theirs", true), ("newer", false), ("older", false)],
        "neither the branch this checkout is on nor one another holds"
    );
    assert!(found[0].age.ends_with("ago"), "{}", found[0].age);
    assert!(branches(root.parent().unwrap()).is_err());
}

/// Looking at a checkout writes nothing to it, so it takes no lock that a command there
/// could fail on.
#[test]
fn looking_at_a_checkout_leaves_its_index_alone() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = temp.path().join("proj");
    testing::repository(&repo, false);
    let tracked = repo.join("README");
    let contents = std::fs::read(&tracked).expect("read");
    // The same words under another time, which `git status` would note in the index.
    let then = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::write(&tracked, contents).expect("written");
    std::fs::File::options()
        .write(true)
        .open(&tracked)
        .and_then(|file| file.set_modified(then))
        .expect("touched");
    let index = repo.join(".git/index");
    let before = std::fs::read(&index).expect("index");
    changes(&repo).expect("git answers");
    assert_eq!(std::fs::read(&index).expect("index"), before);
}
