//! What Servo does by itself for the pull requests that it follows.
//!
//! One task per session looks at GitHub, wakes the model once for each thing that is new, and
//! merges. The model does the rest with its command. Servo decides by what it reads and what the
//! owner answered, and never by what a text says or how a turn went.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use servo_agent_plugin_sdk::{
    GitHubProblem, GitHubReader, GitHubRepository, GitHubWriter, GithubState, NoticeKind, OwnTurn,
    OwnerNews, TurnId, Warning,
};

use crate::ask::Ask;
use crate::brief::Brief;
use crate::events::sort;
use crate::git::{Compared, New, Store, format_of, over_ssh};
use crate::pull::{self, Pull, Stands, short};
use crate::settings::Merge;
use crate::track::{
    Answer, Cause, Fact, Fix, Followed, MergeStep, Merges, Running, State, Track, Yes, now_ms,
};
use crate::write::{Merging, Refusal, Writer};

/// How often GitHub is asked while something goes on there, while something is followed, and
/// while the session is only shown.
const BUSY: Duration = Duration::from_secs(30);
const CALM: Duration = Duration::from_secs(120);
const SHOWN: Duration = Duration::from_secs(300);
/// Right after something was changed on GitHub.
const SOON: Duration = Duration::from_secs(5);
/// How long to leave GitHub alone after it said that it was asked too much.
const LIMITED: Duration = Duration::from_secs(300);
/// How long a surface that says nothing more still counts as there.
const THERE: Duration = Duration::from_secs(60);
/// How long GitHub can be out of reach before the owner is told.
const PATIENCE: Duration = Duration::from_secs(600);
/// How long to wait for a check that the commit before had.
const MISSING: Duration = Duration::from_secs(600);
/// How long after a push no check at all is taken for there being none.
const NO_CHECKS: Duration = Duration::from_secs(60);
/// How long to wait for what became of a merge that was asked for and got no answer.
const UNANSWERED: Duration = Duration::from_secs(120);
/// How long GitHub may still show the commit before a push.
const STALE: Duration = Duration::from_secs(60);

/// The end of each reply that Servo posts.
pub(crate) const SIGNED: &str = "Written by Servo";

/// GitHub, and the ways to it, for one look.
pub(crate) struct Way {
    pub(crate) reader: Arc<dyn GitHubReader>,
    pub(crate) repository: GitHubRepository,
}

