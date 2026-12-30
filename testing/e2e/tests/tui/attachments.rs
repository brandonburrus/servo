//! Files attached while a prompt is written: from the clipboard, by a pasted path, and by an
//! `@` mention, up to what reaches the model.
//!
//! The clipboard's tool is a script. The real one needs a display, which no test has.

use std::os::unix::fs::PermissionsExt as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::*;

const CTRL_C: &str = "\u{3}";
const CTRL_E: &str = "\u{5}";
const CTRL_V: &str = "\u{16}";
const ENTER: &str = "\r";
const LEFT: &str = "\u{1b}[D";
const UP: &str = "\u{1b}[A";
const BACKSPACE: &str = "\u{7f}";

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
const JPEG: &[u8] = b"\xff\xd8\xff\xe0\0\x10JFIF";
const PDF: &[u8] = b"%PDF-1.4\n%%EOF\n";
const WAV: &[u8] = b"RIFF\x24\0\0\0WAVEfmt ";

/// A home, a project beside it, and a clipboard.
struct Desk {
    scratch: tempfile::TempDir,
    mock: Mock,
}

impl Desk {
    fn new(replies: Vec<Reply>) -> Self {
        let scratch = tempfile::TempDir::new().expect("a scratch directory");
        // The path a paste names is the one the test compares with, links resolved.
        let desk = Self {
            scratch,
            mock: Mock::start(replies),
        };
        for dir in ["home/.servo", "work", "elsewhere", "bin", "clipboard"] {
            std::fs::create_dir_all(desk.at(dir)).expect("a folder");
        }
        // Each notes that it was asked and can be made slow, and answers from the same files.
        let clipboard = desk.at("clipboard");
        let begins = format!(
            "cd '{}' || exit 1\n\
             echo asked >> asked\n\
             [ -f slow ] && {{ echo $$ > pid; exec sleep \"$(cat slow)\"; }}\n\
             [ -f fails ] && {{ cat fails >&2; exit 1; }}\n",
            clipboard.display()
        );
        let gives = "case \"$*\" in\n\
             *TARGETS*|*--list-types*) cat types;;\n\
             *) while [ -f held ]; do sleep 0.05; done; cat image;;\n\
             esac";
        for tool in ["wl-paste", "xclip"] {
            desk.script(tool, &format!("{begins}{gives}"));
        }
        desk.script(
            "osascript",
            &format!(
                "{begins}while [ -f held ]; do sleep 0.05; done\n[ -f image ] && base64 < image | tr -d '\\n'\nexit 0"
            ),
        );
        desk
    }

    fn at(&self, path: &str) -> PathBuf {
        let root = std::fs::canonicalize(self.scratch.path()).expect("the scratch directory");
        root.join(path)
    }

    /// The path as a person pastes it.
    fn path(&self, path: &str) -> String {
        self.at(path).display().to_string()
    }

    fn writes(&self, path: &str, bytes: &[u8]) {
        let path = self.at(path);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("its folder");
        std::fs::write(path, bytes).expect("a file");
    }

    fn script(&self, name: &str, body: &str) {
        let path = self.at("bin").join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("a script");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("its mode");
    }

    /// Copy an image.
    fn copies(&self, kind: &str, bytes: &[u8]) {
        self.writes("clipboard/types", format!("TARGETS\n{kind}\n").as_bytes());
        self.writes("clipboard/image", bytes);
    }

    fn configures(&self, config: &Value) {
        self.writes("home/.servo/config.json", config.to_string().as_bytes());
    }

    /// How often a tool was run for the clipboard.
    fn asked(&self) -> usize {
        std::fs::read_to_string(self.at("clipboard/asked")).map_or(0, |asked| asked.lines().count())
    }

    fn open(&self) -> Surface {
        self.open_with(&[], |_| {})
    }

    fn open_with(&self, args: &[&str], more: impl FnOnce(&mut CommandBuilder)) -> Surface {
        let mut path = self.at("bin").into_os_string();
        path.push(":");
        path.push(std::env::var_os("PATH").unwrap_or_default());
        let (work, home) = (self.at("work"), self.at("home"));
        let mut surface = Surface::start_env("servo", &work, &home, args, &self.mock, |command| {
            command.env("PATH", path);
            command.env("WAYLAND_DISPLAY", "wayland-0");
            more(command);
        });
        surface.wait_until_ready();
        surface
    }

    /// What the last message of the request at `index` holds, in its order.
    fn sent(&self, index: usize) -> Vec<String> {
        let requests = self.mock.requests();
        let last = requests[index]["messages"]
            .as_array()
            .and_then(|messages| messages.last())
            .expect("a request carries messages");
        parts(&last["content"])
    }

    /// Everything the log says a person sent, one list of parts for each message.
    fn logged(&self) -> Vec<Vec<String>> {
        let home = self.at("home");
        let log = home
            .join(".servo/sessions")
            .join(only_session(&home))
            .join("events.jsonl");
        let log = std::fs::read_to_string(log).expect("the log");
        log.lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("an event"))
            .filter(|event| event["type"] == "user.message")
            .map(|event| {
                let parts = event["content"].as_array().expect("its parts").iter();
                parts
                    .map(|part| part["type"].as_str().expect("a type").to_owned())
                    .collect()
            })
            .collect()
    }
}

/// An image that differs from every other in `mark`.
fn png(mark: &str) -> Vec<u8> {
    [PNG, mark.as_bytes()].concat()
}

