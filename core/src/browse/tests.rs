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
    assert_eq!(browse.find("s"), ["same"].map(str::to_owned));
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
