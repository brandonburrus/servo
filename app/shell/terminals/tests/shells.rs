//! Real shells, as the app starts them.

use servo_agent_app_terminals::{Open, Said, Size, Terminal};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};

struct Shell {
    it: Terminal,
    said: Receiver<Said>,
    text: String,
    runs: Vec<Option<String>>,
}

fn folder(name: &str) -> PathBuf {
    let it = std::env::temp_dir().join(format!("servo-terminals-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&it);
    fs::create_dir_all(it.join("work")).unwrap();
    it.canonicalize().unwrap()
}

fn open(shell: &str, home: &Path) -> Shell {
    let (send, said) = channel();
    let open = Open {
        shell: shell.into(),
        folder: home.join("work"),
        size: Size {
            columns: 80,
            rows: 24,
        },
        marks: home.join("marks"),
    };
    let it = Terminal::open(&open, move |it| drop(send.send(it))).unwrap();
    Shell {
        it,
        said,
        text: String::new(),
        runs: Vec::new(),
    }
}

impl Shell {
    fn until(&mut self, what: &str, is: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !is(self) {
            let left = end.saturating_duration_since(Instant::now());
            match self.said.recv_timeout(left) {
                Ok(Said::Shows(it)) => {
                    self.text.push_str(&String::from_utf8_lossy(&it));
                    self.it.taken();
                }
                Ok(Said::Runs(it)) => self.runs.push(it),
                Ok(Said::Over) => self.text.push_str("<over>"),
                Err(_) => panic!(
                    "never: {what}. It showed {:?} and ran {:?}",
                    self.text, self.runs
                ),
            }
        }
    }
    fn shows(&mut self, text: &str) {
        self.until(text, |it| it.text.contains(text));
    }
}

fn found(shells: &[&str]) -> Option<String> {
    shells
        .iter()
        .find(|it| Path::new(it).is_file())
        .map(|it| (*it).to_owned())
}

/// What a command printed stands between two marks, and the shell works in the folder.
fn marks_commands(shell: &str, home: &Path) {
    let mut it = open(shell, home);
    it.shows("\x1b]133;A");
    it.it.write(b"echo a'42'b; pwd\r");
    it.shows("\x1b]133;C");
    let place = format!("a42b\r\n{}\r\n", home.join("work").display());
    it.shows(&place);
    it.until("the next prompt", |it| {
        let after = it.text.split_once(&place).map_or("", |it| it.1);
        after.contains("\x1b]133;D") && after.contains("\x1b]133;A")
    });
    // How a command ended stands in the mark after it.
    it.it.write(b"sh -c 'exit 42'\r");
    it.shows("\x1b]133;D;42");
    it.it.write(b"exit\r");
    it.shows("<over>");
}

#[test]
fn bash_marks_its_commands() {
    let home = folder("bash");
    // What the owner runs before each prompt says nothing of the command.
    fs::write(home.join(".bash_profile"), "PROMPT_COMMAND=true\n").unwrap();
    marks_commands("/bin/bash", &home);
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn zsh_marks_its_commands() {
    // macOS always has it.
    let Some(zsh) = found(&["/bin/zsh", "/usr/bin/zsh"]) else {
        return;
    };
    let home = folder("zsh");
    marks_commands(&zsh, &home);
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn fish_marks_its_commands() {
    let Some(fish) = found(&[
        "/opt/homebrew/bin/fish",
        "/usr/local/bin/fish",
        "/usr/bin/fish",
    ]) else {
        return;
    };
    let home = folder("fish");
    marks_commands(&fish, &home);
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn it_says_what_runs_and_control_c_stops_it() {
    let home = folder("runs");
    let mut it = open("/bin/bash", &home);
    it.shows("\x1b]133;A");
    it.it.write(b"sleep 60\r");
    it.until("it runs", |it| it.runs == [Some("sleep 60".into())]);
    it.it.write(b"\x03");
    it.until("nothing runs", |it| it.runs.last() == Some(&None));
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn what_writes_without_end_waits_for_the_page() {
    let home = folder("flood");
    let mut it = open("/bin/bash", &home);
    it.shows("\x1b]133;A");
    it.it.write(b"yes\r");
    it.shows("y\r\ny\r\n");
    // One part is on its way, and no other comes before it is taken.
    let mut parts = 0;
    while let Ok(said) = it.said.recv_timeout(Duration::from_millis(500)) {
        parts += usize::from(matches!(said, Said::Shows(_)));
    }
    assert!(parts <= 1);
    it.it.taken();
    it.it.write(b"\x03");
    let before = it.text.len();
    it.until("a prompt", |it| it.text[before..].contains("\x1b]133;A"));
    assert!(it.text.len() - before < 2 * 1024 * 1024);
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn closing_it_ends_what_runs_in_it() {
    let home = folder("close");
    let mut it = open("/bin/bash", &home);
    it.shows("\x1b]133;A");
    let file = home.join("beats");
    it.it
        .write(b"while sleep 0.05; do echo x >> ../beats; done\r");
    let end = Instant::now() + Duration::from_secs(10);
    while !file.exists() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(it);
    std::thread::sleep(Duration::from_millis(500));
    let size = fs::metadata(&file).unwrap().len();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(fs::metadata(&file).unwrap().len(), size);
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn a_folder_that_is_gone_is_said() {
    let open = Open {
        shell: "/bin/bash".into(),
        folder: "/nowhere/at/all".into(),
        size: Size {
            columns: 80,
            rows: 24,
        },
        marks: std::env::temp_dir(),
    };
    let error = Terminal::open(&open, |_| {}).err().unwrap();
    assert!(
        error
            .to_string()
            .contains("/nowhere/at/all is not there any more")
    );
}