/// Each part of a message: its words, or its kind and what follows the bytes every file of
/// that kind begins with.
fn parts(content: &Value) -> Vec<String> {
    let Some(parts) = content.as_array() else {
        return vec![content.as_str().unwrap_or_default().to_owned()];
    };
    let decoded = |data: &str| {
        let data = data.rsplit_once(',').map_or(data, |(_, data)| data);
        STANDARD.decode(data).expect("base64")
    };
    let part = |part: &Value| match part["type"].as_str() {
        Some("text") => part["text"].as_str().unwrap_or_default().to_owned(),
        Some("image_url") => {
            let url = part["image_url"]["url"].as_str().expect("a url");
            let bytes = decoded(url);
            match bytes.strip_prefix(PNG) {
                Some(mark) => format!("<png {}>", String::from_utf8_lossy(mark)),
                None => "<image>".to_owned(),
            }
        }
        Some("file") => format!("<{}>", part["file"]["filename"].as_str().expect("a name")),
        Some(kind) => format!("<{kind}>"),
        None => panic!("no part: {part}"),
    };
    parts.iter().map(part).collect()
}

fn paste(surface: &mut Surface, text: &str) {
    surface.type_at(&format!("\u{1b}[200~{text}\u{1b}[201~"));
}

/// Clear the line, up to where `gone` is not on it any more.
fn clear(surface: &mut Surface, gone: &str) {
    surface.type_at(CTRL_C);
    surface.wait_until_gone(gone);
}

/// Send the line, and wait for the turn that says `reply` to end.
fn send(surface: &mut Surface, reply: &str) {
    surface.type_at(ENTER);
    surface.wait_for(reply);
    finished(surface);
}

/// Wait for `words`, however the screen broke them into rows.
fn wait_for_words(surface: &mut Surface, words: &str) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let screen = surface.screen.text();
        let shown: Vec<_> = screen.split_whitespace().collect();
        if shown.join(" ").contains(words) {
            return;
        }
        assert!(Instant::now() < deadline, "never `{words}`:\n{screen}");
        surface.settle(Duration::from_millis(20));
    }
}

/// Replies told apart by their number: `Reply 0.`, `Reply 1.`, and so on.
fn replies(count: usize) -> Vec<Reply> {
    (0..count).map(|at| saying(&said(at))).collect()
}

fn said(at: usize) -> String {
    format!("Reply {at}.")
}

