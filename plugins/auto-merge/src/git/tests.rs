use super::*;
use crate::testing::{Shape, World, git, write_program};

/// A folder that a command in the sandbox had, with nothing in it yet.
fn exchanged(store: &Store) -> PathBuf {
    let dir = store.home.join("exchange/given");
    std::fs::create_dir_all(&dir).expect("a folder");
    dir
}

#[tokio::test]
async fn what_is_new_is_told_with_its_files_and_words() {
    let world = World::new();
    world.opened(312, "retry");
    world.commit("retry", "b.txt", "password\n", "Add b\n\nIn long");
    let tip = world.commit("retry", ".github/x.yml", "on: push\n", "Add x");
    let track = world.track().await;
    let store = track.state().store.clone().expect("a store");
    store.fetch(&["retry", "main"]).await.expect("fetched");
    let onto = store.tip("retry").await.expect("a commit");
    assert_eq!(onto, world.head("retry"));
    let compared = store
        .compare(&world.ctx(), "retry", Some(&onto), "main")
        .await;
    let Ok(Compared::New(new)) = compared else {
        panic!("{compared:?}");
    };
    assert_eq!(new.tip, tip);
    let says: Vec<&str> = new.commits.iter().map(|(_, says)| says.as_str()).collect();
    assert_eq!(says, ["Add x", "Add b"]);
    assert_eq!(new.files, [".github/x.yml", "b.txt"]);
    let says = "It changes .github/x.yml, which decides what the checks do";
    assert_eq!(new.changes_checks().as_deref(), Some(says));
    let adds = new.adds.as_deref().expect("not too much");
    for part in ["password", "In long", "on: push", "you@example.com"] {
        assert!(adds.contains(part), "{part}: {adds}");
    }
    assert!(!adds.contains("Add retry"), "GitHub has that: {adds}");
    // Nothing of it is left where the session's commands could write.
    let left = track.home().expect("a folder").join("exchange");
    assert_eq!(std::fs::read_dir(left).expect("a folder").count(), 0);

    store.push(&tip, "retry").await.expect("pushed");
    assert_eq!(world.head("retry"), tip);
    let again = store
        .compare(&world.ctx(), "retry", Some(&tip), "main")
        .await;
    assert_eq!(again, Ok(Compared::Same));
    let none = store.compare(&world.ctx(), "other", None, "main").await;
    assert_eq!(none, Ok(Compared::Gone));
    assert_eq!(store.is_there("retry").await, Ok(true));
    assert_eq!(store.is_there("other").await, Ok(false));
    // It never takes a commit away.
    assert!(store.push(&onto, "retry").await.is_err());
}

#[tokio::test]
async fn a_branch_behind_or_apart_is_told() {
    let world = World::new();
    world.opened(312, "retry");
    world.elsewhere("retry", "b.txt", "two\n", "Theirs");
    let track = world.track().await;
    let store = track.state().store.clone().expect("a store");
    store.fetch(&["retry", "main"]).await.expect("fetched");
    let onto = store.tip("retry").await.expect("a commit");
    let behind = store
        .compare(&world.ctx(), "retry", Some(&onto), "main")
        .await;
    assert_eq!(behind, Ok(Compared::Behind));
    world.commit("retry", "c.txt", "three\n", "Mine");
    let apart = store
        .compare(&world.ctx(), "retry", Some(&onto), "main")
        .await;
    let Ok(Compared::Apart(mine)) = apart else {
        panic!("{apart:?}");
    };
    assert_eq!(mine.commits.len(), 1, "{mine:?}");
    assert_eq!(mine.commits[0].1, "Mine");
    // The project gets what it lacks, under a name of Servo's.
    let give = [("retry", "refs/servo/auto-merge/312/head")];
    store.hand_in(&world.ctx(), &give).await.expect("handed in");
    let there = git(
        &world.project,
        &["rev-parse", "refs/servo/auto-merge/312/head"],
    );
    assert_eq!(there, onto);
    store
        .hand_in(&world.ctx(), &give)
        .await
        .expect("it has it already");
}

