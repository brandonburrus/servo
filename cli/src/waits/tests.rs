use std::sync::Mutex;

use servo_agent_plugin_sdk::OwnerNeed;

use super::*;

/// Far more than any line here takes to come.
const FOREVER: Duration = Duration::from_secs(10);
const LOOK: Duration = Duration::from_millis(1);

/// A plugin that waits for its owner while it is told to.
#[derive(Default)]
struct Keychain {
    waits: Mutex<bool>,
    /// Whether it says nothing of its own about it.
    silent: bool,
    /// How often it was asked.
    asked: Mutex<usize>,
}

impl Keychain {
    /// Start or stop to wait, and return once that has been looked at.
    fn waits(&self, waits: bool) {
        *self.waits.lock().unwrap() = waits;
        self.looked_at();
    }

    fn looked_at(&self) {
        let before = *self.asked.lock().unwrap();
        let started = std::time::Instant::now();
        // The look that is under way can be one of before.
        while *self.asked.lock().unwrap() < before + 2 {
            assert!(started.elapsed() < FOREVER, "nobody asks");
            std::thread::sleep(LOOK);
        }
    }
}

impl StatusContribution for Keychain {
    fn id(&self) -> &str {
        "keychain"
    }

    fn status(&self) -> Option<String> {
        (!self.silent).then(|| "Waiting for you to unlock the keychain".to_owned())
    }

    fn needs_owner(&self) -> Option<OwnerNeed> {
        *self.asked.lock().unwrap() += 1;
        self.waits.lock().unwrap().then_some(OwnerNeed::Keychain)
    }
}

fn told(keychain: &Arc<Keychain>) -> (Waits, mpsc::Receiver<String>) {
    let (say, said) = mpsc::channel();
    let statuses = vec![Arc::clone(keychain) as Arc<dyn StatusContribution>];
    let waits = Waits::tell(statuses, LOOK, move |line| {
        let _ = say.send(line);
    });
    (waits, said)
}

#[test]
fn a_wait_is_said_once_and_again_when_it_is_another() {
    let keychain = Arc::new(Keychain::default());
    let (_waits, said) = told(&keychain);
    keychain.waits(true);

    let line = said.recv_timeout(FOREVER).expect("it says so");
    assert_eq!(line, "servo: Waiting for you to unlock the keychain");
    keychain.looked_at();
    assert!(said.try_recv().is_err(), "once is enough");

    keychain.waits(false);
    keychain.waits(true);
    said.recv_timeout(FOREVER).expect("this is another wait");
}

#[test]
fn a_wait_with_no_status_of_its_own_is_said_by_what_it_needs() {
    let keychain = Arc::new(Keychain {
        silent: true,
        ..Keychain::default()
    });
    let (_waits, said) = told(&keychain);
    keychain.waits(true);

    let line = said.recv_timeout(FOREVER).expect("it says so");
    assert_eq!(line, "servo: Needs you: keychain");
}

/// A status can be there with nothing for its owner to do, as a read that is only slow has.
#[test]
fn nothing_is_said_while_nobody_is_needed() {
    let keychain = Arc::new(Keychain::default());
    let (_waits, said) = told(&keychain);

    keychain.looked_at();

    assert!(said.try_recv().is_err());
}

#[test]
fn nobody_is_asked_once_the_command_is_over() {
    let keychain = Arc::new(Keychain::default());
    let (waits, said) = told(&keychain);
    keychain.looked_at();

    drop(waits);

    // The thread that tells is gone when what it tells with is.
    let ended = said.recv_timeout(FOREVER);
    assert_eq!(ended, Err(mpsc::RecvTimeoutError::Disconnected));
}
