//! Who is on the other end of an invocation: a token for every call, job, and
//! command the owner typed.
//!
//! A command reaches the socket with the token of whatever started it, so a loop
//! left in the background is known by the call it came from, not by the call that
//! happens to be running when it speaks. That is what stops it from using the
//! permission of a later call.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use servo_agent_plugin_sdk::{CallId, FileRule};

use crate::permissions::ModelOnlyPlace;
use subtle::ConstantTimeEq as _;
use tokio_util::sync::CancellationToken;

use super::lineage::Root;
use super::pictures::Pictures;
use crate::shell::CallClock;

/// What started the process that holds a token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    /// A `bash` call the model made.
    Model,
    /// A command the owner typed, which no permission applies to.
    Owner,
    /// A background job.
    Job,
    /// A line of a plugin, which was read and settled as one of the model's is.
    Plugin,
}

/// What interrupts a call, until the call goes on as a background job: no turn's end
/// stops that, nor a command that was already running in it.
#[derive(Clone, Debug)]
pub(crate) struct Interrupt {
    cancel: CancellationToken,
    released: Arc<AtomicBool>,
}

impl From<CancellationToken> for Interrupt {
    fn from(cancel: CancellationToken) -> Self {
        Self {
            cancel,
            released: Arc::default(),
        }
    }
}

impl Interrupt {
    pub(crate) fn is_cancelled(&self) -> bool {
        !self.released.load(Ordering::SeqCst) && self.cancel.is_cancelled()
    }

    /// Resolve once the call is interrupted.
    pub(crate) async fn cancelled(&self) {
        self.cancel.cancelled().await;
        if self.released.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
    }

    fn release(&self) {
        self.released.store(true, Ordering::SeqCst);
    }
}

/// One holder of a token.
#[derive(Clone, Debug)]
pub(crate) struct Caller {
    pub(crate) origin: Origin,
    /// The call the invocations belong to. A job has none of its own.
    pub(crate) call_id: Option<CallId>,
    /// Interrupts the call.
    pub(crate) cancel: Interrupt,
    /// Only a live model bash call on an owner-capable surface may ask questions.
    pub(crate) questions: bool,
    /// What the call is timed out by, which a command that waits may pause. A job
    /// and a person's own command have no timeout.
    pub(crate) clock: Option<Arc<CallClock>>,
    pub(crate) live: Arc<AtomicBool>,
    /// The commands whose permission is settled, with `None` for a word that was
    /// not known when it was.
    pub(crate) settled: Arc<Vec<Vec<Option<String>>>>,
    /// Places on the line a command only its own model line may use was named.
    pub(crate) model_only: Arc<Mutex<Vec<ModelOnlyPlace>>>,
    /// The guarded files it was allowed to touch.
    pub(crate) approved: Arc<Vec<FileRule>>,
    /// The process it was given to.
    pub(crate) root: Root,
    /// The owner said no to it. A job could otherwise ask for as long as it runs.
    pub(crate) refused: Arc<AtomicBool>,
    /// Where its commands put pictures for the model.
    pub(crate) pictures: Arc<Pictures>,
}

impl Caller {
    pub(crate) fn new(origin: Origin, call_id: Option<CallId>, cancel: CancellationToken) -> Self {
        Self {
            origin,
            call_id,
            cancel: cancel.into(),
            questions: false,
            clock: None,
            live: Arc::new(AtomicBool::new(true)),
            settled: Arc::default(),
            model_only: Arc::default(),
            approved: Arc::default(),
            root: Root::default(),
            refused: Arc::default(),
            pictures: Arc::default(),
        }
    }

    /// Whoever speaks for no call.
    pub(crate) fn nobody() -> Self {
        Self::new(Origin::Model, None, CancellationToken::new()).ended()
    }

    /// The background job that this call goes on as. It keeps what the call was allowed,
    /// and is asked for and interrupted as a job is.
    fn into_job(self) -> Self {
        self.cancel.release();
        Self {
            settled: self.settled,
            approved: self.approved,
            root: self.root,
            ..Self::new(Origin::Job, None, CancellationToken::new())
        }
    }

    /// The same caller, with nothing of its own left to use.
    pub(crate) fn ended(&self) -> Self {
        Self {
            live: Arc::default(),
            settled: Arc::default(),
            model_only: Arc::default(),
            approved: Arc::default(),
            ..self.clone()
        }
    }

    /// Whether holding its token is worth something, so that who presents it has
    /// to be looked at.
    pub(crate) fn has_privileges(&self) -> bool {
        self.is_live()
            && (self.origin == Origin::Owner
                || !self.settled.is_empty()
                || !self.approved.is_empty())
    }

    pub(crate) fn is_live(&self) -> bool {
        self.live.load(Ordering::SeqCst)
    }

    /// Whether this is the person's command that is running. A job it started is the
    /// person's too, has no call, and is not that command.
    pub(crate) fn is_person(&self) -> bool {
        self.origin == Origin::Owner && self.call_id.is_some() && self.is_live()
    }

