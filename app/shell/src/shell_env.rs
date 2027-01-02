//! The environment of the owner's login shell. An app that Finder starts has almost none, so tools
//! would not be found and keys in variables would be gone. It is kept in memory only.

use std::{
    io::Read as _,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

pub struct Read {
    pub environment: Vec<(String, String)>,
    /// Whether the shell answered. Otherwise it is the app's own environment.
    pub is_of_shell: bool,
}

const LIMIT: Duration = Duration::from_secs(10);
/// No environment is as long as this. macOS gives a program 1 MiB for it.
const MOST: usize = 4 * 1024 * 1024;
/// What says where the shell itself runs is of no use to what the app starts.
const OF_THE_SHELL: [&str; 4] = ["PWD", "OLDPWD", "SHLVL", "_"];

/// The shell of an owner whose environment names none.
const USUAL: &str = if cfg!(target_os = "macos") {
    "/bin/zsh"
} else {
    "/bin/sh"
};

pub fn read() -> Read {
    let program = std::env::var("SHELL").unwrap_or_else(|_| USUAL.into());
    match ask(&program, LIMIT) {
        Some(environment) => Read {
            environment,
            is_of_shell: true,
        },
        None => Read {
            environment: std::env::vars_os()
                .filter_map(|(name, it)| Some((name.into_string().ok()?, it.into_string().ok()?)))
                .collect(),
            is_of_shell: false,
        },
    }
}

/// An interactive shell takes the terminal that the app was started from, or stops the app when it may not. So on Linux,
/// where that is usual, it gets a session of its own, which has no terminal.
fn interactive(program: &str) -> Command {
    if cfg!(target_os = "macos") {
        return Command::new(program);
    }
    let mut apart = Command::new("setsid");
    apart.arg(program);
    apart
}

fn ask(program: &str, limit: Duration) -> Option<Vec<(String, String)>> {
    let mark = format!("servo-{}-{:?}", std::process::id(), Instant::now())
        .replace(|c: char| !c.is_alphanumeric(), "-");
    // Startup files can print, so the environment stands between two marks. They differ, because a shell can
    // have the last word of the line before in its environment, as `_`.
    let (first, last) = (format!("{mark}-first"), format!("{mark}-last"));
    let line = format!("printf '%s\\0' {first}; /usr/bin/env -0; printf '%s\\0' {last}");
    let mut shell = interactive(program)
        .args(["-l", "-i", "-c", &line])
        .current_dir(std::env::home_dir()?)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut output = shell.stdout.take()?;
    // It waits when much is written, and ends once nobody reads any more.
    let (send, parts) = mpsc::sync_channel(4);
    thread::spawn(move || {
        let mut part = [0; 8192];
        while let Ok(n @ 1..) = output.read(&mut part) {
            if send.send(part[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let until = Instant::now() + limit;
    let mut between = Between::new(format!("{first}\0"), format!("{last}\0"));
    // What the shell left running can hold the output open after the second mark, and what its startup files
    // write may never end, so the clock is looked at for each part too.
    let found = loop {
        let left = until.saturating_duration_since(Instant::now());
        let part = (!left.is_zero()).then(|| parts.recv_timeout(left).ok());
        let Some(part) = part.flatten() else {
            break None;
        };
        if between.adds(&part) {
            break Some(parsed(&between.text));
        }
        if between.text.len() > MOST {
            break None;
        }
    };
    // An interactive shell can hold on to the terminate signal, so it is killed.
    let _ = shell.kill();
    let _ = shell.wait();
    found
}

/// Finds what stands between two marks in what comes in parts.
struct Between {
    /// The one to come next.
    mark: Vec<u8>,
    last: Vec<u8>,
    text: Vec<u8>,
    has_begun: bool,
}

impl Between {
    fn new(first: String, last: String) -> Self {
        Self {
            mark: first.into(),
            last: last.into(),
            text: Vec::new(),
            has_begun: false,
        }
    }

    /// Whether `text` is all of it now.
    fn adds(&mut self, part: &[u8]) -> bool {
        // A mark can come in two parts, and what is before that was looked through.
        let mut from = self.text.len().saturating_sub(self.mark.len());
        self.text.extend(part);
        while let Some(at) = self.text[from..]
            .windows(self.mark.len())
            .position(|it| it == self.mark)
        {
            let at = from + at;
            if self.has_begun {
                self.text.truncate(at);
                return true;
            }
            self.text.drain(..at + self.mark.len());
            self.has_begun = true;
            self.mark = std::mem::take(&mut self.last);
            from = 0;
        }
        if !self.has_begun {
            let extra = self.text.len().saturating_sub(self.mark.len());
            self.text.drain(..extra);
        }
        false
    }
}

fn parsed(text: &[u8]) -> Vec<(String, String)> {
    text.split(|it| *it == 0)
        .filter_map(|entry| {
            let entry = String::from_utf8_lossy(entry);
            let (name, value) = entry.split_once('=')?;
            (!name.is_empty() && !OF_THE_SHELL.contains(&name)).then(|| (name.into(), value.into()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn between(parts: &[&[u8]]) -> Option<Vec<u8>> {
        let mut it = Between::new("m\0".into(), "n\0".into());
        let found = parts.iter().any(|part| it.adds(part));
        found.then_some(it.text)
    }

    #[test]
    fn it_stands_between_the_marks() {
        let text = b"welcome\nm\0A=1\0B=x=y\nz\0PWD=/\0_=m\0=no\0n\0bye";
        let whole = between(&[text]).unwrap();
        assert_eq!(
            parsed(&whole),
            [("A".into(), "1".into()), ("B".into(), "x=y\nz".into())]
        );
        // However it comes.
        let single: Vec<&[u8]> = text.chunks(1).collect();
        assert_eq!(between(&single), Some(whole));
    }

    #[test]
    fn nothing_is_found_without_the_second_mark() {
        assert_eq!(between(&[b"m\0A=1\0"]), None);
        assert_eq!(between(&[]), None);
    }

    #[test]
    fn what_comes_before_the_first_mark_is_not_kept() {
        let mut it = Between::new("m\0".into(), "n\0".into());
        assert!(!it.adds(&[b'x'; 10_000]));
        assert_eq!(it.text.len(), 2);
    }

    #[test]
    fn a_shell_that_never_stops_writing_is_given_up() {
        use std::os::unix::fs::PermissionsExt as _;
        let shell = std::env::temp_dir().join(format!("servo-endless-{}", std::process::id()));
        std::fs::write(&shell, "#!/bin/sh\nexec yes\n").unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).unwrap();
        let began = Instant::now();
        let limit = Duration::from_millis(300);
        assert!(ask(shell.to_str().unwrap(), limit).is_none());
        assert!((limit..LIMIT).contains(&began.elapsed()));
        std::fs::remove_file(shell).unwrap();
    }

    #[test]
    fn a_shell_that_does_not_start_or_answer_gives_nothing() {
        assert!(ask("/nowhere/shell", LIMIT).is_none());
        // `true` ends without a word.
        assert!(ask("/usr/bin/true", LIMIT).is_none());
    }

    #[test]
    fn a_shell_gives_its_environment() {
        let found = ask("/bin/sh", LIMIT).unwrap();
        assert!(found.iter().any(|(name, _)| name == "PATH"));
        assert!(
            found
                .iter()
                .all(|(name, _)| !OF_THE_SHELL.contains(&name.as_str()))
        );
    }
}
