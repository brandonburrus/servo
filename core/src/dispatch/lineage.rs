//! Whether a process really is one that a call started.
//!
//! A token travels in the environment, and on macOS one process can read another's.
//! So a process an earlier call left behind could pick up the token of a command the
//! owner typed. Being a descendant of the call's own shell is what it cannot fake.

#[cfg(not(target_os = "linux"))]
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// The process runs, and nothing can say which one it is.
const UNREPORTED: u32 = u32::MAX;
/// No process has started, or its number is not known yet.
const STARTING: u32 = 0;

/// How long a process that started is waited on for its number. It is written as
/// soon as the spawn returns, so only a stalled machine takes this long.
const PATIENCE: Duration = Duration::from_secs(1);

/// The longest chain of parents followed.
const GENERATIONS: usize = 256;

/// The process one token was given to.
#[derive(Clone, Debug)]
pub(crate) struct Root(Arc<AtomicU32>);

impl Default for Root {
    fn default() -> Self {
        Self(Arc::new(AtomicU32::new(STARTING)))
    }
}

impl Root {
    /// One that every process counts as started by.
    pub(crate) fn any() -> Self {
        Self(Arc::new(AtomicU32::new(UNREPORTED)))
    }

    /// A process is about to be spawned.
    pub(crate) fn starting(&self) {
        self.0.store(STARTING, Ordering::SeqCst);
    }

    /// It was, as `pid`. An executor that cannot say leaves nothing to check.
    pub(crate) fn started(&self, pid: Option<u32>) {
        self.0.store(pid.unwrap_or(UNREPORTED), Ordering::SeqCst);
    }

    /// Whether `peer` is this process or came from it.
    pub(crate) async fn started_by(&self, peer: Option<u32>) -> bool {
        let waited = tokio::time::timeout(PATIENCE, async {
            loop {
                match self.0.load(Ordering::SeqCst) {
                    STARTING => tokio::time::sleep(Duration::from_millis(2)).await,
                    known => return known,
                }
            }
        })
        .await;
        match (waited, peer) {
            (Ok(UNREPORTED), _) => true,
            (Ok(root), Some(peer)) => {
                root == peer
                    || tokio::task::spawn_blocking(move || descends(peer, root))
                        .await
                        .unwrap_or(false)
            }
            _ => false,
        }
    }
}

fn descends(peer: u32, root: u32) -> bool {
    let parents = parents();
    let mut pid = peer;
    for _ in 0..GENERATIONS {
        match parents(pid) {
            Some(parent) if parent == root => return true,
            // The first process has no parent, and one whose own parent ended is
            // handed to it, so the chain ends here either way.
            Some(parent) if parent > 1 => pid = parent,
            _ => return false,
        }
    }
    false
}

/// Who started each process, as far as the system says.
#[cfg(target_os = "linux")]
fn parents() -> impl Fn(u32) -> Option<u32> {
    |pid| {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // The name is in parentheses and can hold any character, so what follows
        // it is found from the end.
        let (_, rest) = stat.rsplit_once(')')?;
        rest.split_whitespace().nth(1)?.parse().ok()
    }
}

#[cfg(not(target_os = "linux"))]
fn parents() -> impl Fn(u32) -> Option<u32> {
    let listed = std::process::Command::new("/bin/ps")
        .args(["-axo", "pid=,ppid="])
        .stdin(std::process::Stdio::null())
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default();
    let table: HashMap<u32, u32> = listed
        .lines()
        .filter_map(|line| {
            let mut numbers = line.split_whitespace().map(str::parse);
            Some((numbers.next()?.ok()?, numbers.next()?.ok()?))
        })
        .collect();
    move |pid| table.get(&pid).copied()
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::CommandExt as _;

    use super::*;

    #[tokio::test]
    async fn a_process_belongs_to_the_one_that_started_it_and_to_no_other() {
        let mut child = std::process::Command::new("sh")
            .args(["-c", "sleep 30 & wait"])
            .process_group(0)
            .spawn()
            .expect("a shell");
        let mut other = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("another");
        let own = Root::default();
        own.starting();
        let late = own.clone();
        let pid = child.id();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            late.started(Some(pid));
        });

        assert!(own.started_by(Some(pid)).await, "the process itself");
        let grandchild = loop {
            let found = std::process::Command::new("pgrep")
                .args(["-P", &pid.to_string()])
                .output()
                .expect("pgrep");
            if let Ok(found) = String::from_utf8_lossy(&found.stdout).trim().parse::<u32>() {
                break found;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        assert!(own.started_by(Some(grandchild)).await);
        assert!(!own.started_by(Some(other.id())).await);
        assert!(!own.started_by(None).await);

        let _ = nix::sys::signal::killpg(
            nix::unistd::Pid::from_raw(pid as i32),
            nix::sys::signal::Signal::SIGKILL,
        );
        let _ = child.wait();
        let _ = other.kill();
        let _ = other.wait();
    }

    #[tokio::test]
    async fn nothing_belongs_to_a_process_that_has_not_started() {
        let root = Root::default();
        assert!(!root.started_by(Some(std::process::id())).await);
        assert!(!root.started_by(None).await);
    }

    #[tokio::test]
    async fn an_executor_that_cannot_say_leaves_nothing_to_check() {
        let root = Root::default();
        root.starting();
        root.started(None);
        assert!(root.started_by(None).await);
    }
}
