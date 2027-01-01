use super::*;

/// The one name a text has, at `name`.
fn one(name: std::ops::Range<usize>) -> Vec<std::ops::Range<usize>> {
    vec![name]
}

/// `text` with the names in it, each looked for after the one before it.
fn typed(text: &str, names: &[&str]) -> (String, Vec<Range<usize>>) {
    let mut from = 0;
    let found = names.iter().map(|name| {
        let at = from + text[from..].find(name).expect("the text has the name");
        from = at + name.len();
        at..from
    });
    let found = found.collect();
    (text.to_owned(), found)
}

fn workspace() -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("a workspace");
    std::fs::create_dir_all(root.path().join("src")).expect("a directory");
    std::fs::write(root.path().join("src/main.rs"), "fn main() {}\n").expect("a file");
    std::fs::write(root.path().join("notes.txt"), "one\ntwo").expect("a file");
    std::fs::write(root.path().join("my notes.txt"), "spaced").expect("a file");
    root
}

/// What the model is sent for `text`, and what the person is told, one line for each
/// warning and one for its hint.
fn sent(root: &Path, protected: &[PathBuf], text: &str, names: &[&str]) -> (String, String) {
    let (text, expand) = typed(text, names);
    check(&text, &expand, &Skills::default()).expect("they are names");
    let folder = Folder {
        root: root.to_owned(),
        protected: protected.to_vec(),
    };
    let read = read(text, &[], &expand, &[], Vec::new(), &folder);
    let said = read
        .warning
        .map(|warning| format!("{}\n{}", warning.message, warning.hint));
    (read.text, said.unwrap_or_default())
}

/// A file named in a message follows it, once, in the order it was first named, and
/// the message itself is as typed.
#[test]
fn a_named_file_follows_the_message() {
    let root = workspace();
    let (text, said) = sent(
        root.path(),
        &[],
        "explain @src/main.rs and @notes.txt, then @src/main.rs again",
        &["@src/main.rs", "@notes.txt,", "@src/main.rs"],
    );
    assert_eq!(
        text,
        "explain @src/main.rs and @notes.txt, then @src/main.rs again\
         \n\n<file path=\"src/main.rs\">\nfn main() {}\n\n</file>\
         \n\n<file path=\"notes.txt\">\none\ntwo\n</file>"
    );
    assert_eq!(said, "");
}

