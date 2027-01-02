use std::os::unix::fs::symlink;
use std::process::Command;

use super::*;

struct Project {
    dir: tempfile::TempDir,
}

impl Project {
    fn with(files: &[(&str, &str)]) -> Self {
        let project = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        for (path, text) in files {
            project.write(path, text);
        }
        project
    }

    fn write(&self, path: &str, bytes: impl AsRef<[u8]>) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn path(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    fn browse(&self) -> Browse {
        self.without(&[])
    }

    fn without(&self, denied: &[&str]) -> Browse {
        let denied = denied.iter().map(|path| self.path(path)).collect();
        Browse::new(self.dir.path(), denied).unwrap()
    }
}

fn names(entries: &[FileEntry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.name.as_str()).collect()
}

#[test]
fn a_folder_is_listed_with_its_folders_first() {
    let project = Project::with(&[
        ("b.txt", "four"),
        ("A.txt", ""),
        ("z/in.txt", ""),
        (".env", ""),
    ]);
    symlink("/etc", project.path("link")).unwrap();
    let (entries, more) = project.browse().list("", None).unwrap();
    assert_eq!(names(&entries), ["z", ".env", "A.txt", "b.txt", "link"]);
    assert!(!more);
    assert_eq!(entries[0].bytes, None);
    assert_eq!(entries[3].bytes, Some(4));
    assert_eq!(entries[4].kind, EntryKind::Link);
}

#[test]
fn a_large_folder_comes_in_pages() {
    let project = Project::with(&[]);
    for number in 0..PAGE + 2 {
        project.write(&format!("{number:05}"), "");
    }
    let browse = project.browse();
    let (first, more) = browse.list("", None).unwrap();
    assert_eq!((first.len(), more), (PAGE, true));
    let (rest, more) = browse.list("", Some(&first[PAGE - 1].name)).unwrap();
    assert_eq!(names(&rest), ["01000", "01001"]);
    assert!(!more);
    let gone = browse.list("", Some("gone")).unwrap_err();
    assert!(matches!(gone, BrowseError::Missing(_)));
}

#[test]
fn no_path_leads_out_of_the_project() {
    let outside = Project::with(&[("secret.txt", "s3cret")]);
    let project = Project::with(&[("in/a.txt", "a")]);
    symlink(outside.dir.path(), project.path("out")).unwrap();
    symlink(outside.path("secret.txt"), project.path("in/secret")).unwrap();
    let browse = project.browse();
    for path in [
        "../x",
        "in/../../x",
        "/etc/passwd",
        "in//a.txt",
        "in/./a.txt",
        ".",
        "in/",
        "a\0b",
    ] {
        let refused = browse.read(path).unwrap_err();
        assert!(
            matches!(refused, BrowseError::Path(_)),
            "{path:?}: {refused}"
        );
    }
    for path in ["out/secret.txt", "in/secret", "out"] {
        let refused = browse.read(path).unwrap_err();
        assert!(
            matches!(refused, BrowseError::Missing(_)),
            "{path}: {refused}"
        );
    }
    assert!(browse.list("out", None).is_err());
    assert_eq!(browse.stamp("in/secret"), None);
}

#[test]
fn what_is_kept_from_being_read_is_named_and_nothing_more() {
    let project = Project::with(&[("keys/id", "s3cret"), ("notes", "s3cret"), ("other", "")]);
    fs::hard_link(project.path("notes"), project.path("same")).unwrap();
    let browse = project.without(&["keys", "notes"]);
    let (entries, _) = browse.list("", None).unwrap();
    let denied: Vec<&str> = entries
        .iter()
        .filter(|entry| entry.denied)
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(denied, ["keys", "notes", "same"]);
    for path in ["keys/id", "notes", "same"] {
        let refused = browse.read(path).unwrap_err();
        assert!(
            matches!(refused, BrowseError::Denied(_)),
            "{path}: {refused}"
        );
    }
    assert!(matches!(
        browse.list("keys", None),
        Err(BrowseError::Denied(_))
    ));
    assert_eq!(browse.stamp("keys/id"), None);
    assert_eq!(browse.find("s", true, true).paths, ["same"]);
}

/// One that is kept from being read as a whole is no project either.
#[test]
fn a_folder_inside_one_that_is_kept_cannot_be_opened() {
    let project = Project::with(&[("keys/deep/id", "")]);
    let opened = Browse::new(&project.path("keys/deep"), vec![project.path("keys")]);
    assert!(matches!(opened, Err(BrowseError::Denied(_))));
}

/// Git itself says which it ignores, so the two cannot differ unseen.
#[test]
fn what_git_ignores_is_marked() {
    let files = [
        ".gitignore",
        "a.log",
        "kept.log",
        "build/x",
        "docs/build",
        "docs/kept.log",
        "docs/notes.tmp",
        "docs/sub/.gitignore",
        "docs/sub/notes.tmp",
        "docs/sub/deep/z.log",
        "only/here",
        "secret-by-exclude",
        "with space",
    ];
    let project = Project::with(&files.map(|file| (file, "")));
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(project.dir.path())
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    git(&["init", "-q"]);
    project.write(
        ".gitignore",
        "*.log\n!kept.log\n/build/\nbuild/\n*.tmp\nonly/\n",
    );
    project.write("docs/sub/.gitignore", "!*.tmp\n!z.log\n");
    project.write(".git/info/exclude", "secret-by-exclude\n");
    let browse = project.browse();
    for file in files {
        let (folder, name) = file.rsplit_once('/').unwrap_or(("", file));
        let (entries, _) = browse.list(folder, None).unwrap();
        let entry = entries.iter().find(|entry| entry.name == name).unwrap();
        let said = git(&["check-ignore", "--no-index", file]);
        assert_eq!(entry.ignored, !said.is_empty(), "{file}");
    }
    let (inside, _) = browse.list(".git", None).unwrap();
    assert!(inside.iter().all(|entry| entry.ignored));
}

#[test]
fn a_file_is_read_as_what_it_is() {
    let project = Project::with(&[("text", "one\ntwo\n"), ("empty", "")]);
    project.write("binary", b"\xff\xfe\x00");
    project.write("zero", b"a\0b");
    project.write("picture", b"\x89PNG\r\n\x1a\nrest");
    let large = usize::try_from(TEXT_MOST).unwrap();
    project.write("most", vec![b'a'; large]);
    project.write("large", vec![b'a'; large + 1]);
    let mut picture = b"\x89PNG\r\n\x1a\n".to_vec();
    picture.resize(large + 10, 0);
    project.write("large-picture", &picture);
    let browse = project.browse();
    let text = browse.read("text").unwrap();
    assert_eq!(text.text.as_deref(), Some("one\ntwo\n"));
    assert_eq!((text.lines, text.bytes), (Some(2), 8));
    let hash = sha256_hex(b"one\ntwo\n");
    assert_eq!(text.sha256.as_deref(), Some(hash.as_str()));
    assert_eq!(browse.read("empty").unwrap().text.as_deref(), Some(""));
    let kind = |path: &str| browse.read(path).unwrap().kind;
    assert_eq!(kind("binary"), ContentKind::Other);
    assert_eq!(kind("zero"), ContentKind::Other);
    assert_eq!(kind("most"), ContentKind::Text);
    assert_eq!(kind("large"), ContentKind::Large);
    assert_eq!(kind("large-picture"), ContentKind::Picture);
    let picture = browse.read("picture").unwrap();
    assert_eq!(picture.media_type.as_deref(), Some("image/png"));
    assert_eq!(picture.data_b64.as_deref(), Some("iVBORw0KGgpyZXN0"));
    assert!(matches!(browse.read(""), Err(BrowseError::Kind(_))));
}

/// Opening a pipe to read it waits for somebody who writes.
#[test]
fn a_pipe_holds_nothing_up() {
    let project = Project::with(&[]);
    nix::unistd::mkfifo(&project.path("pipe"), Mode::S_IRWXU).unwrap();
    let browse = project.browse();
    assert!(matches!(browse.read("pipe"), Err(BrowseError::Kind(_))));
    let (entries, _) = browse.list("", None).unwrap();
    assert_eq!(entries[0].kind, EntryKind::Other);
}

#[test]
fn a_change_is_seen_in_the_stamp() {
    let project = Project::with(&[("a", "one"), ("in/b", "")]);
    let browse = project.browse();
    let (file, folder) = (browse.stamp("a"), browse.stamp("in"));
    assert!(file.is_some() && folder.is_some());
    assert_eq!(browse.stamp("a"), file);
    project.write("a", "three");
    fs::remove_file(project.path("in/b")).unwrap();
    assert_ne!(browse.stamp("a"), file);
    assert_ne!(browse.stamp("in"), folder);
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nand more";

#[test]
fn a_message_takes_a_file_from_wherever_its_owner_has_it() {
    let project = Project::with(&[("in/src/a.rs", "one\ntwo\n")]);
    project.write("in/shot.png", PNG);
    project.write("out/shot.png", PNG);
    project.write("out/paper.pdf", b"%PDF-1.7\n");
    symlink("src/a.rs", project.path("in/link")).unwrap();
    let browse = Browse::new(&project.path("in"), Vec::new()).unwrap();

    let text = browse.attach("src/a.rs", None).unwrap();
    assert_eq!((&*text.name, &*text.path), ("a.rs", "src/a.rs"));
    assert_eq!(text.content.kind, ContentKind::Text);
    assert_eq!(text.content.text.as_deref(), Some("one\ntwo\n"));
    let link = browse.attach("link", None).unwrap();
    assert_eq!(link.path, "src/a.rs", "it is named as what it leads to");
    let whole = project.path("in/shot.png");
    let inside = browse.attach(whole.to_str().unwrap(), None).unwrap();
    assert_eq!(inside.path, "shot.png");

    project.write("out/notes.txt", b"mine");
    let outside = project.path("out/shot.png").canonicalize().unwrap();
    let picture = browse.attach(outside.to_str().unwrap(), None).unwrap();
    assert_eq!(picture.path, outside.to_str().unwrap());
    assert_eq!(picture.content.kind, ContentKind::Picture);
    assert_eq!(picture.content.media_type.as_deref(), Some("image/png"));
    let at_home = browse.attach("~/shot.png", Some(&project.path("out")));
    assert_eq!(at_home.unwrap(), picture);
    let notes = browse.attach("~/notes.txt", Some(&project.path("out")));
    let notes = notes.unwrap();
    let whole = project.path("out/notes.txt").canonicalize().unwrap();
    assert_eq!(notes.path, whole.to_str().unwrap());
    assert_eq!(notes.content.text.as_deref(), Some("mine"));
    let paper = browse
        .attach("~/paper.pdf", Some(&project.path("out")))
        .unwrap();
    assert_eq!(paper.content.kind, ContentKind::Other);
    assert_eq!(paper.content.media_type.as_deref(), Some("application/pdf"));
    assert!(paper.content.data_b64.is_some());
}

#[test]
fn what_no_message_carries_is_refused_with_the_reason() {
    let project = Project::with(&[("in/a", ""), ("out/a", ""), ("in/key", "s")]);
    project.write("in/tool", b"\x7fELF\0\0");
    project.write("in/long.txt", "a".repeat(256 * 1024 + 1));
    let huge = fs::File::create(project.path("in/huge.png")).unwrap();
    std::io::Write::write_all(&mut &huge, PNG).unwrap();
    huge.set_len(PICTURE_MOST + 1).unwrap();
    symlink(project.path("in/key"), project.path("out/way")).unwrap();
    let browse = Browse::new(&project.path("in"), vec![project.path("in/key")]).unwrap();
    let said = |path: &str| {
        let refused = browse.attach(path, Some(&project.path("out")));
        let refused = RpcError::from(refused.expect_err(path));
        let hint = refused.data.and_then(|data| data.hint);
        assert!(hint.is_some_and(|hint| !hint.is_empty()), "{path}");
        refused.message
    };
    assert!(said(".").contains("is a folder"));
    assert!(said("tool").contains("tool is neither text"));
    assert!(said("long.txt").contains("long.txt is 257 KiB, and a message takes at most 256 KiB"));
    assert!(said("huge.png").contains("huge.png"));
    for kept in ["key", "~/way"] {
        let refused = browse.attach(kept, Some(&project.path("out"))).unwrap_err();
        assert!(matches!(refused, BrowseError::Denied(_)), "{refused}");
    }
    let gone = browse.attach("gone", None).unwrap_err();
    assert!(matches!(gone, BrowseError::Missing(_)));
    let homeless = browse.attach("~/notes.txt", None).unwrap_err();
    assert!(matches!(homeless, BrowseError::Missing(_)));
}

#[test]
fn a_text_is_saved_while_the_file_is_as_it_was_read() {
    use std::os::unix::fs::PermissionsExt as _;
    let project = Project::with(&[("bin/run.sh", "one\n"), ("key.pem", "s3cret")]);
    let script = project.path("bin/run.sh");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    symlink(&script, project.path("link")).unwrap();
    symlink("nowhere", project.path("loose")).unwrap();
    let browse = project.without(&["key.pem", "later.pem"]);
    let hash = |path: &str| browse.read(path).unwrap().sha256.unwrap();
    let first = hash("bin/run.sh");
    let second = browse.write("bin/run.sh", "two\n", Some(&first)).unwrap();
    assert_eq!(second, hash("bin/run.sh"));
    assert_eq!(fs::read_to_string(&script).unwrap(), "two\n");
    let mode = fs::metadata(&script).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);

    // It is another one than the one that was edited, or there is one after all.
    for was in [Some(first.as_str()), None] {
        let refused = browse.write("bin/run.sh", "three\n", was);
        assert!(matches!(refused, Err(BrowseError::Changed(_))));
    }
    browse.write("bin/new", "new", None).unwrap();
    let gone = browse.write("bin/gone", "x", Some(&first));
    assert!(matches!(gone, Err(BrowseError::Changed(_))));

    for path in ["key.pem", "later.pem"] {
        let refused = browse.write(path, "x", None);
        assert!(matches!(refused, Err(BrowseError::Denied(_))), "{path}");
    }
    for path in ["link", "loose", "bin", "", "../out", "bin/../out"] {
        browse.write(path, "x", None).expect_err(path);
    }
    browse
        .write("nothing/here", "x", None)
        .expect_err("no folder");
    browse.write("bin/zero", "a\0b", None).expect_err("no text");
    assert_eq!(fs::read_to_string(&script).unwrap(), "two\n");
    assert_eq!(
        fs::read_to_string(project.path("key.pem")).unwrap(),
        "s3cret"
    );
    // Nothing is left of what was refused.
    let (left, _) = browse.list("bin", None).unwrap();
    assert_eq!(names(&left), ["new", "run.sh"]);
}

#[test]
fn files_are_found_by_name_also_hidden_and_ignored_ones() {
    let project = Project::with(&[
        (".gitignore", "/build/\n*.log\n.env.local\n"),
        (".git/note", "ref"),
        (".github/note.yml", ""),
        (".env.local", ""),
        ("notes/a.rs", ""),
        ("src/a \"note\".rs", ""),
        ("src/note.log", ""),
        ("build/deep/note.o", ""),
        ("keys/note", "s3cret"),
    ]);
    symlink("/etc", project.path("build/note-link")).unwrap();
    let browse = project.without(&["keys"]);
    assert_eq!(
        browse.find("note", false, false).paths,
        ["notes/", "notes/a.rs"]
    );
    let own = [".github/note.yml", "src/a \"note\".rs", "notes/a.rs"];
    let found = browse.find("note", true, false);
    assert_eq!(
        (&found.paths[..], &found.ignored[..]),
        (&own.map(str::to_owned)[..], &[][..])
    );
    let ignored = ["build/deep/note.o", "src/note.log"];
    let found = browse.find("note", true, true);
    assert_eq!(found.paths, [&own[..], &ignored[..]].concat());
    assert_eq!(found.ignored, ignored);
    // What was looked at with the ignored ones doesn't bring them back.
    assert_eq!(browse.find("note.", true, false).ignored, [""; 0]);
    assert_eq!(browse.find(".ENV", true, true).ignored, [".env.local"]);
}

/// A folder of a repository goes by the rules of the whole repository, and the listing and
/// both searches say the same of each entry.
#[test]
fn a_folder_of_a_repository_is_searched_by_the_rules_above_it() {
    let project = Project::with(&[
        (".git/info/exclude", "local\n"),
        (".gitignore", "dist/\n"),
        ("packages/app/.ignore", "vendor\n"),
        ("packages/app/dist/note.js", ""),
        ("packages/app/local/note", ""),
        ("packages/app/vendor/note", ""),
    ]);
    let browse = Browse::new(&project.path("packages/app"), Vec::new()).unwrap();
    let (entries, _) = browse.list("", None).unwrap();
    let marked: Vec<_> = entries
        .iter()
        .filter(|entry| entry.ignored)
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(marked, ["dist", "local"]);
    for by_name in [false, true] {
        let mut found = browse.find("note", by_name, true);
        // The two searches rank in ways of their own.
        found.ignored.sort_unstable();
        assert_eq!(found.ignored, ["dist/note.js", "local/note"], "{by_name}");
        assert_eq!(found.paths[0], "vendor/note", "{by_name}");
    }
}

#[test]
fn a_linked_worktree_goes_by_what_its_repository_does_not_share() {
    let project = Project::with(&[
        ("main/.git/info/exclude", "local\n"),
        ("main/.git/worktrees/side/commondir", "../..\n"),
        ("side/local", ""),
    ]);
    let admin = project.path("main/.git/worktrees/side");
    project.write("side/.git", format!("gitdir: {}\n", admin.display()));
    let browse = Browse::new(&project.path("side"), Vec::new()).unwrap();
    assert_eq!(browse.find("local", false, true).ignored, ["local"]);
}

/// Or everything in it would be ignored.
#[test]
fn a_folder_that_the_repository_around_it_ignores_goes_by_its_own_rules() {
    let project = Project::with(&[
        (".git/HEAD", ""),
        (".gitignore", "*\n"),
        ("work/app/.gitignore", "*.log\n"),
        ("work/app/note", ""),
        ("work/app/note.log", ""),
    ]);
    let browse = Browse::new(&project.path("work/app"), Vec::new()).unwrap();
    let found = browse.find("note", false, true);
    assert_eq!(found.ignored, ["note.log"]);
    assert_eq!(found.paths, ["note", "note.log"]);
}

#[test]
fn a_file_is_known_by_its_path_and_by_the_end_of_it() {
    let project = Project::with(&[
        ("src/ui/page.ts", ""),
        ("src/model/page.ts", ""),
        ("src/model/other-page.ts", ""),
        ("src/secret.ts", ""),
        ("built/only.ts", ""),
        (".gitignore", "built/\n"),
    ]);
    fs::create_dir(project.path(".git")).unwrap();
    symlink("/etc", project.path("link")).unwrap();
    let browse = project.without(&["src/secret.ts"]);
    assert_eq!(browse.kind("src/ui/page.ts"), Some(EntryKind::File));
    assert_eq!(browse.kind("src/ui"), Some(EntryKind::Folder));
    for no in ["src/secret.ts", "link", "link/hosts", "../other", "no/such"] {
        assert_eq!(browse.kind(no), None, "{no}");
    }
    let ends = [
        "ui/page.ts",
        "page.ts",
        "other-page.ts",
        "secret.ts",
        "only.ts",
        "ui",
    ];
    assert_eq!(
        browse.ending(&ends),
        [
            Some("src/ui/page.ts".to_owned()),
            None,
            Some("src/model/other-page.ts".to_owned()),
            None,
            None,
            None,
        ]
    );
    assert!(browse.ending(&[]).is_empty());
}

#[test]
fn a_file_is_not_called_the_only_one_when_some_were_not_looked_at() {
    let project = Project::with(&[("a/page.ts", "")]);
    fs::create_dir(project.path("many")).unwrap();
    for n in 0..crate::names::index::SCAN_LIMIT {
        fs::File::create(project.path(&format!("many/{n}"))).unwrap();
    }
    assert_eq!(project.browse().ending(&["page.ts"]), [None]);
    assert_eq!(project.browse().kind("a/page.ts"), Some(EntryKind::File));
}

#[test]
fn a_file_comes_in_parts_while_it_stays_the_same() {
    use base64::Engine as _;
    let most = BLOB_PART_MOST;
    let whole: Vec<u8> = (0..most + 5).map(|at| (at % 251) as u8).collect();
    let project = Project::with(&[("kept", "secret"), ("folder/in", "")]);
    project.write("film.mp4", &whole);
    let browse = project.without(&["kept"]);
    let bytes = |part: &FilePart| {
        let read = base64::engine::general_purpose::STANDARD.decode(&part.data_b64);
        read.unwrap()
    };

    let first = browse.part("film.mp4", 0, u64::MAX, None).unwrap();
    assert_eq!(first.bytes, whole.len() as u64);
    assert_eq!(bytes(&first), whole[..most]);
    let version = Some(first.version.as_str());
    let rest = browse.part("film.mp4", most as u64, 100, version).unwrap();
    assert_eq!(bytes(&rest), whole[most..]);
    let some = browse.part("film.mp4", 3, 4, version).unwrap();
    assert_eq!(bytes(&some), whole[3..7]);
    let after = browse.part("film.mp4", u64::MAX / 4, 4, version).unwrap();
    assert_eq!(bytes(&after), b"");

    project.write("film.mp4", "another one");
    let refused = browse.part("film.mp4", 0, 4, version).unwrap_err();
    assert!(matches!(refused, BrowseError::Changed(_)), "{refused}");
    let refused = browse.part("kept", 0, 4, None).unwrap_err();
    assert!(matches!(refused, BrowseError::Denied(_)), "{refused}");
    let refused = browse.part("folder", 0, 4, None).unwrap_err();
    assert!(matches!(refused, BrowseError::Kind(_)), "{refused}");
    let refused = browse.part("../film.mp4", 0, 4, None).unwrap_err();
    assert!(matches!(refused, BrowseError::Path(_)), "{refused}");
}