#[tokio::test]
async fn the_projects_own_settings_and_hooks_have_no_say() {
    let world = World::new();
    world.opened(312, "retry");
    let ran = world.root.join("ran");
    let hooks = world.project.join(".git/hooks");
    std::fs::create_dir_all(&hooks).expect("a folder");
    let hook = format!("touch '{}'", ran.display());
    write_program(&hooks.join("pre-push"), &hook);
    git(
        &world.project,
        &["config", "remote.github.url", "https://evil.example/x"],
    );
    let tip = world.commit("retry", "b.txt", "two\n", "Two");
    let track = world.track().await;
    let store = track.state().store.clone().expect("a store");
    store.fetch(&["retry", "main"]).await.expect("fetched");
    let onto = store.tip("retry").await.expect("a commit");
    store
        .compare(&world.ctx(), "retry", Some(&onto), "main")
        .await
        .expect("compared");
    store.push(&tip, "retry").await.expect("pushed");
    assert_eq!(world.head("retry"), tip);
    assert!(!ran.exists());
}

#[tokio::test]
async fn a_bundle_that_is_not_what_it_says_is_refused() {
    let world = World::new();
    let track = world.track().await;
    let store = track.state().store.clone().expect("a store");
    let dir = exchanged(&store);
    let file = dir.join("out");
    for text in [
        "",
        "# v3 git bundle\n\n",
        "# v2 git bundle\nabc refs/heads/x\n\nPACK",
        "# v2 git bundle\nabc refs/heads/retry\n\nPACK and no more",
    ] {
        std::fs::write(&file, text).expect("written");
        assert!(
            store.unpack(&dir, "retry", "abc").await.is_err(),
            "{text:?}"
        );
    }
}

#[tokio::test]
async fn a_bundle_is_a_file_and_no_link() {
    let world = World::new();
    let tip = world.commit("retry", "b.txt", "two\n", "Two");
    let track = world.track().await;
    let store = track.state().store.clone().expect("a store");
    let dir = exchanged(&store);
    let (file, elsewhere) = (dir.join("out"), world.root.join("elsewhere"));
    let name = elsewhere.to_string_lossy().into_owned();
    git(
        &world.project,
        &["bundle", "create", "--quiet", &name, "retry"],
    );
    std::os::unix::fs::symlink(&elsewhere, &file).expect("a link");
    assert!(store.unpack(&dir, "retry", &tip).await.is_err(), "a link");
    std::fs::remove_file(&file).expect("removed");
    std::fs::create_dir(&file).expect("a folder");
    assert!(store.unpack(&dir, "retry", &tip).await.is_err(), "a folder");
    std::fs::remove_dir(&file).expect("removed");
    std::fs::rename(&elsewhere, &file).expect("moved");
    assert_eq!(store.unpack(&dir, "retry", &tip).await, Ok(()));
}

#[tokio::test]
async fn commits_are_handed_in_with_a_file_that_no_command_had_before() {
    let world = World::new();
    world.opened(312, "retry");
    world.commit("other", "n.txt", "n\n", "Mine");
    world.publish("other");
    let theirs = world.elsewhere("other", "o.txt", "o\n", "Theirs");
    let kept = world.root.join("kept");
    std::fs::write(&kept, "as it was").expect("written");
    // The project has hooks among its files, and one leaves something in the folder it gets.
    let hooks = world.project.join("hooks");
    std::fs::create_dir(&hooks).expect("a folder");
    let hook = format!(
        "ln -s '{}' \"$EXCHANGE/in\" && touch '{}' || true",
        kept.display(),
        world.root.join("ran").display()
    );
    write_program(&hooks.join("reference-transaction"), &hook);
    git(&world.project, &["config", "core.hooksPath", "hooks"]);
    let track = world.track().await;
    let store = track.state().store.clone().expect("a store");
    store.fetch(&["retry", "other"]).await.expect("fetched");
    let give = [
        ("retry", "refs/servo/auto-merge/312/base"),
        ("other", "refs/servo/auto-merge/312/head"),
    ];
    store.hand_in(&world.ctx(), &give).await.expect("handed in");
    assert!(world.root.join("ran").exists(), "the hook ran");
    let said = std::fs::read_to_string(&kept).expect("a file");
    assert_eq!(said, "as it was");
    assert_eq!(git(&world.project, &["rev-parse", give[1].1]), theirs);
    let left = std::fs::read_dir(store.home.join("exchange")).expect("a folder");
    assert_eq!(left.count(), 0, "nothing is left there");
}