/// A quoted path reads a file whose name has a space, and a sentence's
/// punctuation does not stop a file being found.
#[test]
fn a_quoted_path_and_a_trailing_full_stop_find_their_files() {
    let root = workspace();
    let (text, said) = sent(
        root.path(),
        &[],
        r#"read @"my notes.txt" and @notes.txt."#,
        &[r#"@"my notes.txt""#, "@notes.txt."],
    );
    assert!(text.contains(r#"<file path="my notes.txt">"#), "{text}");
    assert!(text.contains(r#"<file path="notes.txt">"#), "{text}");
    assert_eq!(said, "");
}

/// Whatever else in the text looks like a name was not typed as one.
#[test]
fn a_name_outside_the_ranges_is_left_alone() {
    let root = workspace();
    let line = "review @notes.txt and @src/main.rs";
    let (text, said) = sent(root.path(), &[], line, &["@src/main.rs"]);
    assert_eq!(text.matches("<file path=").count(), 1, "{text}");
    assert!(text.contains(r#"<file path="src/main.rs">"#), "{text}");
    assert_eq!(said, "");
    let (text, said) = sent(root.path(), &[], line, &[]);
    assert_eq!((text.as_str(), said.as_str()), (line, ""));
}

/// Why `name` was not read.
fn reason(root: &Path, protected: &[PathBuf], name: &str) -> String {
    let (text, said) = sent(root, protected, name, &[name]);
    assert_eq!(text, name, "nothing was read");
    let said = said.lines().next().expect("a warning");
    let start = format!("{name} was sent as typed: ");
    said.strip_prefix(&start).expect("a reason").to_owned()
}

/// A name that cannot be read is sent as the words it was, with the reason.
#[test]
fn what_cannot_be_read_says_why() {
    let root = workspace();
    let outside = tempfile::tempdir().expect("elsewhere");
    std::fs::write(outside.path().join("secret.txt"), "x").expect("a file");
    std::fs::write(root.path().join("blob.bin"), [0u8, 1, 2]).expect("a file");
    std::fs::write(root.path().join("latin.txt"), [0xff, 0xfe, b'a']).expect("a file");
    std::fs::write(root.path().join("big.txt"), vec![b'a'; 300 * 1024]).expect("a file");
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        outside.path().join("secret.txt"),
        root.path().join("link.txt"),
    )
    .expect("a link");
    let said = |name: &str| reason(root.path(), &[], name);

    assert_eq!(
        said("@nothing.txt"),
        "there is no such file in this workspace"
    );
    assert_eq!(said("@src"), "it is a directory");
    assert_eq!(said("@blob.bin"), "it is not a text file");
    assert_eq!(said("@latin.txt"), "it is not a text file");
    assert_eq!(
        said("@big.txt"),
        "it is 300 KiB and a mention reads at most 256 KiB"
    );
    assert_eq!(
        said(&format!("@{}", outside.path().join("secret.txt").display())),
        "it is outside this workspace"
    );
    let sibling = outside
        .path()
        .file_name()
        .expect("a name")
        .to_string_lossy();
    assert_eq!(
        said(&format!("@../{sibling}/secret.txt")),
        "it is outside this workspace"
    );
    #[cfg(unix)]
    assert_eq!(
        said("@link.txt"),
        "it is outside this workspace",
        "a link out of the workspace names nothing"
    );
    assert_eq!(
        reason(root.path(), &[root.path().join("src")], "@src/main.rs"),
        "the sandbox protects it"
    );
}

/// One unreadable name does not cost the others, and what is said of several is one
/// warning with a piece for each, as it was written.
#[test]
fn the_files_that_can_be_read_are_read_beside_the_ones_that_cannot() {
    let root = workspace();
    let line = "@nothing.txt then @notes.txt";
    let (text, said) = sent(root.path(), &[], line, &["@nothing.txt", "@notes.txt"]);
    assert_eq!(
        text,
        format!("{line}\n\n<file path=\"notes.txt\">\none\ntwo\n</file>")
    );
    let missing = "@nothing.txt was sent as typed: there is no such file in this workspace";
    let look = "check the path is relative to this workspace, or attach the file another way";
    assert_eq!(said, format!("{missing}\n{look}"));

    let line = "@nothing.txt, @src and @gone.txt";
    let (text, said) = sent(
        root.path(),
        &[],
        line,
        &["@nothing.txt", "@src", "@gone.txt"],
    );
    assert_eq!(text, line);
    assert_eq!(
        said,
        format!(
            "{missing}; @src was sent as typed: it is a directory; \
             @gone.txt was sent as typed: there is no such file in this workspace\n\
             {look}; mention a file inside the directory instead of the directory itself"
        ),
        "a step that helps with two of them is said once"
    );
}

/// A message does not name more than it can carry, though each file is small
/// enough on its own.
#[test]
fn a_message_cannot_name_more_than_the_limit_in_all() {
    let root = tempfile::tempdir().expect("a workspace");
    let names: Vec<String> = (0..5)
        .map(|n| {
            let path = root.path().join(format!("f{n}.txt"));
            std::fs::write(path, vec![b'a'; 250 * 1024]).expect("a file");
            format!("@f{n}.txt")
        })
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (text, said) = sent(root.path(), &[], &names.join(" "), &names);
    assert_eq!(text.matches("<file path=").count(), 4);
    assert!(said.starts_with("@f4.txt was sent as typed"), "{said}");
    assert!(said.contains("already over 1024 KiB"), "{said}");
}

/// A workspace that is gone reads nothing, and says so.
#[test]
fn nothing_is_read_from_a_workspace_that_is_gone() {
    let root = workspace();
    let gone = root.path().join("gone");
    assert_eq!(
        reason(&gone, &[], "@notes.txt"),
        "there is no such file in this workspace"
    );
}

/// What came over a connection or was written by a program is checked here.
#[test]
fn a_range_that_holds_no_name_is_refused() {
    let refused =
        |text: &str, expand: &[Range<usize>]| match check(text, expand, &Skills::default()) {
            Err(Error::Invalid(why)) => why,
            other => panic!("it is refused: {other:?}"),
        };
    let no_name = |text: &str, range: Range<usize>| {
        let said = refused(text, std::slice::from_ref(&range));
        let Range { start, end } = range;
        assert_eq!(
            said,
            format!("bytes {start} to {end} of the message hold no name to read")
        );
    };
    no_name("see @a", 4..7);
    no_name("see @a", 90..99);
    #[expect(clippy::reversed_empty_ranges, reason = "a client can send one")]
    no_name("see @a", 6..4);
    no_name("see @a", 4..4);
    no_name("see @é", 4..6);
    no_name("see @a", 0..3);
    no_name("see @a", 4..5);
    no_name("see /", 4..5);
    no_name("@a and b", 0..8);
    no_name("@\"a\nb\"", 0..6);
    no_name("@\"a\" b\"", 0..7);
    assert_eq!(
        refused("see @a.rs", &[4..9, 4..9]),
        "two names in the message overlap at byte 4"
    );
    assert_eq!(
        refused("see @a@b", &[4..8, 6..8]),
        "two names in the message overlap at byte 6"
    );
    check("see @a @é", &[4..6, 7..10], &Skills::default()).expect("these are names");
    check("nothing", &[], &Skills::default()).expect("a message need not name anything");
}

/// A log can be edited, and what reads a range out of it slices its text with it.
#[test]
fn only_the_names_a_stored_text_has_are_kept() {
    assert_eq!(held("see @a.rs", vec![4..9, 90..99]), one(4..9));
    assert_eq!(held("see @a.rs", vec![4..9, 4..9]), one(4..9));
    assert!(held("see it", one(4..6)).is_empty());
}

/// A secret that is taken out of a text moves what follows it.
#[test]
fn a_name_is_found_again_where_a_changed_text_has_it() {
    let (text, expand) = typed("key hunter2 @a.rs or @b.rs", &["@a.rs", "@b.rs"]);
    assert_eq!(moved(&text, &text, &expand), expand);
    let changed = "key [redacted] @a.rs or @b.rs\n[redacted 1 secret(s)]";
    assert_eq!(moved(&text, changed, &expand), [15..20, 24..29]);
    let changed = "key hunter2 @a.rs or @[redacted]";
    assert_eq!(
        moved(&text, changed, &expand),
        one(12..17),
        "the name is gone"
    );
    let (text, expand) = typed("bob@a.rs hunter2 @a.rs", &[" @a.rs"]);
    let expand = one(expand[0].start + 1..expand[0].end);
    assert_eq!(
        moved(&text, "bob@a.rs [redacted] @a.rs", &expand),
        one(20..25),
        "the middle of a word is no name"
    );
}

/// A file is opened once and everything is asked of what was opened: a link at
/// the end of the path is a swap and is not followed, a pipe is not waited on,
/// and a file that is not the one that was checked is refused.
#[cfg(unix)]
#[test]
fn a_file_swapped_after_it_was_checked_is_not_read() {
    use super::files::{Refused, same_file};
    let read = |path: &Path| super::files::read(path, 1024);

    // The path as `canonicalize` leaves it, which is how it is used: the
    // directories above the file are walked without following a link, and a
    // temporary directory may itself sit under one.
    let root = tempfile::TempDir::new_in(std::env::temp_dir().canonicalize().expect("a path"))
        .expect("a workspace");
    let outside = tempfile::tempdir().expect("elsewhere");
    let secret = outside.path().join("secret.txt");
    std::fs::write(&secret, "do not send").expect("a file");

    // What `canonicalize` answered a moment ago is now a link to the secret.
    let swapped = root.path().join("swapped.txt");
    std::os::unix::fs::symlink(&secret, &swapped).expect("a link");
    assert_eq!(read(&swapped).map(|_| ()), Err(Refused::Changed));

    // A link in a directory above the file is a swap as much as one at its end.
    let linked = root.path().join("linked");
    std::os::unix::fs::symlink(outside.path(), &linked).expect("a link");
    assert_eq!(
        read(&linked.join("secret.txt")).map(|_| ()),
        Err(Refused::Changed),
        "a directory swapped for a link is not walked through"
    );
    std::fs::create_dir(root.path().join("dir")).expect("a directory");
    std::fs::write(root.path().join("dir/ok.txt"), "fine").expect("a file");
    let (_, body) = read(&root.path().join("dir/ok.txt")).expect("a plain path is walked");
    assert_eq!(body, "fine");

    // A pipe is refused at once instead of holding the turn.
    let pipe = root.path().join("pipe");
    nix::unistd::mkfifo(&pipe, nix::sys::stat::Mode::S_IRWXU).expect("a fifo");
    assert_eq!(read(&pipe).map(|_| ()), Err(Refused::NotText));
    assert_eq!(reason(root.path(), &[], "@pipe"), "it is not a text file");

    // The file that was checked is not the one the path leads to now.
    let first = root.path().join("first.txt");
    std::fs::write(&first, "one").expect("a file");
    let (checked, _) = read(&first).expect("readable");
    assert!(same_file(&checked, &first));
    // The replacement exists before the original goes: a file written after a
    // removal can be given the freed inode number back (ext4 and tmpfs do), which
    // would make the two look like one.
    let second = root.path().join("second.txt");
    std::fs::write(&second, "two").expect("a file");
    std::fs::rename(&second, &first).expect("replaced");
    assert!(
        !same_file(&checked, &first),
        "another file of the same name"
    );
}

/// A file that is over the limit is refused by what was read as well as by what
/// its size said, and one exactly at it is read.
#[test]
fn the_limit_is_on_what_is_read() {
    let root = tempfile::tempdir().expect("a workspace");
    std::fs::write(root.path().join("edge.txt"), vec![b'a'; 256 * 1024]).expect("a file");
    std::fs::write(root.path().join("over.txt"), vec![b'a'; 256 * 1024 + 1]).expect("a file");
    let (_, said) = sent(root.path(), &[], "@edge.txt", &["@edge.txt"]);
    assert_eq!(said, "");
    assert_eq!(
        reason(root.path(), &[], "@over.txt"),
        "it is 257 KiB and a mention reads at most 256 KiB"
    );
}

/// A name that could close the attribute it is written in, or start another
/// row, is not carried, so a file cannot be made to forge what follows it.
#[cfg(unix)]
#[test]
fn a_name_that_could_break_the_block_is_refused() {
    let root = tempfile::tempdir().expect("a workspace");
    let refused = "its name has characters a mention cannot carry";
    for name in ["a\"b.txt", "a<b.txt", "a>b.txt"] {
        std::fs::write(root.path().join(name), "x").expect("a file");
        assert_eq!(reason(root.path(), &[], &format!("@{name}")), refused);
    }
    std::fs::write(root.path().join("a\nb.txt"), "x").expect("a file");
    std::os::unix::fs::symlink("a\nb.txt", root.path().join("link.txt")).expect("a link");
    assert_eq!(reason(root.path(), &[], "@link.txt"), refused);
    std::fs::write(root.path().join("fine.txt"), "x").expect("a file");
    let (_, said) = sent(root.path(), &[], "@fine.txt", &["@fine.txt"]);
    assert_eq!(said, "");
}

/// A plugin's names begin with `docs:`. It has one guide, one that is too large, and
/// fails for the rest.
struct Docs;

#[async_trait::async_trait]
impl servo_agent_plugin_sdk::NameSource for Docs {
    fn id(&self) -> &str {
        "docs"
    }

    fn holds(&self, name: &str, quoted: bool) -> bool {
        assert_ne!(name, "falls-over", "a source of names that falls over");
        !quoted && name.starts_with("docs:")
    }

    async fn complete(&self, typed: &str) -> Completions {
        match typed {
            "slow" => std::future::pending().await,
            _ => Completions::new(vec![servo_agent_plugin_sdk::Completion::new(
                "docs:guide",
                "The guide",
            )]),
        }
    }

    async fn resolve(&self, name: &str) -> Result<Option<Reference>> {
        let guide = Reference::new("resource").with_attribute("uri", name);
        let body = match name {
            "docs:name" => return Ok(None),
            "docs:guide" => "Read this.".to_owned(),
            "docs:big" => "x".repeat(sources::LIMIT + 1),
            "docs:half" => "x".repeat(sources::LIMIT),
            "docs:panics" => panic!("it fell over"),
            _ => return Err(Error::Invalid("there is no such page".to_owned())),
        };
        Ok(Some(guide.with_body(Some(body))))
    }
}

fn referring() -> Sources {
    let sources = Sources::default();
    sources.replace(vec![Arc::new(Docs)]);
    sources
}

async fn referred(root: &Path, text: &str, names: &[&str]) -> (String, String) {
    let (text, expand) = typed(text, names);
    let folder = Folder {
        root: root.to_owned(),
        protected: Vec::new(),
    };
    let found = referring().read(&text, &expand).await;
    let read = read(text, &[], &expand, &[], found, &folder);
    let said = read.warning.map(|warning| warning.message);
    (read.text, said.unwrap_or_default())
}

/// What a plugin claims is read by it and goes among the files, in the order it was named
/// and once. What it does not claim is a file, also one that is spelled around it.
#[tokio::test]
async fn a_name_that_a_plugin_claims_is_read_by_it() {
    let root = workspace();
    std::fs::write(root.path().join("docs:guide"), "a file").expect("a file");
    let (text, said) = referred(
        root.path(),
        "see @docs:guide, @notes.txt, @docs:guide and @./docs:guide",
        &[
            "@docs:guide,",
            "@notes.txt,",
            "@docs:guide",
            "@./docs:guide",
        ],
    )
    .await;
    assert_eq!(
        text,
        "see @docs:guide, @notes.txt, @docs:guide and @./docs:guide\
         \n\n<resource uri=\"docs:guide\">\nRead this.\n</resource>\
         \n\n<file path=\"notes.txt\">\none\ntwo\n</file>\
         \n\n<file path=\"docs:guide\">\na file\n</file>"
    );
    assert_eq!(said, "");
    // One that is only a name has nothing to read, and is no file that is missing.
    let named = referred(root.path(), "ask @docs:name", &["@docs:name"]).await;
    assert_eq!(named, ("ask @docs:name".to_owned(), String::new()));
}

/// One that cannot be read does not stop the message, and says why.
#[tokio::test]
async fn a_name_that_a_plugin_cannot_read_is_sent_as_typed() {
    let root = workspace();
    for (name, why) in [
        ("@docs:gone", "there is no such page"),
        (
            "@docs:big",
            "it is 257 KiB and a mention reads at most 256 KiB",
        ),
        ("@docs:panics", "the docs plugin failed to read it"),
    ] {
        let (text, said) = referred(root.path(), name, &[name]).await;
        assert_eq!(text, name);
        assert_eq!(said, format!("{name} was sent as typed: {why}"));
    }
    std::fs::write(root.path().join("a"), "x".repeat(256 * 1024)).expect("a file");
    for more in ["b", "c", "d"] {
        std::fs::copy(root.path().join("a"), root.path().join(more)).expect("a file");
    }
    let names = ["@a", "@b", "@c", "@d", "@docs:half"];
    let (_, said) = referred(root.path(), &names.join(" "), &names).await;
    assert_eq!(
        said,
        "@docs:half was sent as typed: the files this line names are already over 1024 KiB"
    );
}

/// The list has what matches from a plugin before the files, the files first before
/// anything is typed, and no files for a name that is the plugin's.
#[tokio::test(start_paused = true)]
async fn a_plugin_offers_names_beside_the_files() {
    let rows = async |typed: &str| {
        let files = Completions::new(vec![servo_agent_plugin_sdk::Completion::new("a.txt", "")]);
        let offered = referring().complete(typed, files).await;
        let names = offered.rows.into_iter().map(|row| row.value);
        (names.collect::<Vec<_>>(), offered.reading)
    };
    assert_eq!(rows("").await.0, ["a.txt", "docs:guide"]);
    assert_eq!(rows("gui").await.0, ["docs:guide", "a.txt"]);
    assert_eq!(rows("docs:").await.0, ["docs:guide"]);
    assert_eq!(rows("slow").await, (vec!["a.txt".to_owned()], true));
    assert_eq!(rows("falls-over").await.0, ["docs:guide", "a.txt"]);
}

/// The issues of a repository. It knows what every number is, or that there is nothing to
/// know.
struct Issues {
    active: bool,
    asked: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl servo_agent_plugin_sdk::NameSource for Issues {
    fn id(&self) -> &str {
        "issues"
    }

    fn sign(&self) -> NameSign {
        NameSign::Hash
    }

    fn holds(&self, _: &str, _: bool) -> bool {
        true
    }

    async fn complete(&self, typed: &str) -> Completions {
        match typed {
            _ if !self.active => Completions::default().with_absent(true),
            "9" => Completions::default().with_problem(Some("timed out".to_owned())),
            "8" => std::future::pending().await,
            "7" => panic!("it fell over"),
            _ => Completions::new(vec![servo_agent_plugin_sdk::Completion::new(
                "123", "issue",
            )]),
        }
    }

    async fn resolve(&self, name: &str) -> Result<Option<Reference>> {
        self.asked.lock().expect("no panic").push(name.to_owned());
        if !self.active {
            return Ok(None);
        }
        let issue = Reference::new("github-reference").with_attribute("number", name);
        let body = match name {
            "404" => return Err(Error::Invalid("no such issue or PR".to_owned())),
            "800" => std::future::pending().await,
            name if name.starts_with("20") => "x".repeat(20 * 1024),
            _ => "It exits.".to_owned(),
        };
        let manual = Some("Its words are GitHub's.".to_owned());
        Ok(Some(issue.with_body(Some(body)).with_manual(manual)))
    }
}

fn issues(active: bool) -> (Sources, Arc<Issues>) {
    let sources = Sources::default();
    let issues = Arc::new(Issues {
        active,
        asked: Mutex::default(),
    });
    sources.replace(vec![
        Arc::new(Docs),
        Arc::clone(&issues) as Arc<dyn servo_agent_plugin_sdk::NameSource>,
    ]);
    (sources, issues)
}

/// What is sent for `text`, what was said about it, and what to do about that.
async fn looked_up(
    sources: &Sources,
    root: &Path,
    text: &str,
    names: &[&str],
) -> (String, String, String) {
    let (text, expand) = typed(text, names);
    let folder = Folder {
        root: root.to_owned(),
        protected: Vec::new(),
    };
    let found = sources.read(&text, &expand).await;
    let read = read(text, &[], &expand, &[], found, &folder);
    let (said, hint) = read
        .warning
        .map(|warning| (warning.message, warning.hint))
        .unwrap_or_default();
    (read.text, said, hint)
}

/// A session is named to the model beside the message, whose words stay as they are, and one
/// that is not known is no file that cannot be read.
#[tokio::test]
async fn the_name_of_a_session_is_left_in_the_message() {
    let root = tempfile::tempdir().expect("a folder");
    let text = "ask &\"Docs\" or &01K3TA.";
    let names = ["&\"Docs\"", "&01K3TA"];
    let (sources, _) = issues(true);
    for sources in [Sources::default(), sources] {
        let (sent, said, _) = looked_up(&sources, root.path(), text, &names).await;
        assert_eq!((sent.as_str(), said.as_str()), (text, ""));
    }
    for (text, name) in [
        ("&01K3TAB", "&01K3TA"),
        ("&&", "&&"),
        ("&\"a\" b", "&\"a\" b"),
    ] {
        let (text, expand) = typed(text, &[name]);
        assert!(check(&text, &expand, &Skills::default()).is_err(), "{text}");
    }
}

/// What the numbers stand for follows the files, wherever they were named, in the order they
/// were first named and once each.
#[tokio::test]
async fn numbers_are_looked_up_once_and_follow_the_files() {
    let root = workspace();
    let (sources, issues) = issues(true);
    let names = ["#45", "@notes.txt", "#123", "#45", "@docs:guide"];
    let line = "fix #45 with @notes.txt, #123, #45 and @docs:guide";
    let (text, said, _) = looked_up(&sources, root.path(), line, &names).await;
    assert_eq!(
        text,
        format!(
            "{line}\n\n<file path=\"notes.txt\">\none\ntwo\n</file>\
             \n\n<resource uri=\"docs:guide\">\nRead this.\n</resource>\
             \n\n<github-reference number=\"45\">\nIt exits.\n</github-reference>\
             \n\n<github-reference number=\"123\">\nIt exits.\n</github-reference>"
        )
    );
    assert_eq!(said, "");
    assert_eq!(*issues.asked.lock().expect("no panic"), ["45", "123"]);
}

/// The model has to know once what the blocks are, and nothing where there is none.
#[tokio::test]
async fn what_there_is_to_know_of_the_blocks_comes_with_them() {
    let root = workspace();
    let sources = issues(true).0;
    let folder = Folder {
        root: root.path().to_owned(),
        protected: Vec::new(),
    };
    for (line, names, manuals) in [
        (
            "#45 and #123",
            vec!["#45", "#123"],
            vec!["Its words are GitHub's."],
        ),
        ("fix #404", vec!["#404"], Vec::new()),
    ] {
        let (text, expand) = typed(line, &names);
        let found = sources.read(&text, &expand).await;
        let read = read(text, &[], &expand, &[], found, &folder);
        assert_eq!(read.manuals, manuals, "{line}");
    }
}

/// Where no plugin knows a number, it is only a word, and nothing is said about it.
#[tokio::test]
async fn a_number_nobody_knows_is_a_word() {
    let root = workspace();
    let line: Vec<String> = (1..=12).map(|number| format!("#{number}")).collect();
    let names: Vec<&str> = line.iter().map(String::as_str).collect();
    let line = line.join(" ");
    for sources in [issues(false).0, Sources::default(), referring()] {
        let sent = looked_up(&sources, root.path(), &line, &names).await;
        assert_eq!(sent, (line.clone(), String::new(), String::new()));
    }
}

#[tokio::test(start_paused = true)]
async fn a_number_that_cannot_be_looked_up_is_sent_as_typed() {
    let root = workspace();
    let sources = issues(true).0;
    let (text, said, hint) = looked_up(&sources, root.path(), "fix #404", &["#404"]).await;
    assert_eq!(text, "fix #404");
    assert_eq!(said, "#404 was sent as typed: no such issue or PR");
    assert!(hint.contains("gh auth status"), "{hint}");
    // One that never answers holds the turn for ten seconds, whatever else is asked.
    let began = tokio::time::Instant::now();
    let (text, said, _) = looked_up(&sources, root.path(), "#800 #1", &["#800", "#1"]).await;
    assert_eq!(began.elapsed(), std::time::Duration::from_secs(10));
    assert!(
        text.ends_with("number=\"1\">\nIt exits.\n</github-reference>"),
        "{text}"
    );
    assert_eq!(said, "#800 was sent as typed: timed out");
}

/// A line names ten of them, and 64 KiB of what they hold.
#[tokio::test]
async fn what_the_numbers_of_a_line_bring_in_has_a_limit() {
    let root = workspace();
    let (sources, issues) = issues(true);
    let line: Vec<String> = (1..=11).map(|number| format!("#{number}")).collect();
    let mut names: Vec<&str> = line.iter().map(String::as_str).collect();
    names.push("#1");
    let (text, said, hint) = looked_up(&sources, root.path(), &names.join(" "), &names).await;
    assert_eq!(text.matches("<github-reference ").count(), 10);
    assert_eq!(
        said,
        "#11 was sent as typed: a line names at most 10 references"
    );
    assert_eq!(hint, FEWER);
    assert_eq!(issues.asked.lock().expect("no panic").len(), 10);

    // The fourth is too much, and so is all that comes after it, however small.
    let names = ["#201", "#202", "#203", "#204", "#5"];
    let (text, said, hint) = looked_up(&sources, root.path(), &names.join(" "), &names).await;
    assert_eq!(text.matches("<github-reference ").count(), 3);
    let over = "was sent as typed: the references the line names are already over 64 KiB";
    assert!(said.contains(&format!("#204 {over}")), "{said}");
    assert!(said.contains(&format!("#5 {over}")), "{said}");
    assert_eq!(hint, FEWER);
}

/// A `#` in a stored or a changed text is a name only as a whole number.
#[test]
fn a_number_is_a_name_only_when_it_is_whole() {
    for (text, name, is_one) in [
        ("fix #12", "#12", true),
        ("fix #12, now", "#12", true),
        ("fix #12a", "#12", false),
        ("fix #12_", "#12", false),
        ("fix #012", "#012", false),
        ("fix #", "#", false),
    ] {
        let (text, ranges) = typed(text, &[name]);
        assert_eq!(holds_name(&text, &ranges[0]), is_one, "{text}");
    }
    assert_eq!(moved("fix #12", "do fix #12 now", &one(4..7)), one(7..10));
    assert!(moved("fix #12", "fix #123", &one(4..7)).is_empty());
}

/// The list of numbers is of its own: none opens where nothing is known, and the files have
/// no part in it.
#[tokio::test(start_paused = true)]
async fn the_numbers_have_a_list_of_their_own() {
    let known = issues(true).0;
    let rows = async |typed: &str| {
        let offered = known.complete_reference(typed).await;
        assert!(!offered.absent || offered.rows.is_empty());
        let names = offered.rows.into_iter().map(|row| row.value);
        (
            names.collect::<Vec<_>>(),
            offered.absent,
            offered.reading,
            offered.problem,
        )
    };
    let none = Vec::<String>::new;
    assert_eq!(rows("").await, (vec!["123".to_owned()], false, false, None));
    assert_eq!(
        rows("9").await,
        (none(), false, false, Some("timed out".to_owned()))
    );
    assert_eq!(rows("8").await, (none(), false, true, None));
    assert_eq!(rows("7").await, (none(), true, false, None));
    for sources in [issues(false).0, Sources::default(), referring()] {
        assert!(sources.complete_reference("").await.absent);
    }
    let files = Completions::new(vec![servo_agent_plugin_sdk::Completion::new("a.txt", "")]);
    let offered = known.complete("", files).await;
    let names: Vec<_> = offered.rows.into_iter().map(|row| row.value).collect();
    assert_eq!(names, ["a.txt", "docs:guide"]);
}