fn leave(mut surface: Surface) {
    surface.type_at(CTRL_C);
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Every file below `dir` that holds `bytes`.
fn holding(dir: &Path, bytes: &[u8], into: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("a folder").flatten() {
        let path = entry.path();
        let kind = entry.file_type().expect("a type");
        if kind.is_dir() {
            holding(&path, bytes, into);
        } else if kind.is_file() {
            let read = std::fs::read(&path).unwrap_or_default();
            if read.windows(bytes.len()).any(|part| part == bytes) {
                into.push(path);
            }
        }
    }
}

#[test]
fn the_key_attaches_what_was_copied_and_nothing_leaves_before_the_send() {
    let desk = Desk::new(replies(2));
    let image = png("first of the clipboard");
    desk.copies("image/png", &image);
    let mut surface = desk.open();
    paste(&mut surface, "pasted words ");
    surface.wait_for("pasted words");
    assert_eq!(desk.asked(), 0, "only the key reads the clipboard");

    surface.type_at(CTRL_V);
    surface.wait_for("pasted words [Image: pasted-1.png]");
    let mut kept = Vec::new();
    holding(&desk.at("home"), &image, &mut kept);
    assert_eq!(kept, Vec::<PathBuf>::new(), "nothing is kept yet");
    desk.copies("image/png", &png("second"));
    surface.type_at(CTRL_V);
    surface.wait_for("[Image: pasted-2.png]");
    // The same one again is another place in the line, and no other image in the message.
    surface.type_at(CTRL_V);
    // The box breaks the line inside this one.
    surface.wait_for("pasted-3.png]");
    surface.type_at("what are these?");
    send(&mut surface, &said(0));
    surface.wait_for("Image \u{b7} pasted-1.png");
    surface.wait_for("Image \u{b7} pasted-2.png");
    assert_eq!(
        desk.sent(0),
        [
            "<png first of the clipboard>",
            "<png second>",
            "pasted words what are these?"
        ]
    );
    assert_eq!(desk.logged()[0], ["image", "image", "text"]);

    // Files with no words are a message too.
    surface.type_at(CTRL_V);
    surface.wait_for("[Image: pasted-4.png]");
    send(&mut surface, &said(1));
    assert_eq!(desk.sent(1), ["<png second>"]);
    leave(surface);
}

#[test]
fn the_key_can_be_moved() {
    let desk = Desk::new(Vec::new());
    desk.copies("image/png", &png("x"));
    write_keybinds(
        &desk.at("home"),
        r#"{ "prompt": { "attach_clipboard": "alt+v" } }"#,
    );
    let mut surface = desk.open();
    surface.type_at(CTRL_V);
    surface.type_at("typed");
    surface.wait_for("typed");
    assert_eq!(desk.asked(), 0);
    surface.type_at("\u{1b}v");
    surface.wait_for("[Image: pasted-1.png]");
    clear(&mut surface, "[Image");
    leave(surface);
}

/// On a Mac every image arrives as PNG, and there is always a tool.
#[cfg(target_os = "linux")]
#[test]
fn an_image_of_another_type_is_attached_or_refused_by_its_name() {
    let desk = Desk::new(replies(1));
    desk.copies("image/jpeg", JPEG);
    let mut surface = desk.open_with(&[], |command| {
        command.env_remove("WAYLAND_DISPLAY");
        command.env("DISPLAY", ":0");
    });
    surface.type_at(CTRL_V);
    surface.wait_for("[Image: pasted-1.jpg]");
    send(&mut surface, &said(0));
    assert_eq!(desk.sent(0), ["<image>"]);
    desk.copies("image/bmp", b"BM");
    surface.type_at(CTRL_V);
    wait_for_words(
        &mut surface,
        "The clipboard image is image/bmp, which cannot be attached",
    );
    leave(surface);

    let mut surface = desk.open_with(&[], |command| command.env_remove("WAYLAND_DISPLAY"));
    surface.type_at(CTRL_V);
    surface.wait_for("No clipboard tool was found");
    leave(surface);
}

#[test]
fn a_refused_key_says_why_and_keeps_the_line() {
    let desk = Desk::new(Vec::new());
    desk.copies("text/plain", b"");
    let mut surface = desk.open();
    surface.type_at("typed ");
    surface.type_at(CTRL_V);
    surface.wait_for("The clipboard holds no image");
    surface.wait_until_gone("[Reading the clipboard]");
    surface.wait_for("\u{2502} typed");
    clear(&mut surface, "\u{2502} typed");
    leave(surface);

    desk.copies("image/png", &png("x"));
    let asked = desk.asked();
    let mut surface = desk.open_with(&[], |command| command.env("SSH_TTY", "/dev/pts/1"));
    surface.type_at(CTRL_V);
    wait_for_words(
        &mut surface,
        "The clipboard here is not the one you copied on",
    );
    assert_eq!(desk.asked(), asked, "it is another machine's");
    leave(surface);
}

/// The tool is slow, and the surface is not: a letter typed meanwhile is on screen as soon
/// as at any other time.
#[test]
fn a_tool_that_hangs_holds_nothing_up_and_is_stopped() {
    let desk = Desk::new(Vec::new());
    desk.copies("image/png", &png("x"));
    desk.writes("clipboard/slow", b"60");
    let mut surface = desk.open();
    let echo = |surface: &mut Surface, letters: &str| {
        let mut slowest = Duration::ZERO;
        let mut line = String::from("|");
        surface.type_at("|");
        for letter in letters.chars() {
            line.push(letter);
            let typed = Instant::now();
            surface.type_at(&letter.to_string());
            surface.wait_for(&line);
            slowest = slowest.max(typed.elapsed());
        }
        slowest
    };
    let started = Instant::now();
    surface.type_at(CTRL_V);
    surface.wait_for("[Reading the clipboard]");
    wait_until(&surface, "the tool runs", || {
        desk.at("clipboard/pid").exists()
    });
    let slowest = echo(&mut surface, "abcdefghij");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "it was typed while the tool ran"
    );
    // A frame is due after 16 ms. What a loaded machine adds is not what is asked here.
    assert!(slowest < Duration::from_millis(500), "{slowest:?}");
    // A second press while one runs does nothing.
    surface.type_at(CTRL_V);
    wait_for_words(&mut surface, "did not answer in 5 seconds");
    surface.wait_until_gone("[Reading the clipboard]");
    surface.wait_for("|abcdefghij");
    assert_eq!(desk.asked(), 1);
    let pid = std::fs::read_to_string(desk.at("clipboard/pid")).expect("a pid");
    wait_until(&surface, "the tool is stopped", || {
        let alive = std::process::Command::new("kill")
            .args(["-0", pid.trim()])
            .stderr(std::process::Stdio::null())
            .status();
        !alive.expect("kill runs").success()
    });
    clear(&mut surface, "|abcdefghij");
    leave(surface);
}

#[test]
fn enter_waits_for_the_clipboard_and_another_session_stops_the_read() {
    let desk = Desk::new(replies(1));
    desk.copies("image/png", &png("late"));
    desk.writes("clipboard/held", b"");
    let mut surface = desk.open();
    surface.type_at("look ");
    surface.type_at(CTRL_V);
    surface.wait_for("[Reading the clipboard]");
    // The place stays where it was held, wherever the cursor is.
    surface.type_at("here");
    surface.type_at(&LEFT.repeat(4));
    surface.type_at("right ");
    surface.wait_for("[Reading the clipboard] right here");
    surface.type_at(ENTER);
    surface.settle(Duration::from_millis(200));
    surface.wait_for("[Reading the clipboard] right here");
    assert_eq!(desk.mock.received(), 0);
    let release = || std::fs::remove_file(desk.at("clipboard/held")).expect("it is held");
    release();
    surface.wait_for(&said(0));
    finished(&mut surface);
    assert_eq!(desk.sent(0), ["<png late>", "look right here"]);

    desk.writes("clipboard/held", b"");
    surface.type_at(CTRL_V);
    surface.wait_for("[Reading the clipboard]");
    surface.type_at(BACKSPACE);
    surface.wait_until_gone("[Reading the clipboard]");
    surface.type_at(CTRL_V);
    surface.wait_for("[Reading the clipboard]");
    clear(&mut surface, "[Reading the clipboard]");
    surface.type_at("/new\r");
    surface.wait_until_gone(&said(0));
    surface.wait_until_ready();
    release();
    surface.settle(Duration::from_millis(300));
    let screen = surface.screen.text();
    assert!(!screen.contains("[Image"), "{screen}");
    leave(surface);
}