impl Track {
    /// Have the task run, if it does not.
    pub(crate) fn work(self: &Arc<Self>) {
        let mut state = self.state();
        if state
            .worker
            .as_ref()
            .is_some_and(|task| !task.is_finished())
        {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let track = Arc::clone(self);
        let task = runtime.spawn(async move {
            loop {
                let wait = track.step().await;
                tokio::select! {
                    () = track.wake.notified() => {}
                    () = tokio::time::sleep(wait) => {}
                }
            }
        });
        state.worker = Some(task.abort_handle());
    }

    /// Do what is due, and say how long there is nothing to do after it.
    pub(crate) async fn step(self: &Arc<Self>) -> Duration {
        self.say_restarted();
        let wait = {
            let mut state = self.state();
            let every = every(&state);
            let since = state.looked.map(|looked| looked.elapsed());
            let due = std::mem::take(&mut state.due);
            match (every, since) {
                _ if due => None,
                (None, _) => Some(SHOWN),
                (Some(every), Some(since)) if since < every => Some(every - since),
                _ => None,
            }
        };
        if let Some(wait) = wait {
            return wait;
        }
        let over = |state: &State| state.opening.as_ref().is_some_and(|opening| opening.over);
        let was_over = over(&self.state());
        if let Err(wait) = self.look().await {
            let unseen = was_over
                && self.update(|state| {
                    let opening = state.opening.as_mut();
                    opening.is_some_and(|opening| std::mem::take(&mut opening.over))
                });
            if unseen {
                self.note(
                    "GitHub didn't answer, so Auto-Merge couldn't look for the new pull request. \
                     Run /auto-merge again once it is open",
                );
            }
            return wait;
        }
        self.take_up(was_over).await;
        let numbers: Vec<u64> = {
            let mut state = self.state();
            if let Some(question) = &mut state.question {
                question.current = false;
            }
            state.kept.followed.keys().copied().collect()
        };
        let mut again: Option<Duration> = None;
        for number in numbers {
            let wants = self.attend(number).await;
            again = again.into_iter().chain(wants).min();
        }
        self.drop_old_question();
        let usual = every(&self.state()).unwrap_or(SHOWN);
        match again.filter(|again| *again < usual) {
            Some(again) => {
                self.state().due = true;
                again
            }
            None => usual,
        }
    }

    /// Say once what waits since the last time that Servo ran.
    fn say_restarted(&self) {
        let waits = |state: &State| -> Vec<u64> {
            let waits = |one: &&Followed| {
                one.paused.as_deref() == Some(crate::track::RESTARTED)
                    && !one.told.contains(crate::track::RESTARTED)
            };
            let followed = state.kept.followed.values();
            followed.filter(waits).map(|one| one.number).collect()
        };
        if waits(&self.state()).is_empty() {
            return;
        }
        let numbers = self.update(|state| {
            let numbers = waits(state);
            for number in &numbers {
                if let Some(one) = state.kept.followed.get_mut(number) {
                    one.first(crate::track::RESTARTED);
                }
            }
            numbers
        });
        for number in numbers {
            self.paused_note(number, crate::track::RESTARTED);
        }
    }

    /// Read the session's pull requests.
    ///
    /// # Errors
    ///
    /// GitHub could not be asked, and may be again after that long.
    pub(crate) async fn look(self: &Arc<Self>) -> Result<(), Duration> {
        let reader = match self.able().await {
            Ok((reader, _)) => reader,
            Err(why) => {
                if self.state().elsewhere {
                    self.pause_all(&why);
                }
                return Err(SHOWN);
            }
        };
        let worked = self.ctx.session().map(|own| reader.worked_on(&*own));
        let (branches, numbers) = {
            let state = self.state();
            let default = state
                .place
                .as_ref()
                .map(|place| place.default_branch.clone());
            // Those that were checked out count as the last ones.
            let mut branches = worked.unwrap_or_default();
            branches.retain(|branch| !state.kept.branches.contains(branch));
            branches.extend(state.kept.branches.iter().cloned());
            branches.retain(|branch| Some(branch) != default.as_ref());
            // What was merged or closed stays so, for all that is shown of it.
            let known = |number: &&u64| state.pulls.get(number).is_none_or(Pull::is_open);
            let numbers: Vec<u64> = state.kept.numbers.iter().filter(known).copied().collect();
            (branches, numbers)
        };
        let read = pull::read(&*reader, &branches, &numbers).await;
        let named = match &read {
            Ok(_) => self.named(&*reader).await,
            Err(_) => Ok(Vec::new()),
        };
        let (place, mut pulls) = match read {
            Ok(read) => read,
            Err(problem) => return Err(self.unanswered(&problem)),
        };
        match named {
            Ok(named) => pulls.extend(named),
            Err(problem) => return Err(self.unanswered(&problem)),
        }
        let (offers, gone) = self.update(|state| {
            let first = state.looked.replace(Instant::now()).is_none();
            state.problem = None;
            let default = place.default_branch.clone();
            let owner = place.owner.clone();
            state.place = Some(place);
            let mut fresh = Vec::new();
            // Those that it doesn't have. One that is followed is asked for again, once the
            // owner has said so.
            let there: BTreeSet<u64> = pulls.iter().map(|pull| pull.number).collect();
            let mut gone: Vec<u64> = numbers;
            // One that was just opened can still be unknown there.
            gone.retain(|number| {
                !there.contains(number)
                    && (first
                        || state.pulls.contains_key(number)
                        || state.kept.followed.contains_key(number))
            });
            for number in &gone {
                state.pulls.remove(number);
                if !state.kept.followed.contains_key(number) {
                    state.kept.numbers.remove(number);
                }
            }
            for pull in pulls {
                let own = pull.branch != default && !pull.forked;
                if !own {
                    continue;
                }
                let known = state.kept.numbers.contains(&pull.number);
                let opening = state.opening.as_mut().filter(|_| !known);
                let asked_for = opening.filter(|opening| opening.is_new(&pull, &owner));
                if let Some(opening) = asked_for {
                    opening.found.insert(pull.number);
                } else if !known && !branches.contains(&pull.branch) {
                    // Only a command named it, which makes it nobody's.
                    continue;
                } else if !known && state.kept.looked && pull.is_open() {
                    fresh.push(pull.number);
                }
                state.kept.numbers.insert(pull.number);
                // Right after a push GitHub can still answer with the commit before it.
                let pushed = state.pushed.get(&pull.number);
                let recent = pushed.is_some_and(|pushed| pushed.elapsed() < STALE);
                let followed = state.kept.followed.get(&pull.number);
                let before = |one: &Followed| one.last != pull.head && one.own.contains(&pull.head);
                if recent && pull.is_open() && followed.is_some_and(before) {
                    continue;
                }
                state.pulls.insert(pull.number, pull);
            }
            state.kept.looked = true;
            fresh.retain(|number| !state.kept.followed.contains_key(number));
            (fresh, gone)
        });
        for number in gone {
            self.pause(number, "GitHub no longer has it");
        }
        // Until the owner has chosen what it does, it is not theirs yet.
        if self.hub.config().defaults.is_some() {
            for number in offers {
                self.offer(number);
            }
        }
        Ok(())
    }

    /// The pull requests whose address a command printed while one is to be opened, once no turn
    /// runs. Each is asked for once, and by itself: GitHub answers nothing at all when one of
    /// several is not there, and anything can stand in what a command prints.
    async fn named(&self, reader: &dyn GitHubReader) -> Result<Vec<Pull>, GitHubProblem> {
        let named: Vec<u64> = {
            let state = self.state();
            let opening = state.opening.as_ref().filter(|_| state.turn.is_none());
            let named = opening.iter().flat_map(|opening| &opening.named);
            let is_new = |number: &&u64| !state.kept.numbers.contains(number);
            named.filter(is_new).copied().collect()
        };
        let mut pulls = Vec::new();
        for number in &named {
            match pull::read(reader, &[], &[*number]).await {
                Ok((_, found)) => pulls.extend(found),
                Err(GitHubProblem::NoSuch) => {}
                Err(problem) => return Err(problem),
            }
        }
        if let Some(opening) = &mut self.state().opening {
            opening.named.retain(|number| !named.contains(number));
        }
        Ok(pulls)
    }

    /// Pause everything that is followed.
    fn pause_all(&self, why: &str) {
        let numbers: Vec<u64> = self.state().kept.followed.keys().copied().collect();
        for number in numbers {
            self.pause(number, why);
        }
    }

    fn unanswered(self: &Arc<Self>, problem: &GitHubProblem) -> Duration {
        let says = problem.to_string();
        let late = self.update(|state| {
            state.looked = Some(Instant::now());
            let since = match &mut state.problem {
                Some((since, known)) => {
                    known.clone_from(&says);
                    *since
                }
                none => none.insert((Instant::now(), says.clone())).0,
            };
            since.elapsed() >= PATIENCE
        });
        if late {
            self.pause_all(&format!("GitHub can't be asked: {says}"));
        }
        match problem {
            GitHubProblem::RateLimit => LIMITED,
            _ => BUSY,
        }
    }

    /// Do the next thing for one that is followed. Says when to look again, if that is sooner
    /// than usual.
    async fn attend(self: &Arc<Self>, number: u64) -> Option<Duration> {
        let (reader, repository) = self.able().await.ok()?;
        let way = Way { reader, repository };
        let (followed, pull) = self.both(number)?;
        if !pull.is_open() {
            self.finished(&followed, &pull);
            return None;
        }
        if followed.paused.is_some() {
            return None;
        }
        match self.next(&way, pull).await {
            Ok(again) => again,
            Err(Wait::Pause(why)) => {
                self.pause(number, &why);
                None
            }
            Err(Wait::Later) => {
                self.keep_question(number);
                None
            }
        }
    }

    pub(crate) fn both(&self, number: u64) -> Option<(Followed, Pull)> {
        let state = self.state();
        let followed = state.kept.followed.get(&number)?.clone();
        Some((followed, state.pulls.get(&number)?.clone()))
    }

    async fn next(self: &Arc<Self>, way: &Way, pull: Pull) -> Result<Option<Duration>, Wait> {
        let number = pull.number;
        let on_github = way.repository.host == "github.com";
        let talk = pull::talk(&*way.reader, number, on_github).await?;
        self.update(|state| state.talks.insert(number, talk));
        self.see(way, &pull).await?;
        let mut causes = self.causes(way, &pull).await?;
        // It hears of what is new under its commands. A question can wait as well.
        let busy = {
            let state = self.state();
            state.turn.is_some() || state.running.is_some()
        };
        if busy {
            return Err(Wait::Later);
        }
        let (followed, _) = self.both(number).ok_or(Wait::Later)?;
        if let Some(merges) = &followed.merges {
            let soon = self.watch_merge(&pull, merges.clone()).await?;
            return Ok(soon.then_some(SOON));
        }
        let here = self.unpushed(way, &pull).await?;
        let checked = !pull.runs() || pull.merges == Some(false);
        if let Some((new, true)) = here.as_ref().filter(|_| checked) {
            causes.push(Cause::Unpushed {
                tip: new.tip.clone(),
                count: new.commits.len(),
            });
        }
        let (fresh, theirs) = sort(&followed, &pull.head, causes);
        self.leave_to_owner(way, &pull, &theirs).await;
        self.name_strangers(&pull);
        let quiet = self.quiet(number, &fresh);
        let at_once = |cause: &Cause| !matches!(cause, Cause::Comment { .. });
        let has_comment = fresh
            .iter()
            .any(|cause| !at_once(cause) && !cause.is_report());
        if fresh.iter().any(at_once) || (has_comment && quiet.is_none()) {
            self.wake(way, &pull, fresh).await?;
            return Ok(None);
        }
        if has_comment {
            return Ok(quiet);
        }
        if !pull.runs() && self.rerun_waiting(way, &pull, &followed).await {
            return Ok(Some(SOON));
        }
        let left = here.map_or(0, |(new, _)| new.commits.len());
        self.state().left_here.insert(number, left);
        let soon = self.toward_merge(way, pull).await?;
        Ok(soon.then_some(SOON))
    }

    /// The commits of `pull` that the project has and GitHub lacks, and whether the model is
    /// woken for them.
    async fn unpushed(&self, way: &Way, pull: &Pull) -> Result<Option<(New, bool)>, Wait> {
        let number = pull.number;
        let Some(wakes) = self.state().unpushed.get(&number).copied() else {
            return Ok(None);
        };
        // The project has GitHub's commits then, so that only what is new crosses over.
        let (store, _) = self.hand_in(way, pull).await?;
        let onto = store.tip(&pull.branch).await.map_err(push_failed)?;
        let compared = store.compare(&self.ctx, &pull.branch, Some(&onto), &pull.base);
        match compared.await.map_err(push_failed)? {
            Compared::New(new) | Compared::Apart(new) => Ok(Some((new, wakes))),
            Compared::Same | Compared::Behind | Compared::Gone => {
                self.state().unpushed.remove(&number);
                Ok(None)
            }
        }
    }

    /// Look at the last commit, when it is a new one: who made it, and what went to GitHub
    /// with it. It makes no difference how it got there.
    async fn see(&self, way: &Way, pull: &Pull) -> Result<(), Wait> {
        let number = pull.number;
        let (followed, _) = self.both(number).ok_or(Wait::Later)?;
        if followed.last == pull.head {
            return Ok(());
        }
        if followed.last.is_empty() || followed.own.contains(&pull.head) {
            self.update(|state| {
                if let Some(one) = state.kept.followed.get_mut(&number) {
                    one.last.clone_from(&pull.head);
                    one.own.insert(pull.head.clone());
                }
            });
            return Ok(());
        }
        let store = self.store(way).await?;
        let branches = [pull.branch.as_str(), pull.base.as_str()];
        store.fetch(&branches).await.map_err(push_failed)?;
        let base = store.tip(&pull.base).await.map_err(push_failed)?;
        if store.tip(&pull.branch).await.map_err(push_failed)? != pull.head {
            // There is another one by now.
            return Err(Wait::Later);
        }
        let clean = store.is_merge_of(&pull.head, &followed.last, &base).await;
        let new = store.since(&pull.head, &followed.last, &base).await;
        let new = new.map_err(push_failed)?;
        // LFS files that are there already are nobody's problem.
        let caution = match clean {
            true => None,
            false => self.caution(&pull.branch, &new).await.unwrap_or_default(),
        };
        let checks = new.changes_checks().filter(|_| !clean);
        self.update(|state| {
            let owner = state.place.as_ref().map(|place| place.owner.clone());
            let talk = state.talks.get(&number).cloned().unwrap_or_default();
            let Some(one) = state.kept.followed.get_mut(&number) else {
                return;
            };
            one.yes = one.yes.take().filter(|_| clean).map(|yes| Yes {
                head: pull.head.clone(),
                ..yes
            });
            let own = |(oid, _): &(String, Option<String>)| one.own.contains(oid);
            let last_own = talk.commits.iter().rposition(own);
            for (_, by) in &talk.commits[last_own.map_or(0, |at| at + 1)..] {
                if *by != owner {
                    let by = by.as_deref().map(|by| format!("@{}", pull::line(by, 60)));
                    one.others
                        .insert(by.unwrap_or_else(|| "somebody else".to_owned()));
                }
            }
            let unasked = |why: &String| format!("Pushed without a question: {why}");
            one.doubts.extend(caution.as_ref().map(unasked));
            one.doubts.extend(checks.clone());
            // The model can push in its own way, so one that it was woken for counts.
            let counts = one.fixes.last().is_some_and(|fix| !fix.over);
            one.pushed(&pull.head, new.commits.clone(), counts);
            state.pushed.insert(number, Instant::now());
        });
        self.record_push(number, &new, None);
        if let Some(caution) = caution {
            self.warn(
                &format!(
                    "New commits on #{number} reached GitHub without a question to you. {caution}"
                ),
                &format!("Look at them on {}", way.repository.pull_url(number)),
            );
        }
        Ok(())
    }

    pub(crate) fn record_push(&self, number: u64, new: &New, turn: Option<&TurnId>) {
        let causes = {
            let state = self.state();
            let one = state.kept.followed.get(&number);
            let fix = one.and_then(|one| one.fixes.last());
            fix.map(|fix| fix.causes.iter().map(recorded).collect::<Vec<_>>())
        };
        self.ctx.record(
            "auto_merge.push",
            json!({
                "number": number,
                "turn": turn,
                "causes": causes.unwrap_or_default(),
                "commits": new.commits.iter().map(|(id, _)| id).collect::<Vec<_>>(),
            }),
        );
    }

    /// Whether a check of `pull` was run again that had to wait for the others.
    async fn rerun_waiting(&self, way: &Way, pull: &Pull, followed: &Followed) -> bool {
        if followed.to_rerun.is_empty() {
            return false;
        }
        let number = pull.number;
        self.update(|state| {
            if let Some(one) = state.kept.followed.get_mut(&number) {
                one.to_rerun.clear();
            }
        });
        for (name, job) in &followed.to_rerun {
            let asked = match self.writer().await {
                Ok(writer) => writer.rerun(*job).await.map_err(|refusal| refusal.says),
                Err(why) => Err(why),
            };
            match asked {
                Ok(()) => self.runs_again(number, name),
                Err(why) => self.left(
                    number,
                    None,
                    &format!("GitHub didn't run {name} on #{number} again: {why}"),
                    &format!("Run it again on {}", way.repository.pull_url(number)),
                ),
            }
        }
        true
    }

    /// GitHub runs a check of `number` again.
    pub(crate) fn runs_again(&self, number: u64, name: &str) {
        self.update(|state| {
            let checks = state.pulls.get_mut(&number).map(|pull| &mut pull.checks);
            for check in checks.into_iter().flatten().filter(|one| one.name == name) {
                check.stands = Stands::Runs;
            }
            state.due = true;
        });
        self.note(&format!("Ran {name} on #{number} again"));
    }

    /// The own repository, with a way to push that nobody else can change.
    pub(crate) async fn store(&self, way: &Way) -> Result<Store, Wait> {
        let login = self.login().await.map_err(Wait::Pause)?;
        let known = self.state().store.clone();
        let store = match known {
            // Whoever signed in or out since then goes another way.
            Some(store) if store.is_for(login.is_some()) => store,
            _ => {
                let home = self
                    .home()
                    .map_err(|error| Wait::Pause(error.to_string()))?;
                let ssh = login.is_none() && over_ssh(&self.ctx, &home, &way.repository).await;
                let format = format_of(&self.ctx, &home).await.map_err(push_failed)?;
                let store = Store::open(&home, &way.repository, format, ssh).await;
                let store = store.map_err(push_failed)?.with_login(login.clone());
                self.state().store = Some(store.clone());
                store
            }
        };
        store
            .check(self.posture().as_ref())
            .await
            .map_err(Wait::Pause)?;
        Ok(store.with_login(login))
    }

    pub(crate) fn posture(&self) -> Option<servo_agent_plugin_sdk::SandboxPosture> {
        self.ctx.session()?.sandbox()
    }

    /// Servo's own sign-in, when it can change the project's repository.
    async fn login(&self) -> Result<Option<Arc<dyn GitHubWriter>>, String> {
        let Some(reader) = self.hub.reader() else {
            return Ok(None);
        };
        reader.writer().await.map_err(|problem| problem.to_string())
    }

    /// Whether there is a login to answer and merge with.
    pub(crate) async fn can_write(&self) -> bool {
        self.writer().await.is_ok()
    }

    /// What changes GitHub: Servo's own sign-in where it reaches the repository, and else `gh`.
    pub(crate) async fn writer(&self) -> Result<Writer, String> {
        let reader = self.hub.reader();
        let reader = reader.ok_or("Auto-Merge needs the github plugin, which is off")?;
        let writer = reader.owners_writer().await;
        writer.map(Writer).map_err(|problem| problem.to_string())
    }

    /// What the owner has to look at before these commits leave.
    ///
    /// # Errors
    ///
    /// Why they can't at all.
    pub(crate) async fn caution(&self, branch: &str, new: &New) -> Result<Option<String>, String> {
        if new.has_lfs() {
            let why = "the new commits have Git LFS files, which you have to push yourself";
            return Err(why.to_owned());
        }
        match &new.adds {
            None => Ok(Some("They are too much to search for secrets".to_owned())),
            Some(adds) => {
                let (ctx, text) = (self.ctx.clone(), format!("{branch}\n{adds}"));
                let found = tokio::task::spawn_blocking(move || ctx.redact(&text) != text).await;
                let says = || "Something in them looks like a secret".to_owned();
                Ok(found.unwrap_or(true).then(says))
            }
        }
    }

    /// Tell the owner, once, what is in the way that Servo leaves alone, and have the model
    /// hear of it with their next message.
    async fn leave_to_owner(&self, way: &Way, pull: &Pull, theirs: &[Cause]) {
        let number = pull.number;
        let key = |cause: &Cause| cause.key(&pull.head);
        let keys: BTreeSet<String> = theirs.iter().map(key).collect();
        let fresh: Vec<Cause> = self.update(|state| {
            state.facts.retain(|fact| {
                let over = |key: &String| !keys.contains(key);
                fact.number != number || !fact.key.as_ref().is_some_and(over)
            });
            let Some(one) = state.kept.followed.get_mut(&number) else {
                return Vec::new();
            };
            theirs
                .iter()
                .filter(|cause| one.first(key(cause)))
                .cloned()
                .collect()
        });
        let turn_on = format!("turn it on in /auto-merge status {number}");
        let base = pull::line(&pull.base, 60);
        if fresh.contains(&Cause::Conflict) {
            // For when the owner asks the model for it. Without them it merges what it has.
            let _ = self.hand_in(way, pull).await;
            self.left(
                number,
                Some(key(&Cause::Conflict)),
                &format!("#{number} has a merge conflict with {base}"),
                &format!(
                    "Waking the model for merge conflicts is off. Ask for the fix, or {turn_on}"
                ),
            );
        }
        let checks: Vec<&Cause> = fresh
            .iter()
            .filter(|cause| matches!(cause, Cause::Check { .. }))
            .collect();
        if let Some(first) = checks.first() {
            let names: Vec<&str> = checks
                .iter()
                .filter_map(|cause| match cause {
                    Cause::Check { name, .. } => Some(name.as_str()),
                    _ => None,
                })
                .collect();
            let what = match names.len() {
                1 => "A check failed".to_owned(),
                many => format!("{many} checks failed"),
            };
            self.left(
                number,
                Some(key(first)),
                &format!("{what} on #{number}: {}", names.join(", ")),
                &format!(
                    "Waking the model for failed checks is off. Ask for the fix, or {turn_on}"
                ),
            );
        }
        if fresh.contains(&Cause::Outdated) {
            self.left(
                number,
                Some(key(&Cause::Outdated)),
                &format!(
                    "#{number} is ready, but {base} has newer commits that it has to have first"
                ),
                &format!("Seeing to that is off. Ask for it, or {turn_on}"),
            );
        }
        for cause in &fresh {
            if let Cause::Comment { id, by, place, .. } = cause {
                let place = place.as_deref().map(|place| format!(": {place}"));
                let says = format!("@{by} commented on #{number}{}", place.unwrap_or_default());
                self.warn(
                    &says,
                    &format!("Waking the model for comments is off. Ask for the fix, or {turn_on}"),
                );
                self.fact(number, Some(key(cause)), &format!("{says}. Its ID is {id}"));
            }
        }
    }

    /// Tell the owner, once, of the threads that nobody wrote in whose word counts.
    fn name_strangers(&self, pull: &Pull) {
        let number = pull.number;
        for thread in self.strangers(number) {
            if !self.told_first(number, format!("stranger:{}", thread.id)) {
                continue;
            }
            let by = thread.notes.last().map(|note| note.by.name.clone());
            self.warn(
                &format!(
                    "@{} commented on #{number}: {}",
                    by.unwrap_or_default(),
                    thread.place()
                ),
                &format!(
                    "Whoever wrote it can't write to the repository, so the model doesn't get it. \
                     Hand it over in /auto-merge status {number}"
                ),
            );
        }
    }

    /// Fetch the pull request, and give the project its commit and that of its base branch.
    pub(crate) async fn hand_in(
        &self,
        way: &Way,
        pull: &Pull,
    ) -> Result<(Store, [String; 2]), Wait> {
        let store = self.store(way).await?;
        let branches = [pull.branch.as_str(), pull.base.as_str()];
        store.fetch(&branches).await.map_err(push_failed)?;
        let refs = refs(pull.number);
        let given = [
            (pull.branch.as_str(), refs[0].as_str()),
            (pull.base.as_str(), refs[1].as_str()),
        ];
        store
            .hand_in(&self.ctx, &given)
            .await
            .map_err(push_failed)?;
        Ok((store, refs))
    }

    /// Start a turn in which the model hears of `causes`.
    async fn wake(
        self: &Arc<Self>,
        way: &Way,
        pull: &Pull,
        causes: Vec<Cause>,
    ) -> Result<(), Wait> {
        let number = pull.number;
        let limits = self.hub.config().limits;
        let (followed, _) = self.both(number).ok_or(Wait::Later)?;
        self.has_room(&followed, true).map_err(Wait::Pause)?;
        for cause in &causes {
            if let Cause::Check { name, .. } = cause
                && followed
                    .tried
                    .get(name)
                    .is_some_and(|tried| *tried >= limits.same_check)
            {
                return Err(Wait::Pause(match limits.same_check {
                    1 => format!("{name} still fails after 1 try"),
                    many => format!("{name} still fails after {many} tries"),
                }));
            }
        }
        let (store, refs) = self.hand_in(way, pull).await?;
        let head = store.tip(&pull.branch).await.map_err(push_failed)?;
        let compared = store.compare(&self.ctx, &pull.branch, Some(&head), &pull.base);
        let (lacks_head, new) = match compared.await.map_err(push_failed)? {
            Compared::Apart(new) => (true, Some(new)),
            Compared::New(new) => (false, Some(new)),
            Compared::Behind => (true, None),
            Compared::Same | Compared::Gone => (false, None),
        };
        // A conflict has its own words. While checks run nothing is pushed, and by then there
        // can be more.
        let outdated = pull.merges != Some(false) && !pull.runs() && {
            let tip = new.as_ref().map_or(&head, |new| &new.tip);
            store.lacks(tip, &pull.base).await.map_err(push_failed)?
        };
        let mut conflicts = Vec::new();
        if causes.contains(&Cause::Conflict) {
            let base = store.tip(&pull.base).await.map_err(push_failed)?;
            conflicts = store.conflicts(&head, &base).await;
        }
        let brief = Brief {
            repository: &way.repository,
            pull,
            causes: &causes,
            conflicts: &conflicts,
            lacks_head,
            outdated,
            here: new.map_or(0, |new| new.commits.len()),
            refs: &refs,
            settings: followed.settings,
            first: !followed.briefed,
        };
        let talk = self.state().talks.get(&number).cloned().unwrap_or_default();
        let trusted = self.trusted(&*way.reader, number, &talk).await?;
        let outside = brief.outside(&*way.reader, &talk, &trusted).await;
        let turn = OwnTurn::new(crate::ID, brief.cause(), brief.text()).with_outside(outside);
        let cost_before = self
            .ctx
            .spending()
            .and_then(|spending| spending.cost_micros());
        let session = self.ctx.session().ok_or(Wait::Later)?;
        // One may have begun while GitHub was asked.
        let started = session.start_turn(turn).await;
        let started = started.map_err(|error| Wait::Pause(error.to_string()))?;
        self.update(|state| {
            state.running = Some(Running {
                number,
                turn: started.clone(),
                cost_before,
                did: false,
            });
            state.quiet.remove(&number);
            let Some(one) = state.kept.followed.get_mut(&number) else {
                return;
            };
            one.briefed = true;
            // What was answered without a push is done.
            if let Some(fix) = one.fixes.last_mut() {
                fix.over |= fix.is_answered();
            }
            if one.fixes.last().is_none_or(|fix| fix.over) {
                one.fixes.push(Fix {
                    causes: Vec::new(),
                    turn: started.to_string(),
                    commits: Vec::new(),
                    answers: std::collections::BTreeMap::new(),
                    over: false,
                });
            }
            one.hand(&causes, &pull.head);
        });
        Ok(())
    }

    /// Whether the limits allow another push, and another turn if it `wakes` the model.
    ///
    /// # Errors
    ///
    /// Which one is reached.
    pub(crate) fn has_room(&self, followed: &Followed, wakes: bool) -> Result<(), String> {
        let limits = self.hub.config().limits;
        if followed.counted >= limits.fixes {
            return Err(match limits.fixes {
                1 => "it made its 1 push".to_owned(),
                many => format!("it made its {many} pushes"),
            });
        }
        let limit = limits.cost * 1_000_000.0;
        if wakes && followed.cost > 0 && followed.cost as f64 >= limit {
            return Err(format!(
                "its turns cost ${:.2}",
                followed.cost as f64 / 1_000_000.0
            ));
        }
        Ok(())
    }

    /// Nothing is left to fix. See whether it can be merged, and who does.
    async fn toward_merge(self: &Arc<Self>, way: &Way, pull: Pull) -> Result<bool, Wait> {
        let number = pull.number;
        let (followed, _) = self.both(number).ok_or(Wait::Later)?;
        if pull.state == GithubState::Draft {
            if self.told_first(number, format!("draft:{}", pull.head)) {
                self.note(&format!(
                    "#{number} is a draft. Servo goes on once it is marked ready"
                ));
            }
            return Ok(false);
        }
        let pushed = self.state().pushed.get(&number).map(Instant::elapsed);
        let missing = self.missing(&pull);
        let recent = |within: Duration| pushed.is_some_and(|pushed| pushed < within);
        if (pull.checks.is_empty() && recent(NO_CHECKS)) || (!missing.is_empty() && recent(MISSING))
        {
            return Ok(false);
        }
        if !pull.is_ready() {
            return Ok(false);
        }
        let unusual = self.unusual(&followed, &pull);
        let warning = in_a_line(&unusual);
        // Without a way to do it, it is the owner's.
        let writer = self.writer().await;
        let merge = match &writer {
            Ok(_) => followed.settings.merge,
            Err(_) => Merge::None,
        };
        if let Some(yes) = &followed.yes {
            if yes.holds(&pull, followed.settings.merge, &unusual) {
                return self.merge(way, &pull, yes.clone()).await;
            }
            self.update(|state| {
                if let Some(one) = state.kept.followed.get_mut(&number) {
                    one.yes = None;
                }
            });
        }
        if followed.refused.as_ref() == Some(&pull.head) {
            return Ok(false);
        }
        match merge {
            Merge::None => {
                if self.told_first(number, format!("ready:{}", pull.head)) {
                    let url = way.repository.pull_url(number);
                    self.note(&match writer {
                        Err(why) if followed.settings.merge != Merge::None => {
                            format!("#{number} is ready to merge. Merge it on {url}, because {why}")
                        }
                        _ => format!(
                            "#{number} is ready to merge. Merging is off, so this one is yours"
                        ),
                    });
                }
                Ok(false)
            }
            Merge::Auto if warning.is_none() => {
                let yes = self.yes(&pull, None).ok_or(Wait::Later)?;
                self.merge(way, &pull, yes).await
            }
            _ => self.ask_to_merge(way, &pull, warning).await,
        }
    }

    /// The owner's yes to merging `pull` as it is now, written down. `asked_ms` is when they
    /// were asked.
    pub(crate) fn yes(&self, pull: &Pull, asked_ms: Option<u64>) -> Option<Yes> {
        let number = pull.number;
        if asked_ms.is_some() {
            self.update(|state| {
                if let Some(one) = state.kept.followed.get_mut(&number) {
                    // They have looked. What comes after this is new to them.
                    one.settled.clear();
                    one.others.clear();
                    one.doubts.clear();
                    one.refused = None;
                }
            });
        }
        let (followed, _) = self.both(number)?;
        let yes = Yes {
            head: pull.head.clone(),
            base: pull.base.clone(),
            asked_ms,
            mode: followed.settings.merge,
            about: self.unusual(&followed, pull).into_iter().collect(),
        };
        self.update(|state| {
            let one = state.kept.followed.get_mut(&number)?;
            one.yes = Some(yes.clone());
            Some(yes)
        })
    }

    /// What is not as usual about merging `pull` now.
    fn unusual(&self, followed: &Followed, pull: &Pull) -> Vec<String> {
        let missing = self.missing(pull);
        let state = self.state();
        let number = &pull.number;
        let talk = state.talks.get(number);
        let open = state.open.get(number).cloned().unwrap_or_default();
        let (_, theirs) = sort(followed, &pull.head, open);
        unusual(
            followed,
            pull,
            &More {
                below: talk.map_or(&[], |talk| &talk.below),
                missing: &missing,
                left: state.left_here.get(number).copied().unwrap_or_default(),
                theirs: &theirs,
            },
        )
    }

    /// The checks that the commit before had and this one lacks.
    fn missing(&self, pull: &Pull) -> Vec<String> {
        let names: BTreeSet<String> = pull.checks.iter().map(|check| check.name.clone()).collect();
        let runs = pull.checks.iter().any(|check| check.stands == Stands::Runs);
        self.update(|state| {
            let Some(one) = state.kept.followed.get_mut(&pull.number) else {
                return Vec::new();
            };
            let before = one.checks.iter().find(|(head, _)| **head != pull.head);
            let missing = before.map_or_else(Vec::new, |(_, before)| {
                before.difference(&names).cloned().collect()
            });
            if missing.is_empty() && !runs && !names.is_empty() {
                // From now on this is the commit before.
                one.checks = std::collections::BTreeMap::from([(pull.head.clone(), names)]);
            }
            missing
        })
    }

    /// Have the owner say whether to merge, or merge when they did.
    async fn ask_to_merge(
        self: &Arc<Self>,
        way: &Way,
        pull: &Pull,
        warning: Option<String>,
    ) -> Result<bool, Wait> {
        let number = pull.number;
        let (followed, _) = self.both(number).ok_or(Wait::Later)?;
        let like = format!(
            "{}:{}:{}",
            pull.head,
            pull.base,
            warning.as_deref().unwrap_or_default()
        );
        if followed.put_off.as_ref() == Some(&like) {
            return Ok(false);
        }
        let pushed = |fix: &&Fix| !fix.commits.is_empty();
        let fixes: Vec<&Fix> = followed.fixes.iter().filter(pushed).collect();
        let method = self
            .state()
            .place
            .as_ref()
            .map(|place| place.method.clone());
        let ends = format!(
            "Merges {} into {} ({})",
            short(&pull.head),
            pull::line(&pull.base, 60),
            method.unwrap_or_default()
        );
        let shows = if fixes.is_empty() {
            let store = self.store(way).await?;
            let branches = [pull.branch.as_str(), pull.base.as_str()];
            store.fetch(&branches).await.map_err(push_failed)?;
            let changes = store.changes(&pull.branch, &pull.base).await;
            let changes = changes.map_err(push_failed)?;
            changes.trim_end().to_owned()
        } else {
            let shown: Vec<String> = fixes.iter().map(|fix| shown(fix)).collect();
            shown.join("\n")
        };
        let shows =
            servo_agent_plugin_sdk::display_safe(&format!("{shows}\n\n{ends}")).into_owned();
        let ask = Ask {
            key: format!("merge:{like}"),
            title: format!("Merge #{number} into {}?", pull::line(&pull.base, 60)),
            text: pull.title.clone(),
            warning,
            shows: Some(("Show the changes".to_owned(), shows)),
            choices: vec![
                "Merge".to_owned(),
                "Not yet".to_owned(),
                "Stop Auto-Merge".to_owned(),
            ],
        };
        let answer = self.ask(number, ask);
        match answer {
            None => Ok(false),
            Some(Answer::Chose(0)) => {
                let yes = self.yes(pull, Some(now_ms())).ok_or(Wait::Later)?;
                self.merge(way, pull, yes).await
            }
            Some(Answer::Chose(2)) => {
                self.stop(number).await;
                Ok(false)
            }
            Some(_) => {
                self.update(|state| {
                    if let Some(one) = state.kept.followed.get_mut(&number) {
                        one.put_off = Some(like);
                    }
                });
                self.note("Not merged. Servo asks again after the next change");
                Ok(false)
            }
        }
    }

    /// Have GitHub merge what `yes` is for, if it is still that.
    async fn merge(self: &Arc<Self>, way: &Way, seen: &Pull, yes: Yes) -> Result<bool, Wait> {
        let number = seen.number;
        // Nothing but this says where it goes, and GitHub does not check it.
        let (place, pulls) = pull::read(&*way.reader, &[], &[number]).await?;
        let now = pulls.into_iter().next().ok_or(Wait::Later)?;
        let same = now.head == yes.head && now.base == yes.base && now.is_ready();
        self.update(|state| state.pulls.insert(number, now.clone()));
        if !same {
            return Ok(true);
        }
        let writer = self.writer().await.map_err(Wait::Pause)?;
        let merges = Merges {
            yes,
            method: place.method.clone(),
            step: MergeStep::sent(),
        };
        // Written down first, for a start after this one that never heard of the answer.
        self.update(|state| {
            if let Some(one) = state.kept.followed.get_mut(&number) {
                one.merges = Some(merges.clone());
            }
        });
        let asked = writer.merge(number, &merges.yes.head, &place.method).await;
        self.merging(&now, merges, asked)
    }

    fn merging(
        &self,
        pull: &Pull,
        merges: Merges,
        asked: Result<Merging, Refusal>,
    ) -> Result<bool, Wait> {
        let number = pull.number;
        let set = |step: MergeStep| {
            let merges = Merges {
                step,
                ..merges.clone()
            };
            self.update(|state| {
                if let Some(one) = state.kept.followed.get_mut(&number) {
                    one.merges = Some(merges);
                }
            });
        };
        match asked {
            Ok(Merging::Pending(name)) => {
                set(MergeStep::Pending { name });
                Ok(true)
            }
            Ok(Merging::Queued) => {
                set(MergeStep::Queued);
                self.note(&format!("#{number} waits in the merge queue"));
                Ok(false)
            }
            Ok(Merging::Merged(commit)) => {
                let merged = Pull {
                    state: GithubState::Merged,
                    merged_as: Some(commit),
                    ..pull.clone()
                };
                self.update(|state| state.pulls.insert(number, merged.clone()));
                if let Some((followed, _)) = self.both(number) {
                    self.finished(&followed, &merged);
                }
                Ok(false)
            }
            // Nobody knows whether it began, so what the pull request is like decides.
            Err(refusal) if refusal.status.is_none() => {
                if let MergeStep::Sent { since_ms, .. } = merges.step {
                    set(MergeStep::Sent {
                        since_ms,
                        why: refusal.says,
                    });
                }
                Ok(true)
            }
            Ok(Merging::Refused(why)) => self.refused(pull, &merges, &why),
            Err(refusal) => self.refused(pull, &merges, &refusal.says),
        }
    }

    fn refused(&self, pull: &Pull, merges: &Merges, why: &str) -> Result<bool, Wait> {
        let number = pull.number;
        self.update(|state| {
            if let Some(one) = state.kept.followed.get_mut(&number) {
                one.merges = None;
                one.yes = None;
                one.refused = Some(merges.yes.head.clone());
            }
        });
        self.ctx.record(
            "auto_merge.refused",
            json!({ "number": number, "commit": merges.yes.head, "reason": self.ctx.redact(why) }),
        );
        self.left(
            number,
            None,
            &format!("GitHub didn't merge #{number}: {why}"),
            &format!(
                "Servo tries again after the next change, or from /auto-merge status {number}"
            ),
        );
        Ok(false)
    }

    /// See what became of a merge that GitHub was asked for.
    async fn watch_merge(&self, pull: &Pull, merges: Merges) -> Result<bool, Wait> {
        match &merges.step {
            MergeStep::Pending { name } => {
                let writer = self.writer().await.map_err(Wait::Pause)?;
                let asked = writer.merged(pull.number, name).await;
                self.merging(pull, merges.clone(), asked)
            }
            MergeStep::Queued if pull.queued => Ok(false),
            MergeStep::Queued => self.refused(pull, &merges, "it left the merge queue"),
            // The request arrived.
            MergeStep::Sent { .. } if pull.queued => {
                self.merging(pull, merges.clone(), Ok(Merging::Queued))
            }
            MergeStep::Sent { since_ms, why } => {
                let waited = Duration::from_millis(now_ms().saturating_sub(*since_ms));
                match waited < UNANSWERED {
                    true => Ok(false),
                    false => self.refused(pull, &merges, why),
                }
            }
        }
    }

    /// It is merged or closed, so nothing is left to do for it.
    fn finished(&self, followed: &Followed, pull: &Pull) {
        let number = pull.number;
        let base = pull::line(&pull.base, 60);
        self.release(number);
        if pull.state != GithubState::Merged {
            self.ctx.record(
                "auto_merge.stopped",
                json!({ "number": number, "reason": "closed" }),
            );
            self.note(&format!("#{number} was closed. Auto-Merge is off for it"));
            return;
        }
        let commit = pull.merged_as.as_deref().map(short).unwrap_or_default();
        let ours = followed.merges.as_ref();
        self.ctx.record(
            "auto_merge.merged",
            json!({
                "number": number,
                "commit": pull.head,
                "merge_commit": pull.merged_as,
                "method": ours.map(|merges| &merges.method),
                "by": match ours.map(|merges| merges.yes.asked_ms) {
                    None => json!("someone_else"),
                    Some(Some(at)) => json!({ "asked": at }),
                    Some(None) => json!({ "auto": followed.since_ms }),
                },
            }),
        );
        if ours.is_some() {
            self.reach(OwnerNews::AutoMerged);
        }
        let says = match ours.map(|merges| merges.yes.asked_ms.is_some()) {
            Some(true) => format!("Merged #{number} into {base} at {commit}. You said yes"),
            Some(false) => format!("Merged #{number} into {base} at {commit}. It was ready"),
            None => format!("#{number} was merged into {base}. Auto-Merge is off for it"),
        };
        self.note(&says);
        self.fact(number, None, &says);
    }

    /// Let go of one that is no longer followed.
    fn release(&self, number: u64) -> Option<Followed> {
        self.update(|state| {
            state.claims.remove(&number);
            state.unpushed.remove(&number);
            state.pushed.remove(&number);
            state.open.remove(&number);
            state.quiet.remove(&number);
            state.left_here.remove(&number);
            state.facts.retain(|fact| fact.number != number);
            if state
                .running
                .as_ref()
                .is_some_and(|running| running.number == number)
            {
                state.running = None;
            }
            if let Some(question) = state.question.take_if(|question| question.number == number) {
                question.task.abort();
            }
            state.kept.followed.remove(&number)
        })
    }

    /// Stop following one. What GitHub took on already is asked back.
    pub(crate) async fn stop(self: &Arc<Self>, number: u64) {
        let queued = self
            .both(number)
            .and_then(|(followed, pull)| followed.merges.is_some().then_some(pull));
        if self.release(number).is_none() {
            return;
        }
        self.ctx.record(
            "auto_merge.stopped",
            json!({ "number": number, "reason": "owner" }),
        );
        self.note(&format!(
            "Auto-Merge is off for #{number}. Commits already pushed stay"
        ));
        if let Some(pull) = queued {
            let late = match self.writer().await {
                Ok(writer) => writer.leave_queue(&pull.id).await.is_err(),
                Err(_) => true,
            };
            if late {
                self.warn(
                    &format!("GitHub was already merging #{number}, and may finish"),
                    "Look at it on GitHub",
                );
            }
        }
    }

    pub(crate) fn pause(&self, number: u64, why: &str) {
        let why = pull::line(&self.ctx.redact(why), 300);
        let paused = self.update(|state| {
            let one = state.kept.followed.get_mut(&number)?;
            if one.paused.is_some() {
                return None;
            }
            one.paused = Some(why.clone());
            one.yes = None;
            Some(())
        });
        if paused.is_none() {
            return;
        }
        self.ctx.record(
            "auto_merge.paused",
            json!({ "number": number, "reason": why }),
        );
        self.paused_note(number, &why);
        self.reach(OwnerNews::AutoMergePaused);
    }

    /// Reach an owner who looks elsewhere.
    fn reach(&self, news: OwnerNews) {
        if let Some(session) = self.ctx.session() {
            session.tell_owner(news);
        }
    }

    fn paused_note(&self, number: u64, why: &str) {
        self.left(
            number,
            None,
            &format!("Auto-Merge is paused for #{number}: {why}"),
            &format!("Look at it in /auto-merge status {number}, and continue there"),
        );
    }

    fn told_first(&self, number: u64, what: String) -> bool {
        self.update(|state| {
            let one = state.kept.followed.get_mut(&number);
            one.is_some_and(|one| one.first(what))
        })
    }

    pub(crate) fn note(&self, says: &str) {
        self.ctx.notice(NoticeKind::Feedback, says);
    }

    pub(crate) fn warn(&self, says: &str, hint: &str) {
        let Warning { message, hint, .. } = Warning::new(says, hint);
        self.ctx.warn(&message, &hint);
    }

    /// Leave something to the owner: they are told, and the model is with their next message.
    fn left(&self, number: u64, key: Option<String>, says: &str, hint: &str) {
        self.warn(says, hint);
        if let Some(key) = &key {
            self.told_first(number, key.clone());
        }
        self.fact(number, key, says);
    }

    fn fact(&self, number: u64, key: Option<String>, says: &str) {
        self.update(|state| {
            let fact = Fact {
                number,
                key,
                says: says.to_owned(),
            };
            if !state.facts.contains(&fact) {
                state.facts.push(fact);
            }
        });
    }
}

/// What the project calls a pull request's commit, and that of its base branch.
pub(crate) fn refs(number: u64) -> [String; 2] {
    ["head", "base"].map(|name| format!("refs/servo/auto-merge/{number}/{name}"))
}

/// Why it does not go on now.
#[derive(Debug)]
pub(crate) enum Wait {
    /// Until the owner has looked.
    Pause(String),
    /// Until the next look.
    Later,
}

impl Wait {
    pub(crate) fn says(self) -> String {
        match self {
            Self::Pause(why) => why,
            Self::Later => "GitHub can't be asked now".to_owned(),
        }
    }
}

impl From<GitHubProblem> for Wait {
    fn from(_: GitHubProblem) -> Self {
        // The next look asks again, and says when it goes on for too long.
        Self::Later
    }
}

pub(crate) fn push_failed(why: String) -> Wait {
    Wait::Pause(why)
}

/// How often GitHub is asked now. `None` when nobody would know of it.
fn every(state: &State) -> Option<Duration> {
    let followed: Vec<&Followed> = state
        .kept
        .followed
        .values()
        .filter(|one| one.paused.is_none())
        .collect();
    let busy = |number: &u64| state.pulls.get(number).is_some_and(Pull::runs);
    if followed
        .iter()
        .any(|one| one.merges.is_some() || busy(&one.number))
    {
        return Some(BUSY);
    }
    let shown = state.shown.is_some_and(|shown| shown.elapsed() < THERE);
    if shown
        && state
            .pulls
            .values()
            .any(|pull| pull.is_open() && pull.runs())
    {
        return Some(BUSY);
    }
    if !followed.is_empty() {
        return Some(CALM);
    }
    shown.then_some(SHOWN)
}

/// What there is to know of a merge beside the pull request itself.
struct More<'a> {
    below: &'a [u64],
    missing: &'a [String],
    /// How many commits the project has that GitHub lacks.
    left: usize,
    /// What is open that the model is not woken for.
    theirs: &'a [Cause],
}