    /// Whether the line this came from was already allowed to run `argv`.
    pub(crate) fn has_settled(&self, argv: &[String]) -> bool {
        self.settled.iter().any(|words| spells(words, argv))
    }

    /// Claim the one place on the model's own line that names `name` with `args`, and that
    /// writes out what it reads from `stdin`.
    pub(crate) fn take_model_only(
        &self,
        name: &str,
        args: &[String],
        stdin: &[u8],
    ) -> Result<(), String> {
        if self.origin == Origin::Job {
            return Err(format!(
                "`{name}` can't run in a job, so run it again on a line of its own"
            ));
        }
        let has_line = match self.origin {
            Origin::Model => self.call_id.is_some(),
            Origin::Plugin => true,
            Origin::Owner | Origin::Job => false,
        };
        if !has_line || !self.is_live() {
            return Err(format!(
                "`{name}` can only run from the model's own command line"
            ));
        }
        let mut places = self
            .model_only
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let says = |place: &ModelOnlyPlace| {
            place.name == name
                && place.all_known
                && place.argv.len() == args.len()
                && place
                    .argv
                    .iter()
                    .zip(args)
                    .all(|(word, arg)| word.as_deref() == Some(arg.as_str()))
        };
        if let Some(place) = places
            .iter_mut()
            .find(|place| !place.used && says(place) && place.input.is(stdin))
        {
            place.used = true;
            return Ok(());
        }
        if places.iter().any(|place| !place.used && says(place)) {
            return Err(format!(
                "`{name}` was given input that is not written out on the line, so use a \
                 here-document with a quoted end, such as <<'END'"
            ));
        }
        let mut named = places.iter().filter(|place| place.name == name).peekable();
        if named.peek().is_none() {
            return Err(format!("`{name}` was not on the model's own line"));
        }
        if named.clone().any(|place| !place.all_known) {
            return Err(format!(
                "`{name}` has an argument known only when the line runs, so write it out on the line"
            ));
        }
        if named.any(|place| place.used) {
            return Err("This was already used on this line".to_owned());
        }
        Err(format!("`{name}` was not on the model's own line"))
    }
}

/// Whether `words` can come out as `argv`, when an unknown word can be any number
/// of them.
fn spells(words: &[Option<String>], argv: &[String]) -> bool {
    let (mut word, mut arg) = (0, 0);
    // Where to go back to when a word does not match: just past the last unknown
    // one, which then takes one argument more.
    let mut retry: Option<(usize, usize)> = None;
    while arg < argv.len() {
        match words.get(word) {
            Some(None) => {
                retry = Some((word + 1, arg));
                word += 1;
            }
            Some(Some(known)) if *known == argv[arg] => {
                word += 1;
                arg += 1;
            }
            _ => match retry {
                Some((after, taken)) => {
                    retry = Some((after, taken + 1));
                    word = after;
                    arg = taken + 1;
                }
                None => return false,
            },
        }
    }
    words[word..].iter().all(Option::is_none)
}

/// How many holders that ended are still told apart. Past it the oldest are
/// forgotten, and a process one of them left behind is refused.
const REMEMBERED: usize = 4096;

/// Every token given out for a session, for as long as it is open.
///
/// One whose holder ended still says who is calling. Forgetting it would turn a
/// background process that reads its context into one that is refused.
#[derive(Default)]
pub(crate) struct Callers {
    held: Mutex<Vec<(String, Caller)>>,
}

impl Callers {
    pub(crate) fn admit(&self, token: String, caller: Caller) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        for (_, ended) in held.iter_mut().filter(|(_, caller)| !caller.is_live()) {
            // What it was allowed ended with it.
            ended.settled = Arc::default();
            ended.approved = Arc::default();
        }
        if held.len() >= REMEMBERED
            && let Some(oldest) = held.iter().position(|(_, caller)| !caller.is_live())
        {
            held.remove(oldest);
        }
        held.push((token, caller));
    }

    /// Who holds `token`. Every one given out is compared in constant time.
    pub(crate) fn find(&self, token: &str) -> Option<Caller> {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(held, _)| held.as_bytes().ct_eq(token.as_bytes()).into())
            .map(|(_, caller)| caller.clone())
            .next()
    }

    /// Have the call that holds the token of `pass` go on as a background job, with the
    /// same token. The answer is the job's pass, and that of the call says nothing more.
    pub(crate) fn hand_over(&self, pass: &Pass) -> Pass {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let holder = held
            .iter_mut()
            .map(|(_, caller)| caller)
            .find(|caller| Arc::ptr_eq(&caller.live, &pass.live));
        match holder {
            Some(caller) => {
                *caller = caller.clone().into_job();
                Pass::new(pass.env.clone(), caller)
            }
            // It was given no token, so there is nothing to keep alive.
            None => Pass {
                env: pass.env.clone(),
                root: pass.root.clone(),
                live: Arc::default(),
            },
        }
    }

    /// The running call named `call_id`.
    pub(crate) fn running(&self, call_id: &CallId) -> Option<Caller> {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .rev()
            .map(|(_, caller)| caller)
            .find(|caller| caller.call_id.as_ref() == Some(call_id) && caller.is_live())
            .cloned()
    }
}

