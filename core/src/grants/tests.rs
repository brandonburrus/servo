use super::*;
use std::os::unix::fs::PermissionsExt as _;

fn store() -> (tempfile::TempDir, GrantsStore, PathBuf) {
    let dir = tempfile::tempdir().expect("a temp dir");
    let home = dir.path().join("servo-home");
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).expect("a project");
    (dir, GrantsStore::at(&home), project)
}

#[test]
fn a_port_is_kept_by_project_root_and_unknown_fields_survive() {
    let (_dir, store, project) = store();
    store.add_listen(&project, 5173).expect("add");
    store.add_listen(&project, 3000).expect("add");
    assert_eq!(store.listen(&project), vec![5173, 3000]);
    assert_eq!(
        store.listen(std::path::Path::new("/elsewhere")),
        Vec::<u16>::new()
    );

    let bytes = std::fs::read(store.path()).expect("the file");
    let mut document: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    document["projects"][root_key(&project)]["later"] = serde_json::json!({"example.com": "allow"});
    std::fs::write(store.path(), serde_json::to_vec(&document).unwrap()).unwrap();
    store.add_listen(&project, 4000).expect("add");
    let after: serde_json::Value =
        serde_json::from_slice(&std::fs::read(store.path()).unwrap()).unwrap();
    assert_eq!(
        after["projects"][root_key(&project)]["later"]["example.com"],
        "allow"
    );
    assert_eq!(store.listen(&project), vec![5173, 3000, 4000]);
}

#[test]
fn a_site_is_kept_beside_the_ports_until_it_is_forgotten() {
    let (_dir, store, project) = store();
    store.add_listen(&project, 5173).expect("add");
    for site in ["a.example", "localhost:3000", "a.example"] {
        store.add_site(&project, site).expect("add");
    }
    assert_eq!(store.sites(&project), ["a.example", "localhost:3000"]);
    assert_eq!(store.listen(&project), [5173]);
    let home = store.path().parent().expect("a folder");
    let dated = granted_sites(home).remove(0).1;
    assert!(
        dated
            .iter()
            .all(|it| it.since.as_ref().is_some_and(|at| at.contains('T')))
    );
    store.forget_site(&project, "a.example").expect("forget");
    store.forget_site(&project, "b.example").expect("nothing");
    assert_eq!(granted_sites(home).remove(0).1, [dated[1].clone()]);

    // One from before the dates has none, also once another comes to it.
    let text = fs::read_to_string(store.path()).expect("read");
    let old = text.replace("site_dates", "forgotten_dates");
    fs::write(store.path(), old).expect("write");
    store.add_site(&project, "c.example").expect("add");
    let dated = granted_sites(home).remove(0).1;
    assert_eq!(dated[0].since, None);
    assert!(dated[1].since.is_some());
}

#[test]
fn forgetting_one_port_leaves_the_others_and_all_clears_them() {
    let (_dir, store, project) = store();
    for port in [5173, 3000] {
        store.add_listen(&project, port).expect("add");
    }
    store.forget_listen(&project, Some(5173)).expect("forget");
    assert_eq!(store.listen(&project), vec![3000]);
    store.forget_listen(&project, None).expect("forget all");
    assert!(store.listen(&project).is_empty());
}

#[test]
fn an_unreadable_file_grants_nothing_and_is_not_overwritten() {
    let (_dir, store, project) = store();
    std::fs::create_dir_all(store.path().parent().unwrap()).unwrap();
    std::fs::write(store.path(), b"{not json").unwrap();
    assert_eq!(store.listen(&project), Vec::<u16>::new());
    let error = store.add_listen(&project, 5173).expect_err("refused");
    assert!(error.contains("not valid JSON"), "{error}");
    assert_eq!(std::fs::read(store.path()).unwrap(), b"{not json");
}

#[test]
fn the_file_and_lock_are_owner_only() {
    let (_dir, store, project) = store();
    store.add_listen(&project, 5173).expect("add");
    #[cfg(unix)]
    {
        let mode = std::fs::metadata(store.path())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
        let lock = lock_beside(store.path());
        let mode = std::fs::metadata(lock).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
    }
}