/// Every way a terminal or a person writes the path of a file.
#[test]
fn a_paste_that_is_all_paths_of_files_attaches_them() {
    let desk = Desk::new(replies(1));
    desk.writes("elsewhere/shot.png", &png("shot"));
    desk.writes("elsewhere/my shot.png", &png("my shot"));
    desk.writes("elsewhere/spec.pdf", PDF);
    desk.writes("elsewhere/memo.wav", WAV);
    desk.writes("home/desk.png", &png("desk"));
    let mut surface = desk.open();
    let shot = desk.path("elsewhere/shot.png");
    let spaced = desk.path("elsewhere/my shot.png");
    let three = format!(
        "{shot} '{}' {}",
        desk.path("elsewhere/spec.pdf"),
        desk.path("elsewhere/memo.wav")
    );
    for (pasted, shown) in [
        (shot.clone(), "\u{2502} [Image: shot.png]"),
        (format!("{shot}\n"), "\u{2502} [Image: shot.png]"),
        (spaced.replace(' ', "\\ "), "\u{2502} [Image: my shot.png]"),
        (format!("'{spaced}'"), "\u{2502} [Image: my shot.png]"),
        (format!("\"{spaced}\""), "\u{2502} [Image: my shot.png]"),
        // As it stands, with nothing escaped.
        (spaced.clone(), "\u{2502} [Image: my shot.png]"),
        (
            format!("file://{}", spaced.replace(' ', "%20")),
            "\u{2502} [Image: my shot.png]",
        ),
        ("~/desk.png".to_owned(), "\u{2502} [Image: desk.png]"),
        (
            three,
            "\u{2502} [Image: shot.png] [PDF: spec.pdf] [Audio: memo.wav]",
        ),
    ] {
        paste(&mut surface, &pasted);
        surface.wait_for(shown);
        clear(&mut surface, shown);
    }
    surface.type_at("compare ");
    paste(&mut surface, &shot);
    surface.wait_for("compare [Image: shot.png]");
    surface.type_at("with the design");
    send(&mut surface, &said(0));
    assert_eq!(desk.sent(0), ["<png shot>", "compare with the design"]);
    leave(surface);
}

/// Pasted text is the person's words unless all of it names files to attach, and it is not
/// remarked on.
#[test]
fn any_other_paste_is_text() {
    let desk = Desk::new(replies(10));
    // Ten messages are enough for the reminder to save, which would come after the pasted text.
    desk.configures(&json!({
        "sandbox": { "read_deny": [desk.path("elsewhere/denied")] },
        "memory": { "remind": false },
    }));
    desk.writes("elsewhere/shot.png", &png("shot"));
    desk.writes("elsewhere/main.rs", b"fn main() {}\n");
    desk.writes("elsewhere/denied/shot.png", &png("denied"));
    desk.writes("work/logo.png", &png("logo"));
    desk.writes("home/.ssh/shot.png", &png("ssh"));
    let link = |to: &str, from: &str| {
        std::os::unix::fs::symlink(desk.at(to), desk.at(from)).expect("a link");
    };
    link("elsewhere/denied", "elsewhere/link");
    let shot = desk.path("elsewhere/shot.png");
    let mut surface = desk.open();
    let texts = [
        "logo.png".to_owned(),
        format!("see {shot}"),
        desk.path("elsewhere/main.rs"),
        desk.path("elsewhere/missing.png"),
        format!("{shot} {}", desk.path("elsewhere/missing.png")),
        [shot.as_str(); 11].join(" "),
        desk.path("elsewhere/denied/shot.png"),
        desk.path("elsewhere/link/shot.png"),
        "~/.ssh/shot.png".to_owned(),
        format!("'{shot}"),
    ];
    for (at, text) in texts.iter().enumerate() {
        paste(&mut surface, text);
        send(&mut surface, &said(at));
        assert_eq!(&desk.sent(at), std::slice::from_ref(text));
    }
    let screen = surface.screen.text();
    assert!(!screen.contains("attached"), "nothing is said:\n{screen}");
    leave(surface);
}

/// A second spelling of a denied folder, and a name that a line break in it would hide.
#[test]
fn a_denied_file_is_text_by_any_spelling_and_a_line_break_in_a_name_is_not_drawn() {
    let desk = Desk::new(replies(2));
    desk.writes("home/.ssh/shot.png", &png("ssh"));
    desk.writes("elsewhere/two\nlines.png", &png("two"));
    let mut surface = desk.open();
    let second = desk.path("home/../home/./.ssh/shot.png");
    paste(&mut surface, &second);
    send(&mut surface, &said(0));
    assert_eq!(desk.sent(0), [second]);

    paste(
        &mut surface,
        &format!("file://{}", desk.path("elsewhere/two%0Alines.png")),
    );
    surface.wait_for("[Image: two");
    surface.wait_for("lines.png]");
    let screen = surface.screen.text();
    let row = screen.lines().find(|row| row.contains("[Image: two"));
    let row = row.expect("its row");
    assert!(row.contains("lines.png]"), "it is on one row: {screen}");
    send(&mut surface, &said(1));
    assert_eq!(desk.sent(1), ["<png two>"]);
    leave(surface);
}

#[test]
fn a_file_over_the_limit_is_refused_and_its_path_stays() {
    let desk = Desk::new(Vec::new());
    let mut large = png("large");
    large.resize(33 * 1024 * 1024, 0);
    desk.writes("elsewhere/large.png", &large);
    let mut surface = desk.open();
    paste(&mut surface, &desk.path("elsewhere/large.png"));
    wait_for_words(
        &mut surface,
        "large.png is 33 MiB, over the 32 MiB limit for one attachment",
    );
    wait_for_words(
        &mut surface,
        "attach a smaller file, or cut the pages you need into one",
    );
    let screen = surface.screen.text();
    assert!(!screen.contains("[Image"), "{screen}");
    clear(&mut surface, "elsewhere");
    leave(surface);
}