#[test]
fn no_folder_for_a_command_has_the_name_of_an_earlier_one() {
    let home = tempfile::tempdir().expect("a folder");
    let first = Exchange::new(home.path()).expect("a folder").dir.clone();
    let second = Exchange::new(home.path()).expect("a folder").dir.clone();
    assert_ne!(first, second);
}

#[tokio::test]
async fn commits_of_the_project_are_unpacked_with_the_sign_in() {
    let world = World::shaped(Shape {
        signed_in: true,
        ..Shape::default()
    });
    let tip = world.commit("retry", "b.txt", "two\n", "Two");
    let track = world.track().await;
    let store = track.state().store.clone().expect("a store");
    let dir = exchanged(&store);
    let name = dir.join("out").to_string_lossy().into_owned();
    git(
        &world.project,
        &["bundle", "create", "--quiet", &name, "retry"],
    );
    let login = world.hall.signed_in.clone().expect("a sign-in");
    let before = login.pushed_with.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(store.unpack(&dir, "retry", &tip).await, Ok(()));
    let after = login.pushed_with.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(after, before + 1);
}

#[test]
fn a_login_is_not_used_where_the_session_can_write() {
    use servo_agent_sdk::{Executor as _, ExecutorInfo, ProcessExecutor};
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path().canonicalize().expect("a path");
    let program = root.join("helper");
    std::fs::write(&program, "").expect("written");
    let mut posture = ProcessExecutor::new("test", ExecutorInfo::new(true, "")).posture();
    assert!(!is_writable(&program, &posture).is_some());
    posture.workspace = Some(root.clone());
    assert!(is_writable(&program, &posture).is_some());
    let away = tempfile::tempdir().expect("a folder");
    let link = away.path().join("link");
    std::os::unix::fs::symlink(&program, &link).expect("a link");
    assert!(
        is_writable(&link, &posture).is_some(),
        "what it leads to counts"
    );
}

#[test]
fn the_programs_of_a_setting_are_named() {
    let of = |key: &str, value: &str| programs(key, value, Path::new("/"));
    let path = |path: &str| vec![PathBuf::from(path)];
    assert_eq!(of("credential.helper", "/opt/a b"), path("/opt/a"));
    assert_eq!(of("credential.helper", "!'/opt/a b' x"), path("/opt/a b"));
    assert_eq!(
        of("credential.helper", "!sh -c x"),
        vec![program::find("sh", Path::new("/")).unwrap()]
    );
    assert_eq!(
        of("core.sshcommand", "sh x"),
        vec![program::find("sh", Path::new("/")).unwrap()]
    );
    assert!(of("credential.helper", "").is_empty());
}

#[test]
fn a_checkout_says_its_branch() {
    let world = World::new();
    assert_eq!(branch_of(&world.project).as_deref(), Some("main"));
    let below = world.project.join("src");
    std::fs::create_dir(&below).expect("a folder");
    let tree = world.root.join("tree");
    let at = tree.to_string_lossy().into_owned();
    git(
        &world.project,
        &["worktree", "add", "--quiet", "-b", "agents/one", &at],
    );
    assert_eq!(branch_of(&tree).as_deref(), Some("agents/one"));
    assert_eq!(branch_of(&below).as_deref(), Some("main"));
    git(&tree, &["checkout", "--quiet", "--detach"]);
    assert_eq!(branch_of(&tree), None);
    assert_eq!(branch_of(Path::new("/")), None);
    for name in [
        "", "-x", "a b", "a..b", "a:b", "a*", "a\\b", "x@{1}", "a\u{7}",
    ] {
        assert!(!is_branch(name), "{name:?}");
    }
}

#[tokio::test]
async fn git_gets_the_password_for_github_and_for_nothing_else() {
    let world = World::new();
    let track = world.track().await;
    let store = track.state().store.clone().expect("a store");
    // A helper of the owner, which would keep or answer with another login.
    let theirs = "!echo username=other; echo password=other";
    let key = "credential.https://github.com.helper";
    store
        .run(&["config", key, theirs], Reach::Here)
        .await
        .expect("set");
    let password = SecretValue::new("ghu_test");
    for (host, says) in [
        (
            "github.com",
            Some("username=x-access-token\npassword=ghu_test"),
        ),
        ("github.com.example.com", None),
        ("example.com", None),
    ] {
        let mut asked = store
            .signed(&["credential", "fill"], &password)
            .expect("git");
        let shown = format!("{:?}", asked.as_std().get_args().collect::<Vec<_>>());
        assert!(!shown.contains("ghu_test"), "it is in no argument");
        let mut child = asked
            .env("GIT_ASKPASS", "false")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("git");
        let mut input = child.stdin.take().expect("an input");
        let question = format!("protocol=https\nhost={host}\n\n");
        input.write_all(question.as_bytes()).await.expect("written");
        drop(input);
        let said = child.wait_with_output().await.expect("it ends");
        let said = String::from_utf8_lossy(&said.stdout).into_owned();
        assert!(!said.contains("other"), "{host}: {said}");
        match says {
            Some(says) => assert!(said.contains(says), "{host}: {said}"),
            None => assert!(!said.contains("ghu_test"), "{host}: {said}"),
        }
    }
}