#[test]
fn an_unknown_version_grants_nothing_and_is_not_overwritten() {
    let (_dir, store, project) = store();
    std::fs::create_dir_all(store.path().parent().unwrap()).unwrap();
    let text = r#"{"version": 2, "projects": {}}"#;
    std::fs::write(store.path(), text).unwrap();
    assert!(store.listen(&project).is_empty());
    let error = store
        .add_listen(&project, 5173)
        .expect_err("unknown version");
    assert!(error.contains("version"), "{error}");
    assert_eq!(std::fs::read_to_string(store.path()).unwrap(), text);
}

#[test]
fn the_owners_word_on_a_program_is_kept_for_its_project() {
    let home = tempfile::tempdir().unwrap();
    let (shop, blog) = (home.path().join("shop"), home.path().join("blog"));
    let grants = ProgramGrants::at(home.path());
    let (claude, codex) = (AgentProgram::ClaudeCode, AgentProgram::Codex);
    assert_eq!(grants.allowed(&shop, claude), None);

    grants.allow(&shop, claude, ProgramPlace::Folder).unwrap();
    grants.allow(&shop, codex, ProgramPlace::Folder).unwrap();
    // The last word counts, and what was said of the other stays.
    grants.allow(&shop, claude, ProgramPlace::Worktree).unwrap();
    assert_eq!(grants.allowed(&shop, claude), Some(ProgramPlace::Worktree));
    assert_eq!(grants.allowed(&shop, codex), Some(ProgramPlace::Folder));
    assert_eq!(grants.allowed(&blog, claude), None);
}

/// A file that cannot be read allows nothing, and is not written over.
#[test]
fn a_broken_file_lets_no_program_work() {
    let home = tempfile::tempdir().unwrap();
    let grants = ProgramGrants::at(home.path());
    let program = AgentProgram::Codex;
    grants
        .allow(home.path(), program, ProgramPlace::Folder)
        .unwrap();
    for broken in ["{", "[]", r#"{"version": 99}"#, r#"{"projects": []}"#] {
        std::fs::write(&grants.0.path, broken).unwrap();
        assert_eq!(grants.allowed(home.path(), program), None, "{broken}");
        let refused = grants.allow(home.path(), program, ProgramPlace::Folder);
        assert!(refused.is_err(), "{broken}");
        assert_eq!(std::fs::read_to_string(&grants.0.path).unwrap(), broken);
    }
}

/// Why nothing was kept is said with the path that is in the way.
#[test]
fn what_keeps_the_owners_word_from_being_written_is_said() {
    let refused = |prepare: &dyn Fn(&Path)| {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        prepare(&home);
        let grants = ProgramGrants::at(&home);
        let program = AgentProgram::Codex;
        let kept = grants.allow(dir.path(), program, ProgramPlace::Folder);
        assert_eq!(grants.allowed(dir.path(), program), None);
        kept.unwrap_err()
    };
    let in_the_way = |path: PathBuf| std::fs::create_dir_all(path).unwrap();
    let file = |home: &Path| GrantsStore::at(home).path;

    let why = refused(&|home| std::fs::write(home, "a file").unwrap());
    assert!(
        why.contains("could not create the grants directory"),
        "{why}"
    );
    let why = refused(&|home| in_the_way(lock_beside(&file(home))));
    assert!(why.contains("could not open the grants lock"), "{why}");
    let why = refused(&|home| in_the_way(file(home)));
    assert!(why.contains("could not read"), "{why}");
    let why = refused(&|home| {
        in_the_way(home.to_path_buf());
        let root = root_key(home.parent().unwrap());
        let broken = json!({ "projects": { root: 3 } }).to_string();
        std::fs::write(file(home), broken).unwrap();
    });
    assert!(
        why.contains("a project entry that is not an object"),
        "{why}"
    );
}

#[test]
fn a_site_that_is_taken_back_leaves_the_others() {
    let (_dir, store, project) = store();
    let home = store.path.parent().unwrap();
    for site in ["https://a.example", "https://b.example"] {
        store.add_site(&project, site).unwrap();
    }
    forget_granted_site(home, &project, "https://a.example").unwrap();
    assert_eq!(store.sites(&project), ["https://b.example"]);
}