#[test]
fn a_path_pasted_into_an_answer_is_the_answer() {
    let desk = Desk::new(vec![
        running("ask-user \"Which picture?\""),
        saying("Noted."),
    ]);
    desk.writes("elsewhere/shot.png", &png("shot"));
    let mut surface = desk.open();
    surface.type_at("ask me\r");
    // The question is in the command's row too, before its box is up.
    surface.wait_for("Type an answer.");
    surface.settle(Duration::from_millis(700));
    let shot = desk.path("elsewhere/shot.png");
    paste(&mut surface, &shot);
    surface.wait_for("shot.png");
    surface.press_until_gone(ENTER, "Which picture?\u{20}");
    surface.wait_for("Noted.");
    finished(&mut surface);
    let requests = desk.mock.requests();
    let (role, text) = last_message(&requests[1]);
    assert_eq!(role, "tool");
    assert!(text.contains(&shot), "{text}");
    leave(surface);
}

#[test]
fn a_typed_mention_attaches_a_file_from_anywhere_and_the_words_stay() {
    let desk = Desk::new(replies(4));
    desk.writes("work/shot.png", &png("work"));
    desk.writes("elsewhere/other.png", &png("other"));
    desk.writes("home/desk.png", &png("desk"));
    desk.writes("work/my shot.png", &png("spaced"));
    let mut surface = desk.open();
    let other = desk.path("elsewhere/other.png");
    for (at, (line, files)) in [
        ("what is in @shot.png please".to_owned(), vec!["<png work>"]),
        (
            format!("see @{other} and @~/desk.png too"),
            vec!["<png other>", "<png desk>"],
        ),
        ("see @\"my shot.png\" now".to_owned(), vec!["<png spaced>"]),
        // Named twice, it is there once.
        (
            "see @shot.png and @./shot.png again".to_owned(),
            vec!["<png work>"],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        surface.type_at(&line);
        send(&mut surface, &said(at));
        let mut sent = files;
        sent.push(&line);
        assert_eq!(desk.sent(at), sent);
    }
    leave(surface);
}

#[test]
fn a_mention_that_cannot_be_attached_is_sent_as_typed_with_the_reason() {
    let desk = Desk::new(replies(4));
    desk.writes("work/shot.png", &png("work"));
    desk.writes("elsewhere/notes.md", b"# notes\n");
    desk.writes("home/.ssh/shot.png", &png("ssh"));
    let mut surface = desk.open();
    let notes = format!("read @{} now", desk.path("elsewhere/notes.md"));
    surface.type_at(&notes);
    send(&mut surface, &said(0));
    assert_eq!(desk.sent(0), [notes]);
    wait_for_words(&mut surface, "was sent as typed");

    surface.type_at("see @~/.ssh/shot.png now");
    send(&mut surface, &said(1));
    assert_eq!(desk.sent(1), ["see @~/.ssh/shot.png now"]);
    wait_for_words(&mut surface, "a protected path is never attached");

    // Words from a page can hold an `@`, and nobody meant a file by it.
    paste(&mut surface, "see @shot.png now");
    send(&mut surface, &said(2));
    assert_eq!(desk.sent(2), ["see @shot.png now"]);
    leave(surface);
}

/// What is not known to have been typed for this line reaches files of the folder only.
#[test]
fn a_line_that_comes_back_names_no_file_outside_the_folder() {
    let desk = Desk::new(replies(4));
    desk.writes("work/shot.png", &png("work"));
    desk.writes("elsewhere/other.png", &png("other"));
    let line = format!(
        "see @shot.png and @{} now",
        desk.path("elsewhere/other.png")
    );
    let edited = desk.path("clipboard/edited");
    desk.script(
        "edits",
        &format!("sed s/now/today/ \"$1\" > '{edited}'\nmv '{edited}' \"$1\""),
    );
    let editor = desk.path("bin/edits");
    let mut surface = desk.open_with(&[], |command| command.env("EDITOR", editor));
    surface.type_at(&line);
    send(&mut surface, &said(0));
    assert_eq!(desk.sent(0), ["<png work>", "<png other>", line.as_str()]);

    surface.type_at(UP);
    surface.wait_for("\u{2502} see @shot.png");
    send(&mut surface, &said(1));
    assert_eq!(desk.sent(1), ["<png work>", line.as_str()]);
    wait_for_words(&mut surface, "this line was not typed here");

    surface.type_at(&line);
    surface.type_at(CTRL_E);
    surface.wait_for("today");
    surface.wait_for(SETTLED);
    send(&mut surface, &said(2));
    assert_eq!(desk.sent(2), ["<png work>", &line.replace("now", "today")]);

    // An `@` that was pasted names nothing, however the line came back.
    paste(&mut surface, &line);
    send(&mut surface, &said(3));
    assert_eq!(desk.sent(3), [line]);
    leave(surface);
}

#[test]
fn a_placeholder_is_one_character_that_can_be_crossed_and_deleted() {
    let desk = Desk::new(replies(2));
    desk.writes("elsewhere/shot.png", &png("one"));
    desk.writes("elsewhere/b/shot.png", &png("two"));
    let mut surface = desk.open();
    paste(&mut surface, &desk.path("elsewhere/shot.png"));
    surface.wait_for("[Image: shot.png]");
    paste(&mut surface, &desk.path("elsewhere/b/shot.png"));
    surface.wait_for("[Image: shot.png] [Image: shot.png 2]");
    // The space behind it, and then all of it.
    surface.type_at(&LEFT.repeat(2));
    surface.type_at("x");
    surface.wait_for("[Image: shot.png] x[Image: shot.png 2]");
    surface.type_at(BACKSPACE);
    surface.type_at(LEFT);
    surface.type_at(BACKSPACE);
    surface.wait_until_gone("[Image: shot.png] ");
    surface.wait_for("[Image: shot.png 2]");
    send(&mut surface, &said(0));
    assert_eq!(desk.sent(0), ["<png two>"]);

    // The history has the words only.
    surface.type_at("words ");
    paste(&mut surface, &desk.path("elsewhere/shot.png"));
    surface.wait_for("words [Image: shot.png]");
    send(&mut surface, &said(1));
    surface.type_at(UP);
    surface.wait_for("\u{2502} words");
    let screen = surface.screen.text();
    assert!(!screen.contains("[Image"), "{screen}");
    clear(&mut surface, "\u{2502} words");
    leave(surface);
}

/// The editor has each file as its label, which can be moved and deleted there like a word.
#[test]
fn the_editor_keeps_moves_and_deletes_the_files_of_the_line() {
    let long = "a name that is far longer than the forty characters of a label";
    for (first, second, labels) in [
        ("a/shot.png", "b/shot.png", ["shot.png", "shot.png 2"]),
        (
            &*format!("{long} one.png"),
            &*format!("{long} two.png"),
            ["\u{2026}", "\u{2026} 2"],
        ),
    ] {
        let desk = Desk::new(replies(4));
        desk.writes(&format!("elsewhere/{first}"), &png("one"));
        desk.writes(&format!("elsewhere/{second}"), &png("two"));
        // It does what the test asks for with the two lines it finds, one for each file.
        desk.script(
            "edits",
            &format!(
                "cp \"$1\" '{0}/seen'\n. '{0}/how'\nmv '{0}/out' \"$1\"",
                desk.path("clipboard")
            ),
        );
        let editor = desk.path("bin/edits");
        let mut surface = desk.open_with(&[], |command| command.env("EDITOR", editor));
        for (at, (how, sent)) in [
            ("cat \"$1\"", &["<png one>", "<png two>"][..]),
            (
                "sed -n 2p \"$1\"; sed -n 1p \"$1\"",
                &["<png two>", "<png one>"],
            ),
            ("sed 1d \"$1\"", &["<png two>"]),
            ("sed 2d \"$1\"", &["<png one>"]),
        ]
        .into_iter()
        .enumerate()
        {
            let out = desk.path("clipboard/out");
            let how = format!("{{ {how}; echo 'edit {at}'; }} > '{out}'");
            desk.writes("clipboard/how", how.as_bytes());
            paste(&mut surface, &desk.path(&format!("elsewhere/{first}")));
            surface.wait_for(&format!("{}]", labels[0]));
            paste(&mut surface, "\n");
            paste(&mut surface, &desk.path(&format!("elsewhere/{second}")));
            surface.wait_for(&format!("{}]", labels[1]));
            surface.type_at(CTRL_E);
            surface.wait_for(&format!("edit {at}"));
            surface.wait_for(SETTLED);
            let seen = std::fs::read_to_string(desk.at("clipboard/seen")).expect("the line");
            let [one, two] = &seen.lines().collect::<Vec<_>>()[..] else {
                panic!("two lines: {seen}");
            };
            assert!(
                one.trim_end().ends_with(&format!("{}]", labels[0])),
                "{seen}"
            );
            assert!(
                two.trim_end().ends_with(&format!("{}]", labels[1])),
                "{seen}"
            );
            send(&mut surface, &said(at));
            let got = desk.sent(at);
            assert_eq!(got[..got.len() - 1], *sent, "{at}: {got:?}");
        }
        leave(surface);
    }
}

#[test]
fn a_command_line_keeps_its_file_and_is_not_run() {
    let desk = Desk::new(Vec::new());
    desk.writes("elsewhere/shot.png", &png("shot"));
    desk.writes(
        "home/.servo/skills/demo/SKILL.md",
        b"---\nname: demo\ndescription: Demonstrates a skill.\n---\n\nDo the demo steps.\n",
    );
    let mut surface = desk.open();
    for line in ["/help ", "!touch ran ", "use /demo on "] {
        surface.type_at(line);
        paste(&mut surface, &desk.path("elsewhere/shot.png"));
        surface.wait_for("[Image: shot.png]");
        surface.type_at(ENTER);
        wait_for_words(&mut surface, "A command line cannot carry a file");
        surface.wait_for("[Image: shot.png]");
        clear(&mut surface, "[Image: shot.png]");
        surface.type_at("/clear\r");
        surface.wait_until_gone("A command line cannot carry a file");
        surface.wait_until_ready();
    }
    assert!(!desk.at("work/ran").exists());
    assert_eq!(desk.mock.received(), 0);
    leave(surface);
}

#[test]
fn a_message_to_an_agent_takes_no_file() {
    let desk = Desk::new(vec![
        to(
            "read the parser",
            runs("until test -e go; do sleep 0.05; done"),
        ),
        to("read the parser", agents::says("Read.")),
    ]);
    desk.writes("elsewhere/shot.png", &png("shot"));
    desk.copies("image/png", &png("x"));
    let mut surface = desk.open();
    surface.type_at("/agents start --name reader read the parser\r");
    surface.wait_for("Started agent 1 (reader)");
    surface.type_at("/agents\r");
    surface.wait_for("\u{25c6} reader");
    // This narrow, a row opens on its details first, and the conversation from there.
    surface.type_at(ENTER);
    surface.wait_for("work with an agent");
    surface.type_at(ENTER);
    surface.wait_for("Agents \u{203a} reader  running");
    surface.type_at(CTRL_V);
    wait_for_words(&mut surface, "A message to an agent cannot carry a file");
    assert_eq!(desk.asked(), 0);
    paste(&mut surface, &desk.path("elsewhere/shot.png"));
    surface.wait_for("shot.png");
    surface.settle(Duration::from_millis(300));
    let screen = surface.screen.text();
    assert!(!screen.contains("[Image"), "{screen}");
    desk.writes("work/go", b"");
}

/// Files go with a message whichever way it reaches the model, and the queue names them.
#[test]
fn a_steered_and_a_queued_message_carry_their_files() {
    let desk = Desk::new(vec![
        running("until [ -e built ]; do sleep 0.05; done"),
        saying("Built."),
        saying("Seen."),
    ]);
    desk.writes("elsewhere/one.png", &png("one"));
    desk.writes("elsewhere/two.png", &png("two"));
    let mut surface = desk.open();
    surface.type_at("start the build\r");
    surface.wait_for("Executing");
    surface.type_at("steer ");
    paste(&mut surface, &desk.path("elsewhere/one.png"));
    surface.wait_for("steer [Image: one.png]");
    surface.type_at(ENTER);
    surface.wait_until_gone("\u{2502} steer");
    surface.type_at("queue ");
    paste(&mut surface, &desk.path("elsewhere/two.png"));
    surface.wait_for("queue [Image: two.png]");
    surface.type_at("\u{1b}\r");
    surface.wait_until_gone("\u{2502} queue");
    surface.wait_for("\u{25c6} queue [Image: two.png]");

    // It comes back to the prompt with its file, and goes back to its place.
    surface.type_at(OPEN_LAST);
    surface.wait_for("Editing queued message");
    surface.wait_for("\u{2502} [Image: two.png] queue");
    surface.type_at("it");
    surface.type_at(ENTER);
    surface.wait_until_gone("Editing queued message");
    surface.wait_for("\u{25c6} [Image: two.png] queue it");

    desk.writes("work/built", b"");
    surface.wait_for("Seen.");
    finished(&mut surface);
    let requests = desk.mock.requests();
    let users: Vec<_> = requests[2]["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter(|message| message["role"] == "user")
        .map(|message| parts(&message["content"]))
        .collect();
    let [.., steered, queued] = &users[..] else {
        panic!("{users:?}");
    };
    assert_eq!(steered[0], "<png one>");
    assert!(steered[1].contains("steer"), "{steered:?}");
    assert_eq!(*queued, ["<png two>", "queue it"]);
    leave(surface);
}

/// The model is asked nothing it does not take: the line is back with its file, the paste in
/// it is still one, and it can go again as it is.
#[test]
fn a_refused_line_comes_back_with_its_files() {
    let desk = Desk::new(replies(1));
    desk.configures(&json!({
        "providers": { "mock": { "capabilities": { "parts": ["pdf"] } } },
    }));
    desk.writes("work/logo.png", &png("logo"));
    desk.writes("elsewhere/shot.png", &png("shot"));
    let mut surface = desk.open();
    surface.type_at("look at ");
    paste(&mut surface, &desk.path("elsewhere/shot.png"));
    surface.wait_for("look at [Image: shot.png]");
    paste(&mut surface, "and @logo.png too");
    for refused in 1..=2 {
        surface.type_at(ENTER);
        let deadline = Instant::now() + PATIENCE;
        let hint = "remove the file, or change the model with /model";
        while surface.screen.text().matches(hint).count() < refused {
            assert!(Instant::now() < deadline, "{}", surface.screen.text());
            surface.settle(Duration::from_millis(20));
        }
        surface.wait_for("\u{2502} look at [Image: shot.png] and @logo.png too");
    }
    assert_eq!(desk.mock.received(), 0);

    // Without the file it is words, and the pasted `@` among them still names none.
    surface.type_at(&LEFT.repeat(" and @logo.png too".len()));
    surface.type_at(BACKSPACE);
    surface.wait_until_gone("[Image: shot.png]");
    send(&mut surface, &said(0));
    assert_eq!(desk.sent(0), ["look at  and @logo.png too"]);
    leave(surface);
}

#[test]
fn a_resumed_session_shows_what_was_attached_in_it() {
    let desk = Desk::new(replies(1));
    desk.writes("elsewhere/shot.png", &png("shot"));
    let mut surface = desk.open();
    paste(&mut surface, &desk.path("elsewhere/shot.png"));
    surface.wait_for("[Image: shot.png]");
    surface.type_at("what is this?");
    send(&mut surface, &said(0));
    leave(surface);

    let id = only_session(&desk.at("home"));
    let mut surface = desk.open_with(&["session", "resume", &id], |_| {});
    surface.wait_for("what is this?");
    surface.wait_for("Image \u{b7} shot.png");
    leave(surface);
}

/// A black image of 80 by 40 pixels.
const SHOT: &str = "iVBORw0KGgoAAAANSUhEUgAAAFAAAAAoAQAAAABBG0CsAAAADklEQVR42mNgGAVDEQAAAbgAAdYa3E4AAAAASUVORK5CYII=";

/// Send an image in a terminal that answers as kitty does and has `env`, resume the session
/// in another one, and give what each was sent.
fn sent_an_image(env: &[(&str, &str)]) -> (Desk, [String; 2]) {
    let desk = Desk::new(replies(1));
    desk.writes("elsewhere/shot.png", &STANDARD.decode(SHOT).expect("a PNG"));
    let (work, home) = (desk.at("work"), desk.at("home"));
    let open = |args: &[&str]| {
        let set = |command: &mut CommandBuilder| {
            for (name, value) in env {
                command.env(name, value);
            }
        };
        let mut surface = Surface::launch(
            "servo",
            &work,
            &home,
            args,
            &desk.mock,
            set,
            Terminal::Kitty,
        );
        // One whose cells are 10 by 20 pixels.
        let size = PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 800,
            pixel_height: 480,
        };
        surface.master.resize(size).expect("the window has a size");
        surface.wait_until_ready();
        surface
    };
    let closes = |mut surface: Surface| {
        surface.wait_until_idle();
        surface.settle(Duration::from_millis(500));
        surface.type_at("/quit\r");
        assert_eq!(surface.wait_for_exit(), 0);
        surface.settle(Duration::from_millis(200));
        surface.raw.clone()
    };

    let mut surface = open(&[]);
    paste(&mut surface, &desk.path("elsewhere/shot.png"));
    surface.wait_for("[Image: shot.png]");
    surface.type_at("what is this?");
    send(&mut surface, &said(0));
    let first = closes(surface);
    let id = only_session(&home);
    let mut surface = open(&["session", "resume", &id]);
    surface.wait_for("Image \u{b7} shot.png");
    let second = closes(surface);
    (desk, [first, second])
}

#[test]
fn an_image_is_drawn_in_a_terminal_that_shows_them() {
    let (_desk, sent) = sent_an_image(&[("TERM", "xterm-kitty")]);
    for sent in sent {
        // 80 by 40 pixels in cells of 10 by 20.
        assert!(sent.contains("\u{1b}_Gq=2,a=T,U=1,f=100,i=1,c=8,r=2,m=0;"));
        assert!(sent.contains("\u{10eeee}\u{305}\u{305}"), "its first cell");
        assert!(sent.contains("\u{10eeee}\u{30d}\u{33f}"), "its last cell");
        let freed = sent.rfind("\u{1b}_Gq=2,a=d,d=I,i=1\u{1b}\\");
        let left = sent.rfind("\u{1b}[?1049l");
        assert!(freed.is_some() && freed < left, "it is freed at the end");
    }
}

#[test]
fn a_terminal_that_shows_no_images_is_sent_none() {
    let others: [&[(&str, &str)]; 2] = [&[], &[("TERM", "xterm-kitty"), ("ZELLIJ", "0")]];
    for env in others {
        let (_desk, sent) = sent_an_image(env);
        for sent in sent {
            assert!(!sent.contains("\u{1b}_G"), "{env:?}");
            assert!(!sent.contains('\u{10eeee}'), "{env:?}");
        }
    }
}

/// The specification asks for 50 ms at the 95th percentile for an image of 5 MiB from the
/// clipboard, and for 150 ms for a pasted path of 32 MiB. A debug build beside the other tests
/// takes longer, so the bounds here only catch what is slow in kind.
#[test]
fn a_large_file_is_on_the_line_soon() {
    const TIMES: usize = 20;
    let desk = Desk::new(Vec::new());
    let sized = |mark: &str, mib: usize| {
        let mut bytes = png(mark);
        bytes.resize(mib * 1024 * 1024, 7);
        bytes
    };
    desk.copies("image/png", &sized("copied", 5));
    desk.writes("elsewhere/large.png", &sized("large", 32));
    let large = desk.path("elsewhere/large.png");
    let mut surface = desk.open();
    let mut measure = |what: &str, bound: u128, attach: &dyn Fn(&mut Surface)| {
        let mut took: Vec<u128> = (0..TIMES)
            .map(|_| {
                let started = Instant::now();
                attach(&mut surface);
                surface.wait_for("[Image");
                let took = started.elapsed().as_millis();
                clear(&mut surface, "[Image");
                took
            })
            .collect();
        took.sort_unstable();
        let p95 = took[(TIMES * 95).div_ceil(100) - 1];
        println!("{what} took {p95} ms at the 95th percentile: {took:?}");
        assert!(p95 <= bound, "{what}: {took:?}");
    };
    // It includes what the stand-in takes, which is started twice.
    measure("the clipboard", 1_000, &|surface| surface.type_at(CTRL_V));
    measure("a pasted path", 3_000, &|surface| paste(surface, &large));
    leave(surface);
}

#[test]
fn the_spinner_is_an_image_in_a_terminal_that_shows_them() {
    let desk = Desk::new(vec![slow_reply()]);
    let set = |command: &mut CommandBuilder| {
        command.env("TERM", "xterm-kitty");
        command.env("COLORTERM", "truecolor");
    };
    let (work, home) = (desk.at("work"), desk.at("home"));
    let mut surface = Surface::launch("servo", &work, &home, &[], &desk.mock, set, Terminal::Kitty);
    let size = PtySize {
        rows: 24,
        cols: 80,
        pixel_width: 800,
        pixel_height: 480,
    };
    surface.master.resize(size).expect("the window has a size");
    surface.wait_until_ready();
    surface.type_at("ask something slow\r");
    surface.wait_for("\u{25c6} ask something slow");
    surface.settle(Duration::from_secs(1));

    let sent = surface.raw.clone();
    // Two cells, the first frame's number, and every frame once.
    assert!(
        sent.contains("\u{1b}_Gq=2,a=T,U=1,f=100,i=6160384,c=2,r=1,"),
        "no frame"
    );
    assert_eq!(sent.matches(",c=2,r=1,").count(), 21);
    assert!(sent.contains("\u{10eeee}\u{305}\u{30d}"), "its second cell");
    assert!(
        !sent.contains('\u{f5ee0}'),
        "the stand-in never reaches the terminal"
    );
}