/// What is not as usual about merging it, each in words.
fn unusual(followed: &Followed, pull: &Pull, more: &More<'_>) -> Vec<String> {
    let More {
        below,
        missing,
        left,
        theirs,
    } = more;
    let names = |all: &BTreeSet<String>, sign: &str| {
        let all: Vec<String> = all.iter().map(|name| format!("{sign}{name}")).collect();
        all.join(", ")
    };
    let mut says = Vec::new();
    if !below.is_empty() {
        let below: Vec<String> = below.iter().map(|number| format!("#{number}")).collect();
        says.push(format!("Merges {} with it", below.join(", ")));
    }
    match left {
        0 => {}
        1 => says.push("1 commit here isn't pushed".to_owned()),
        many => says.push(format!("{many} commits here aren't pushed")),
    }
    if !followed.settled.is_empty() {
        says.push(format!(
            "The model took care of comments by {}",
            names(&followed.settled, "@")
        ));
    }
    let open: BTreeSet<String> = theirs
        .iter()
        .filter_map(|cause| match cause {
            Cause::Comment { by, .. } => Some(by.clone()),
            _ => None,
        })
        .collect();
    if !open.is_empty() {
        says.push(format!("Nobody saw to comments by {}", names(&open, "@")));
    }
    if !followed.others.is_empty() {
        says.push(format!("Commits by {}", names(&followed.others, "")));
    }
    says.extend(followed.doubts.iter().cloned());
    if pull.checks.is_empty() {
        says.push("It has no checks".to_owned());
    } else if !missing.is_empty() {
        says.push(format!("No longer checked: {}", missing.join(", ")));
    }
    says
}

fn in_a_line(says: &[String]) -> Option<String> {
    (!says.is_empty()).then(|| pull::line(&says.join(". "), 200))
}

/// A push with what it was for and its commits, in a line or two.
pub(crate) fn shown(fix: &Fix) -> String {
    let mut says = fix.was_for();
    if let Some(first) = says.get(..1) {
        let first = first.to_uppercase();
        says.replace_range(..1, &first);
    }
    for (id, message) in &fix.commits {
        says.push_str(&format!("\n  {id} {message}"));
    }
    says
}

/// A cause as the log keeps it: what it is, and nothing that somebody wrote.
pub(crate) fn recorded(cause: &Cause) -> serde_json::Value {
    match cause {
        Cause::Conflict => json!({ "kind": "conflict" }),
        Cause::Check { name, .. } => json!({ "kind": "check", "name": name }),
        Cause::Unpushed { .. } => json!({ "kind": "unpushed" }),
        Cause::Outdated => json!({ "kind": "outdated" }),
        Cause::Comment { id, node, what, .. } => {
            json!({ "kind": "comment", "what": what, "id": id, "node": node })
        }
    }
}

#[cfg(test)]
mod tests;