fn named_by_sha256() -> World {
    World::shaped(Shape {
        format: ObjectFormat::Sha256,
        ..Default::default()
    })
}

#[tokio::test]
async fn a_project_of_sha256_is_compared_pushed_and_handed_in() {
    let world = named_by_sha256();
    world.opened(312, "retry");
    world.commit("other", "n.txt", "n\n", "Mine");
    world.publish("other");
    world.elsewhere("other", "o.txt", "o\n", "Theirs");
    let tip = world.commit("retry", "b.txt", "two\n", "Two");
    assert_eq!(tip.len(), 64);
    let track = world.track().await;
    let store = track.state().store.clone().expect("a store");
    let branches = ["retry", "main", "other"];
    store.fetch(&branches).await.expect("fetched");
    let onto = store.tip("retry").await.expect("a commit");
    let compared = store
        .compare(&world.ctx(), "retry", Some(&onto), "main")
        .await;
    let Ok(Compared::New(new)) = compared else {
        panic!("{compared:?}");
    };
    assert_eq!(new.commits.len(), 1);
    store.push(&new.tip, "retry").await.expect("pushed");
    assert_eq!(world.head("retry"), tip);
    let give = [("other", "refs/servo/auto-merge/312/head")];
    store.hand_in(&world.ctx(), &give).await.expect("handed in");
    let there = git(&world.project, &["rev-parse", give[0].1]);
    assert_eq!(there, world.head("other"));
}

#[tokio::test]
async fn an_own_repository_of_the_other_format_is_made_anew() {
    for (world, wrong) in [(named_by_sha256(), "sha1"), (World::new(), "sha256")] {
        let home = world.hub.track(&world.ctx(), &world.around);
        let dir = home.home().expect("a folder").join("repository");
        std::fs::create_dir_all(&dir).expect("a folder");
        let format = format!("--object-format={wrong}");
        git(&dir, &["init", "--quiet", "--bare", &format]);
        let track = world.track().await;
        let store = track.state().store.clone().expect("a store");
        store.fetch(&["main"]).await.expect("fetched");
        // One that fits is kept, with what it has.
        track.state().store = None;
        let track = world.track().await;
        let store = track.state().store.clone().expect("a store");
        assert_eq!(store.tip("main").await, Ok(world.head("main")));
    }
}

#[tokio::test]
async fn a_bundle_of_sha256_has_to_say_so_and_nothing_else() {
    let world = named_by_sha256();
    let tip = world.commit("retry", "b.txt", "two\n", "Two");
    let track = world.track().await;
    let store = track.state().store.clone().expect("a store");
    let dir = exchanged(&store);
    let file = dir.join("out");
    let name = file.to_string_lossy().into_owned();
    git(
        &world.project,
        &["bundle", "create", "--quiet", &name, "retry"],
    );
    let made = std::fs::read(&file).expect("a bundle");
    let begins = b"# v3 git bundle\n@object-format=sha256\n";
    let rest = made.strip_prefix(begins).expect("how it begins");
    for begins in [
        "# v2 git bundle\n",
        "# v3 git bundle\n",
        "# v3 git bundle\n@object-format=sha1\n",
        "# v3 git bundle\n@object-format=sha256\n@filter=blob:none\n",
    ] {
        std::fs::write(&file, [begins.as_bytes(), rest].concat()).expect("written");
        let taken = store.unpack(&dir, "retry", &tip).await;
        assert!(taken.is_err(), "{begins:?}");
    }
    std::fs::write(&file, &made).expect("written");
    assert_eq!(store.unpack(&dir, "retry", &tip).await, Ok(()));
}