/// A token of its own for one process, dead once this is dropped.
pub(crate) struct Pass {
    pub(crate) env: Vec<(String, String)>,
    /// Told which process it was given to.
    pub(crate) root: Root,
    live: Arc<AtomicBool>,
}

impl Pass {
    pub(super) fn new(env: Vec<(String, String)>, caller: &Caller) -> Self {
        Self {
            env,
            root: caller.root.clone(),
            live: Arc::clone(&caller.live),
        }
    }
}

impl Drop for Pass {
    fn drop(&mut self) {
        self.live.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<Option<String>> {
        line.split(' ')
            .map(|word| (word != "?").then(|| word.to_owned()))
            .collect()
    }

    fn argv(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn a_command_for_a_written_line_runs_once_on_one_of_the_model_or_a_plugin() {
        for (origin, call, runs) in [
            (Origin::Model, Some(CallId::new("call_1")), true),
            (Origin::Model, None, false),
            (Origin::Plugin, None, true),
            (Origin::Job, None, false),
        ] {
            let mut caller = Caller::new(origin, call, CancellationToken::new());
            caller.model_only = Arc::new(Mutex::new(vec![ModelOnlyPlace {
                name: "memory".to_owned(),
                argv: words("show port"),
                all_known: true,
                input: crate::permissions::LineInput::Unwritten,
                used: false,
            }]));
            let args = argv("show port");
            let ran = caller.take_model_only("memory", &args, b"");
            assert_eq!(ran.is_ok(), runs, "{origin:?}: {ran:?}");
            assert!(caller.take_model_only("memory", &args, b"").is_err());
            assert!(
                caller
                    .ended()
                    .take_model_only("memory", &args, b"")
                    .is_err()
            );
        }
    }

    #[test]
    fn a_settled_line_covers_only_the_commands_it_can_come_out_as() {
        for (settled, invoked, covered) in [
            ("mcp-x create", "mcp-x create", true),
            ("mcp-x create", "mcp-x create --all", false),
            ("mcp-x create", "mcp-x delete", false),
            ("mcp-x ?", "mcp-x", true),
            ("mcp-x ?", "mcp-x delete everything", true),
            ("mcp-x ? --dry", "mcp-x delete everything --dry", true),
            ("mcp-x ? --dry", "mcp-x delete everything", false),
            ("job ? -- ?", "job start -- npm install", true),
        ] {
            assert_eq!(
                spells(&words(settled), &argv(invoked)),
                covered,
                "{settled}: {invoked}"
            );
        }
    }

    #[test]
    fn many_unknown_words_are_matched_without_trying_every_split() {
        let mut settled = vec![Some("mcp-x".to_owned())];
        settled.extend(vec![None; 40]);
        settled.push(Some("end".to_owned()));
        let mut invoked = vec!["mcp-x".to_owned()];
        invoked.extend(vec!["1".to_owned(); 2000]);
        assert!(!spells(&settled, &invoked));
        invoked.push("end".to_owned());
        assert!(spells(&settled, &invoked));
    }

    #[test]
    fn holders_that_ended_are_forgotten_in_time_and_running_ones_are_not() {
        let callers = Callers::default();
        let caller = |id: &str| {
            let mut caller = Caller::new(
                Origin::Model,
                Some(CallId::from(id)),
                CancellationToken::new(),
            );
            caller.settled = Arc::new(vec![words("a")]);
            caller
        };
        callers.admit("running".to_owned(), caller("call_0"));
        for index in 0..REMEMBERED + 10 {
            let ended = caller(&format!("call_{}", index + 1));
            let pass = Pass::new(Vec::new(), &ended);
            callers.admit(format!("token_{index}"), ended);
            drop(pass);
        }
        assert!(callers.find("running").expect("held").is_live());
        assert!(callers.find("token_0").is_none());
        let recent = callers.find(&format!("token_{REMEMBERED}")).expect("held");
        assert!(!recent.is_live() && !recent.has_settled(&argv("a")));
        assert!(callers.held.lock().expect("held").len() <= REMEMBERED + 1);
    }

    #[test]
    fn a_token_names_its_holder_after_the_holder_ended() {
        let callers = Callers::default();
        let caller = Caller::new(
            Origin::Model,
            Some(CallId::from("call_1")),
            CancellationToken::new(),
        );
        let pass = Pass::new(Vec::new(), &caller);
        callers.admit("a".repeat(64), caller);

        assert!(callers.find("wrong").is_none());
        assert!(callers.find(&"a".repeat(64)).expect("held").is_live());
        assert!(callers.running(&CallId::from("call_1")).is_some());

        drop(pass);
        assert!(!callers.find(&"a".repeat(64)).expect("held").is_live());
        assert!(callers.running(&CallId::from("call_1")).is_none());
    }
}
