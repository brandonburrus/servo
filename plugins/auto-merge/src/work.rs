//! What Servo does by itself for the pull requests that it follows.
//!
//! One task per session looks at GitHub, and does what is next for each: pushes what a turn
//! left, starts a fix or has the model push one that was held, or merges. It decides by what it reads and what the owner answered, and
//! never by what a text says.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use servo_agent_sdk::{
    GitHubProblem, GitHubReader, GitHubRepository, GitHubWriter, GithubState, NoticeKind, OwnTurn,
    OwnerNews, TurnId, TurnReason, Warning,
};

use crate::ask::Ask;
use crate::brief::quoted;
use crate::git::{Compared, New, Store, format_of, is_exposed, over_ssh};
use crate::pull::{self, InTheWay, Pull, Stands, short};
use crate::settings::Merge;
use crate::track::{
    Answer, Cause, Fact, Fix, Followed, Given, Mark, Merges, Running, Said, State, Track, Yes,
    now_ms,
};
use crate::write::{Login, Merging, Refusal, Writer, harmless};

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
/// How long what is known of who can write stays true.
const WRITERS: Duration = Duration::from_secs(600);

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
        if let Err(wait) = self.look().await {
            return wait;
        }
        let numbers: Vec<u64> = {
            let mut state = self.state();
            if let Some(question) = &mut state.question {
                question.current = false;
            }
            state.kept.followed.keys().copied().collect()
        };
        let mut soon = false;
        for number in numbers {
            soon |= self.attend(number).await;
        }
        self.drop_old_question();
        if soon {
            return SOON;
        }
        every(&self.state()).unwrap_or(SHOWN)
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
        let Ok((reader, _)) = self.able().await else {
            return Err(SHOWN);
        };
        let (branches, numbers) = {
            let state = self.state();
            let default = state
                .place
                .as_ref()
                .map(|place| place.default_branch.clone());
            let mut branches = state.kept.branches.clone();
            branches.retain(|branch| Some(branch) != default.as_ref());
            // What was merged or closed stays so, for all that is shown of it.
            let known = |number: &&u64| state.pulls.get(number).is_none_or(Pull::is_open);
            let numbers: Vec<u64> = state.kept.numbers.iter().filter(known).copied().collect();
            (branches, numbers)
        };
        let read = pull::read(&*reader, &branches, &numbers).await;
        let (place, pulls) = match read {
            Ok(read) => read,
            Err(problem) => return Err(self.unanswered(&problem)),
        };
        let offers = self.update(|state| {
            state.looked = Some(Instant::now());
            state.problem = None;
            let default = place.default_branch.clone();
            state.place = Some(place);
            let mut fresh = Vec::new();
            for pull in pulls {
                let own = pull.branch != default && !pull.forked;
                if !own {
                    continue;
                }
                if state.kept.numbers.insert(pull.number) && state.kept.looked && pull.is_open() {
                    fresh.push(pull.number);
                }
                state.pulls.insert(pull.number, pull);
            }
            state.kept.looked = true;
            let opened = state.opening.as_ref().and_then(|opening| opening.opened);
            fresh.retain(|number| {
                Some(*number) != opened && !state.kept.followed.contains_key(number)
            });
            fresh
        });
        // Until the owner has chosen what it does, it is not theirs yet.
        if self.hub.config().defaults.is_some() {
            for number in offers {
                self.note(&format!("Opened #{number}. /auto-merge {number} tracks it"));
            }
        }
        Ok(())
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
            if since.elapsed() < PATIENCE {
                return Vec::new();
            }
            let followed = state.kept.followed.values();
            followed
                .filter(|one| one.paused.is_none())
                .map(|one| one.number)
                .collect()
        });
        for number in late {
            self.pause(number, &format!("GitHub can't be asked: {says}"));
        }
        match problem {
            GitHubProblem::RateLimit => LIMITED,
            _ => BUSY,
        }
    }

    /// Do the next thing for one that is followed. Says whether to look again soon.
    async fn attend(self: &Arc<Self>, number: u64) -> bool {
        let Ok((reader, repository)) = self.able().await else {
            return false;
        };
        let way = Way { reader, repository };
        let Some((followed, pull)) = self.both(number) else {
            return false;
        };
        if !pull.is_open() {
            self.finished(&followed, &pull);
            return false;
        }
        if followed.paused.is_some() {
            return false;
        }
        match self.next(&way, pull).await {
            Ok(soon) => soon,
            Err(Wait::Pause(why)) => {
                self.pause(number, &why);
                false
            }
            Err(Wait::Later) => {
                self.keep_question(number);
                false
            }
        }
    }

    pub(crate) fn both(&self, number: u64) -> Option<(Followed, Pull)> {
        let state = self.state();
        let followed = state.kept.followed.get(&number)?.clone();
        Some((followed, state.pulls.get(&number)?.clone()))
    }

    async fn next(self: &Arc<Self>, way: &Way, pull: Pull) -> Result<bool, Wait> {
        let number = pull.number;
        let on_github = way.repository.host == "github.com";
        let talk = pull::talk(&*way.reader, number, on_github).await?;
        self.update(|state| state.talks.insert(number, talk));
        self.whose(way, &pull).await?;
        // A turn may be about to commit.
        if self.state().turn.is_some() {
            return Err(Wait::Later);
        }
        // One that just ended can have been given more.
        let (followed, _) = self.both(number).ok_or(Wait::Later)?;
        if let Some(given) = followed.given_for(&pull.head) {
            if self.ended(number) == Some(TurnReason::Interrupted) {
                return Err(Wait::Pause("the fix was interrupted".to_owned()));
            }
            let causes = self.causes(way, &pull).await?;
            let (ours, theirs) = Self::sort(&followed, causes);
            let conflicts = ours.contains(&Cause::Conflict);
            let waits = pull.runs() && !conflicts;
            let is_new = |cause: &Cause| !given.keys.contains(&cause.key(&pull.head));
            let fresh: Vec<Cause> = ours.into_iter().filter(is_new).collect();
            if starts(&fresh) {
                if self.may_fix(number) {
                    self.fix(way, &pull, fresh).await?;
                }
                return Ok(false);
            }
            if waits && !self.only_answered(way, &pull, &followed).await {
                let theirs = self.name(number, theirs);
                self.leave_to_owner(way, &pull, &theirs).await;
                self.name_strangers(&pull);
                self.hold(way, &pull).await;
                return Ok(false);
            }
            // Its checks are done. The model pushes what it was held for, but for a merge that
            // GitHub waits for.
            if !conflicts && let Some(new) = self.held_back(way, &pull).await {
                if given.asked {
                    if self.ended(number).is_none() {
                        return Ok(false);
                    }
                    let why = "the model didn't push its commits";
                    return Err(Wait::Pause(why.to_owned()));
                }
                if self.may_fix(number) {
                    self.have_pushed(way, &pull, &new).await?;
                }
                return Ok(false);
            }
        }
        if self.state().unpushed.contains(&number) {
            let mut pushed = self.pushed_in_turn(number);
            pushed.extend(self.push(way, number, false).await?);
            self.settle(way, number, &pushed).await?;
            self.update(|state| {
                state.unpushed.remove(&number);
                if let Some(one) = state.kept.followed.get_mut(&number) {
                    one.given = None;
                }
                let State { marks, names, .. } = state;
                marks.retain(|id, _| names.get(id).is_some_and(|(of, _)| *of != number));
            });
            if !pushed.is_empty() {
                return Ok(true);
            }
        }
        if let Some(merges) = &followed.merges {
            return self.watch_merge(way, &pull, merges.clone()).await;
        }
        let causes = self.causes(way, &pull).await?;
        // What became of comments is known by now.
        let (followed, _) = self.both(number).ok_or(Wait::Later)?;
        let (ours, theirs) = Self::sort(&followed, causes);
        let theirs = self.name(number, theirs);
        self.leave_to_owner(way, &pull, &theirs).await;
        self.name_strangers(&pull);
        if starts(&ours) {
            if self.may_fix(number) {
                self.fix(way, &pull, ours).await?;
            }
            return Ok(false);
        }
        if !theirs.is_empty() || pull.runs() {
            return Ok(false);
        }
        self.toward_merge(way, pull).await
    }

    /// Whether nothing else runs that a fix of `number` has to wait for.
    fn may_fix(&self, number: u64) -> bool {
        let state = self.state();
        let own = |running: &Running| running.number == number && running.ended.is_some();
        state.opening.is_none() && state.running.as_ref().is_none_or(own)
    }

    /// How the last turn of the fix of `number` ended that is not pushed yet.
    fn ended(&self, number: u64) -> Option<TurnReason> {
        let state = self.state();
        let running = state.running.as_ref().filter(|run| run.number == number);
        running.or_else(|| state.held.get(&number))?.ended
    }

    /// Keep the fix back until the checks are done, and let others run meanwhile. The owner
    /// is told once for a commit.
    async fn hold(&self, way: &Way, pull: &Pull) {
        let number = pull.number;
        {
            let mut state = self.state();
            let over = |run: &mut Running| run.number == number && run.ended.is_some();
            let Some(running) = state.running.take_if(over) else {
                return;
            };
            state.held.insert(number, running);
        }
        let Some(new) = self.held_back(way, pull).await else {
            return;
        };
        if self.told_first(number, format!("held:{}", pull.head)) {
            let commits = match new.commits.len() {
                1 => "1 commit".to_owned(),
                many => format!("{many} commits"),
            };
            let checks = match pull.running() {
                1 => "running check finishes".to_owned(),
                many => format!("{many} running checks finish"),
            };
            self.note(&format!(
                "Holding {commits} for #{number} until its {checks}"
            ));
        }
    }

    /// The commits of a held fix that GitHub lacks, if there are any that go on top of it.
    async fn held_back(&self, way: &Way, pull: &Pull) -> Option<New> {
        let store = self.store(way).await.ok()?;
        // It was fetched when the fix began.
        let onto = store.tip(&pull.branch).await.ok()?;
        let compared = store.compare(&self.ctx, &pull.branch, Some(&onto), &pull.base);
        match compared.await {
            Ok(Compared::New(new)) => Some(new),
            _ => None,
        }
    }

    /// Whether the fix was for comments alone and made no commit. Then nothing has to wait for
    /// the checks.
    async fn only_answered(&self, way: &Way, pull: &Pull, followed: &Followed) -> bool {
        let is_comment = |cause: &Cause| matches!(cause, Cause::Comment { .. });
        let fix = followed.fixes.last().filter(|fix| !fix.over);
        self.ended(pull.number).is_some()
            && fix.is_some_and(|fix| fix.causes.iter().all(is_comment))
            && self.held_back(way, pull).await.is_none()
    }

    /// Wake the model to push the fix that was held, now that all checks are done. The limits
    /// do not hold it back: the work is done, and they are for the next fix.
    async fn have_pushed(&self, way: &Way, pull: &Pull, new: &New) -> Result<(), Wait> {
        let number = pull.number;
        let text = crate::brief::to_push(&way.repository, pull, new.commits.len());
        let cause = format!("finished checks on #{number}");
        let turn = OwnTurn::new(crate::ID, cause, text);
        let session = self.ctx.session().ok_or(Wait::Later)?;
        let started = session.start_turn(turn).await;
        let started = started.map_err(|error| Wait::Pause(error.to_string()))?;
        let spent = self.unfinished(number).map_or(0, |before| before.spent);
        self.runs(number, started, spent);
        self.update(|state| {
            if let Some(one) = state.kept.followed.get_mut(&number)
                && let Some(given) = &mut one.given
            {
                given.asked = true;
            }
        });
        Ok(())
    }

    /// The fix of `number` that is not pushed yet, whether it is held or not.
    fn unfinished(&self, number: u64) -> Option<Running> {
        let state = self.state();
        let running = state.running.as_ref().filter(|run| run.number == number);
        running.or_else(|| state.held.get(&number)).cloned()
    }

    /// `turn` is the one of the fix of `number` from now on.
    fn runs(&self, number: u64, turn: TurnId, spent: u64) {
        let cost_before = self
            .ctx
            .spending()
            .and_then(|spending| spending.cost_micros());
        let mut state = self.state();
        state.running = Some(Running {
            number,
            turn,
            cost_before,
            spent,
            pushed: Vec::new(),
            ended: None,
        });
        state.held.remove(&number);
    }

    /// What the model pushed itself in the last turn of the fix of `number`.
    fn pushed_in_turn(&self, number: u64) -> Vec<(String, String)> {
        self.unfinished(number)
            .map_or_else(Vec::new, |running| running.pushed)
    }

    /// Push the held fix of `number`, since the model says so. Its checks have to be done.
    pub(crate) async fn push_held(self: &Arc<Self>, number: u64) -> Result<String, String> {
        if self.state().turn.is_none() {
            return Err("this works only while your turn runs".to_owned());
        }
        let (reader, repository) = self.able().await?;
        if !self.state().kept.followed.contains_key(&number) {
            return Err(format!("auto-merge is not on for #{number}"));
        }
        if self.look().await.is_err() {
            return Err("GitHub can't be asked now. Try again in a minute".to_owned());
        }
        let known = self.both(number);
        let (followed, pull) = known.ok_or_else(|| format!("#{number} is not known"))?;
        if let Some(why) = &followed.paused {
            return Err(format!("#{number} waits for the owner: {}", quoted(why)));
        }
        if followed.given_for(&pull.head).is_none() {
            return Err(format!(
                "no fix is held for #{number}. Servo pushes what you commit when your turn ends"
            ));
        }
        match pull.running() {
            0 => {}
            many => {
                let says = match many {
                    1 => "1 check still runs".to_owned(),
                    many => format!("{many} checks still run"),
                };
                return Err(format!(
                    "{says} on #{number}. End your turn: Servo starts another when they are done"
                ));
            }
        }
        let new = self.new_failures(number);
        if !new.is_empty() {
            let names: Vec<String> = new.iter().map(|name| quoted(name)).collect();
            return Err(format!(
                "{} failed on #{number} as well, and is not seen to yet",
                names.join(", ")
            ));
        }
        let way = Way { reader, repository };
        let pushed = match self.push(&way, number, true).await {
            Ok(pushed) => pushed,
            Err(Wait::Pause(why)) => {
                self.pause(number, &why);
                return Err(why);
            }
            Err(wait) => return Err(wait.says()),
        };
        let says = match pushed.len() {
            0 => return Err(format!("there is no new commit for #{number}")),
            1 => "Pushed 1 commit".to_owned(),
            many => format!("Pushed {many} commits"),
        };
        self.update(|state| {
            if let Some(one) = state.kept.followed.get_mut(&number) {
                one.given = None;
            }
            let running = state.running.as_mut().filter(|run| run.number == number);
            if let Some(running) = running.or_else(|| state.held.get_mut(&number)) {
                running.pushed.extend(pushed);
            }
        });
        Ok(format!(
            "{says} to #{number}. Servo looks after its checks from here, so end your turn"
        ))
    }

    /// Find out who made the last commit, when it was not Servo.
    async fn whose(&self, way: &Way, pull: &Pull) -> Result<(), Wait> {
        let Some((followed, _)) = self.both(pull.number) else {
            return Err(Wait::Later);
        };
        if followed.own.contains(&pull.head) {
            return Ok(());
        }
        let mut updated = false;
        if let Some(from) = &followed.updating {
            // GitHub was asked for this one. Whether it is that is seen in the files.
            let store = self.store(way).await?;
            store
                .fetch(&[&pull.branch, &pull.base])
                .await
                .map_err(push_failed)?;
            let base = store.tip(&pull.base).await.map_err(push_failed)?;
            updated = store.is_merge_of(&pull.head, from, &base).await;
        }
        self.update(|state| {
            let owner = state.place.as_ref().map(|place| place.owner.clone());
            let talk = state.talks.get(&pull.number).cloned().unwrap_or_default();
            let Some(one) = state.kept.followed.get_mut(&pull.number) else {
                return;
            };
            if updated {
                if let Some(yes) = &mut one.yes
                    && Some(&yes.head) == one.updating.as_ref()
                {
                    yes.head.clone_from(&pull.head);
                }
            } else {
                one.yes = None;
                let last_own = talk
                    .commits
                    .iter()
                    .rposition(|(oid, _)| one.own.contains(oid));
                let fresh = &talk.commits[last_own.map_or(0, |at| at + 1)..];
                for (_, by) in fresh {
                    if *by != owner {
                        let by = by.as_deref().map(|by| format!("@{}", pull::line(by, 60)));
                        one.others
                            .insert(by.unwrap_or_else(|| "somebody else".to_owned()));
                    }
                }
            }
            one.updating = None;
            one.own.insert(pull.head.clone());
        });
        Ok(())
    }

    /// The own repository, with a way to push that nobody else can change.
    pub(crate) async fn store(&self, way: &Way) -> Result<Store, Wait> {
        let login = self.login().await.map_err(Wait::Pause)?;
        let known = self.state().store.clone();
        let store = match known {
            // Whoever signed in or out since then goes another way.
            Some(store) if store.is_for(login.is_some()) => store,
            _ => {
                let git = self.hub.git.clone();
                let git = git.ok_or_else(|| Wait::Pause("git was not found".to_owned()))?;
                let home = self
                    .home()
                    .map_err(|error| Wait::Pause(error.to_string()))?;
                let ssh = login.is_none() && over_ssh(&self.ctx, &home, &way.repository).await;
                let format = format_of(&self.ctx, &home).await.map_err(push_failed)?;
                let store = Store::open(git, &home, &way.repository, format, ssh).await;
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

    pub(crate) fn posture(&self) -> Option<servo_agent_sdk::SandboxPosture> {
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
        self.hub.gh.is_some() || matches!(self.login().await, Ok(Some(_)))
    }

    /// What changes GitHub: Servo's own sign-in where it reaches the repository, and else a
    /// `gh` that nobody else can change.
    pub(crate) async fn writer(&self, repository: &GitHubRepository) -> Result<Writer, String> {
        let repository = repository.clone();
        if let Some(servo) = self.login().await? {
            let login = Login::Servo(servo);
            return Ok(Writer { login, repository });
        }
        let program = self.hub.gh.clone().ok_or("gh is not installed")?;
        if is_exposed(&program, self.posture().as_ref()) {
            return Err(format!(
                "{} can be written by the session's commands, so Servo doesn't use your login \
                 with it",
                program.display()
            ));
        }
        let folder = self.home().map_err(|error| error.to_string())?;
        let login = Login::Gh { program, folder };
        Ok(Writer { login, repository })
    }

    /// Push what the project has on top of what GitHub has. Gives the commits, with the ID of
    /// the last one first. With `waits` it stays until the owner has answered, if they have to
    /// be asked.
    async fn push(
        self: &Arc<Self>,
        way: &Way,
        number: u64,
        waits: bool,
    ) -> Result<Vec<(String, String)>, Wait> {
        let (followed, pull) = self.both(number).ok_or(Wait::Later)?;
        let store = self.store(way).await?;
        let branches = [pull.branch.as_str(), pull.base.as_str()];
        store.fetch(&branches).await.map_err(push_failed)?;
        let onto = store.tip(&pull.branch).await.map_err(push_failed)?;
        let compared = store.compare(&self.ctx, &pull.branch, Some(&onto), &pull.base);
        let new = match compared.await.map_err(push_failed)? {
            Compared::Same | Compared::Behind | Compared::Gone => return Ok(Vec::new()),
            Compared::Apart => {
                return Err(Wait::Pause(format!(
                    "{} has other commits here than on GitHub, so nothing was pushed",
                    pull.branch
                )));
            }
            Compared::New(new) => new,
        };
        self.may_push(&followed, &pull, &new, waits).await?;
        store
            .push(&new.tip, &pull.branch)
            .await
            .map_err(push_failed)?;
        let first = self.update(|state| {
            state.pushed.insert(number, Instant::now());
            state.due = true;
            let first = state
                .kept
                .followed
                .get(&number)
                .is_some_and(|one| one.fixes.is_empty());
            if let Some(one) = state.kept.followed.get_mut(&number) {
                one.own.insert(new.tip.clone());
                one.yes = None;
            }
            if let Some(pull) = state.pulls.get_mut(&number) {
                pull.head.clone_from(&new.tip);
            }
            first
        });
        let tip = short(&new.tip);
        self.note(&match new.commits.len() {
            1 => format!("Pushed {tip} to #{number}"),
            // Those that the owner had, and may not think of.
            many if first => {
                format!("Pushed {many} commits that GitHub didn't have to #{number}, up to {tip}")
            }
            many => format!("Pushed {many} commits to #{number}, up to {tip}"),
        });
        Ok(new.commits)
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
        let secret = match &new.adds {
            None => Some("They are too much to search for secrets".to_owned()),
            Some(adds) => {
                let (ctx, text) = (self.ctx.clone(), format!("{branch}\n{adds}"));
                let found = tokio::task::spawn_blocking(move || ctx.redact(&text) != text).await;
                found
                    .unwrap_or(true)
                    .then(|| "Something in them looks like a secret".to_owned())
            }
        };
        let workflows: Vec<&str> = new.workflows().map(String::as_str).collect();
        Ok(match (secret, workflows.as_slice()) {
            (Some(secret), _) => Some(secret),
            (None, []) => None,
            (None, [one]) => Some(format!(
                "They change {}, which decides what the checks do",
                pull::line(one, 80)
            )),
            (None, many) => Some(format!(
                "They change {} files in .github/, which decide what the checks do",
                many.len()
            )),
        })
    }

    /// Whether these commits may leave. Some have to be looked at by the owner first.
    async fn may_push(
        self: &Arc<Self>,
        followed: &Followed,
        pull: &Pull,
        new: &New,
        waits: bool,
    ) -> Result<(), Wait> {
        let number = pull.number;
        if followed.allowed.contains(&new.tip) {
            return Ok(());
        }
        let Some(warning) = self.caution(&pull.branch, new).await.map_err(Wait::Pause)? else {
            return Ok(());
        };
        let commits: Vec<String> = new
            .commits
            .iter()
            .take(20)
            .map(|(id, says)| format!("{id} {says}"))
            .collect();
        let count = match new.commits.len() {
            1 => "1 commit".to_owned(),
            many => format!("{many} commits"),
        };
        let ask = Ask {
            key: format!("push:{}", new.tip),
            title: format!("Push {count} to #{number}?"),
            text: self.ctx.redact(&commits.join("\n")),
            warning: Some(warning),
            shows: None,
            choices: vec!["Don't push".to_owned(), "Push".to_owned()],
        };
        let answer = match waits {
            true => Some(self.put(ask).await),
            false => self.ask(number, ask),
        };
        match answer {
            None => Err(Wait::Later),
            Some(Answer::Chose(1)) => {
                self.update(|state| {
                    if let Some(one) = state.kept.followed.get_mut(&number) {
                        one.allowed.insert(new.tip.clone());
                    }
                });
                Ok(())
            }
            Some(_) => Err(Wait::Pause("its new commits were not pushed".to_owned())),
        }
    }

    /// Do what the model said about comments, now that its commits are on GitHub, and close
    /// the fix that they came from.
    async fn settle(
        &self,
        way: &Way,
        number: u64,
        commits: &[(String, String)],
    ) -> Result<(), Wait> {
        let (followed, _) = self.both(number).ok_or(Wait::Later)?;
        let (running, marks) = {
            let state = self.state();
            let running = state.running.clone();
            let of = |running: &Running| running.number == number && running.ended.is_some();
            let running = running
                .filter(of)
                .or_else(|| state.held.get(&number).cloned());
            let marks: Vec<(String, Cause, Mark)> = state
                .marks
                .iter()
                .filter_map(|(id, mark)| {
                    let (of, cause) = state.names.get(id)?;
                    (*of == number).then(|| (id.clone(), cause.clone(), mark.clone()))
                })
                .collect();
            (running, marks)
        };
        let mut answers = std::collections::BTreeMap::new();
        let mut answered = BTreeSet::new();
        for (id, cause, mark) in marks {
            answered.insert(id.clone());
            let said = self.settle_one(way, &followed, commits, &cause, mark).await;
            answers.insert(id, said);
        }
        let Some(running) = running else {
            return Ok(());
        };
        let fix = followed.fixes.last().filter(|fix| !fix.over);
        let causes = fix.map(|fix| fix.causes.clone()).unwrap_or_default();
        for cause in &causes {
            let Cause::Comment { id, .. } = cause else {
                continue;
            };
            if !answered.contains(id) {
                let why = "The model said nothing about it".to_owned();
                let mark = Mark::Left(why.clone());
                self.settle_one(way, &followed, commits, cause, mark).await;
                answers.insert(id.clone(), why);
            }
        }
        let did_nothing = commits.is_empty() && answered.is_empty();
        self.update(|state| {
            // Another one may run by now, if this one was held.
            state.running.take_if(|other| other.turn == running.turn);
            state.held.remove(&number);
            if let Some(one) = state.kept.followed.get_mut(&number) {
                one.cost = one.cost.saturating_add(running.spent);
                if let Some(fix) = one.fixes.last_mut() {
                    fix.over = true;
                    fix.commits = commits.to_vec();
                    fix.answers = answers.clone();
                }
            }
        });
        self.ctx.record(
            "auto_merge.fix",
            json!({
                "number": number,
                "turn": running.turn,
                "causes": causes.iter().map(recorded).collect::<Vec<_>>(),
                "commits": commits.iter().map(|(id, _)| id).collect::<Vec<_>>(),
                "comments": answers,
            }),
        );
        match running.ended {
            Some(TurnReason::Interrupted) => Err(Wait::Pause("the fix was interrupted".to_owned())),
            Some(TurnReason::Error | TurnReason::Stopped) if did_nothing => {
                Err(Wait::Pause("the fix ended before it was done".to_owned()))
            }
            _ if did_nothing => Err(Wait::Pause(
                "the model ended a fix without a commit".to_owned(),
            )),
            _ => Ok(()),
        }
    }

    /// What became of one comment, in words.
    async fn settle_one(
        &self,
        way: &Way,
        followed: &Followed,
        commits: &[(String, String)],
        cause: &Cause,
        mark: Mark,
    ) -> String {
        let Cause::Comment {
            node,
            what,
            by,
            person,
            place,
            last,
            ..
        } = cause
        else {
            return String::new();
        };
        let number = followed.number;
        let settings = followed.settings;
        let leave = |why: &str| {
            let where_ = place.as_deref().map(|place| format!(": {place}"));
            self.update(|state| {
                if let Some(one) = state.kept.followed.get_mut(&number) {
                    one.left.insert(node.clone(), last.clone());
                }
            });
            if *what != Said::Conversation {
                let why = pull::line(&self.ctx.redact(why), 200);
                self.left(
                    number,
                    Some(format!("note:{last}")),
                    &format!(
                        "@{by}'s comment on #{number} is left to you{}. {why}",
                        where_.unwrap_or_default()
                    ),
                    "Answer or resolve it on GitHub, and Auto-Merge goes on",
                );
            }
            why.to_owned()
        };
        let text = match mark {
            Mark::Left(why) => return leave(&why),
            Mark::Fixed(_) if commits.is_empty() => {
                return leave("The model says that it is fixed, but made no commit");
            }
            Mark::Fixed(text) => text,
        };
        self.update(|state| {
            if let Some(one) = state.kept.followed.get_mut(&number) {
                one.left.insert(node.clone(), last.clone());
                if *person && (settings.resolves() || *what == Said::Conversation) {
                    one.settled.insert(by.clone());
                }
            }
        });
        let commit = commits
            .first()
            .map(|(id, _)| id.as_str())
            .unwrap_or_default();
        let done = async {
            let writer = self.writer(&way.repository).await.map_err(Refusal::new)?;
            if settings.replies() && *what != Said::Review {
                let text = text.unwrap_or_else(|| format!("Fixed in {commit}"));
                let text = harmless(&self.ctx.redact(&text));
                let text = format!("{text}\n\n{SIGNED}");
                match what {
                    Said::Thread => writer.reply(node, &text).await?,
                    _ => writer.comment(number, &text).await?,
                }
            }
            if settings.resolves() && *what == Said::Thread {
                writer.resolve(node).await?;
            }
            Ok::<_, Refusal>(())
        };
        match done.await {
            Ok(()) => {
                if *what == Said::Thread && !settings.resolves() {
                    self.left(
                        number,
                        Some(format!("note:{last}")),
                        &format!("@{by}'s comment on #{number} is fixed and still open"),
                        &format!(
                            "Resolving is off. Resolve it on GitHub, or turn it on in \
                             /auto-merge status {number}"
                        ),
                    );
                }
                format!("Fixed in {commit}")
            }
            Err(refusal) => leave(&format!("GitHub didn't take the answer: {}", refusal.says)),
        }
    }

    /// Everything that a fix could be for.
    async fn causes(&self, way: &Way, pull: &Pull) -> Result<Vec<Cause>, Wait> {
        let (followed, talk, owner) = {
            let state = self.state();
            let followed = state.kept.followed.get(&pull.number).ok_or(Wait::Later)?;
            let talk = state.talks.get(&pull.number).cloned().unwrap_or_default();
            let owner = state.place.as_ref().map(|place| place.owner.clone());
            (followed.clone(), talk, owner.unwrap_or_default())
        };
        let mut causes = Vec::new();
        if pull.merges == Some(false) {
            causes.push(Cause::Conflict);
        }
        for check in pull.failed() {
            let name = check.name.clone();
            let cause = Cause::Check { name };
            if !causes.contains(&cause) {
                causes.push(cause);
            }
        }
        let own_words =
            |note: &pull::Note| note.by.name == owner && note.text.trim_end().ends_with(SIGNED);
        for thread in &talk.threads {
            let mut last = None;
            let mut person = None;
            for note in thread.notes.iter().filter(|note| !own_words(note)) {
                let counts = followed.handed.contains(&thread.id)
                    || self.counts(way, &note.by, &owner).await?;
                if counts {
                    last = Some(note);
                    if !note.by.is_app {
                        person = Some(note.by.name.clone());
                    }
                }
            }
            if let Some(last) = last {
                causes.push(Cause::Comment {
                    id: String::new(),
                    node: thread.id.clone(),
                    what: Said::Thread,
                    person: person.is_some(),
                    by: person.unwrap_or_else(|| last.by.name.clone()),
                    place: Some(thread.place()),
                    last: last.id.clone(),
                });
            }
        }
        for (what, notes) in [
            (Said::Review, &talk.reviews),
            (Said::Conversation, &talk.comments),
        ] {
            for note in notes.iter().filter(|note| !own_words(note)) {
                let handed = followed.handed.contains(&note.id);
                let seen = what == Said::Conversation && followed.seen.contains(&note.id);
                if !handed && (seen || !self.counts(way, &note.by, &owner).await?) {
                    continue;
                }
                causes.push(Cause::Comment {
                    id: String::new(),
                    node: note.id.clone(),
                    what,
                    person: !note.by.is_app,
                    by: note.by.name.clone(),
                    place: None,
                    last: note.id.clone(),
                });
            }
        }
        Ok(causes)
    }

    /// Whether the model may be given what `who` wrote.
    pub(crate) async fn counts_for(
        &self,
        reader: &dyn GitHubReader,
        who: &pull::Who,
        owner: &str,
    ) -> Result<bool, GitHubProblem> {
        if who.is_app || who.name == owner {
            return Ok(true);
        }
        let known = self.state().writers.get(&who.name).copied();
        if let Some((since, may)) = known
            && since.elapsed() < WRITERS
        {
            return Ok(may);
        }
        let may = pull::can_write(reader, &who.name).await?;
        let mut state = self.state();
        state
            .writers
            .insert(who.name.clone(), (Instant::now(), may));
        Ok(may)
    }

    async fn counts(&self, way: &Way, who: &pull::Who, owner: &str) -> Result<bool, Wait> {
        Ok(self.counts_for(&*way.reader, who, owner).await?)
    }

    /// What Servo fixes, and what it leaves to the owner.
    fn sort(followed: &Followed, causes: Vec<Cause>) -> (Vec<Cause>, Vec<Cause>) {
        let settings = followed.settings;
        let mut ours = Vec::new();
        let mut theirs = Vec::new();
        for cause in causes {
            let (on, over) = match &cause {
                Cause::Conflict => (settings.conflicts, false),
                Cause::Check { .. } => (settings.ci, false),
                Cause::Comment {
                    node, last, what, ..
                } => {
                    let left = followed.left.get(node) == Some(last);
                    let handed = followed.handed.contains(node);
                    // What was left, and a talk that holds nothing up, is over.
                    let over = left && *what != Said::Thread;
                    if left && *what == Said::Thread {
                        theirs.push(cause);
                        continue;
                    }
                    (settings.comments || handed, over)
                }
            };
            match (over, on) {
                (true, _) => {}
                (_, true) => ours.push(cause),
                (_, false) => theirs.push(cause),
            }
        }
        if ours.iter().all(Cause::is_report) {
            ours.clear();
        }
        theirs.retain(|cause| !cause.is_report());
        (ours, theirs)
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
                &format!("Fixing merge conflicts is off. Ask for the fix, or {turn_on}"),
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
                    Cause::Check { name } => Some(name.as_str()),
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
                &format!("Fixing failed checks is off. Ask for the fix, or {turn_on}"),
            );
        }
        for cause in &fresh {
            if let Cause::Comment { id, by, place, .. } = cause {
                let place = place.as_deref().map(|place| format!(": {place}"));
                let says = format!("@{by} commented on #{number}{}", place.unwrap_or_default());
                self.warn(
                    &says,
                    &format!("Fixing comments is off. Ask for the fix, or {turn_on}"),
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

    /// The open threads of `number` that only people wrote in whose word does not count, as
    /// far as is known.
    pub(crate) fn strangers(&self, number: u64) -> Vec<pull::Thread> {
        let state = self.state();
        let owner = state
            .place
            .as_ref()
            .map(|place| place.owner.clone())
            .unwrap_or_default();
        let (Some(talk), Some(one)) = (state.talks.get(&number), state.kept.followed.get(&number))
        else {
            return Vec::new();
        };
        let stranger = |note: &pull::Note| {
            !note.by.is_app
                && note.by.name != owner
                && state
                    .writers
                    .get(&note.by.name)
                    .is_some_and(|(_, may)| !may)
        };
        let threads = talk.threads.iter();
        threads
            .filter(|thread| !one.handed.contains(&thread.id))
            .filter(|thread| !thread.notes.is_empty() && thread.notes.iter().all(stranger))
            .cloned()
            .collect()
    }

    /// Fetch the pull request, and give the project its commit and that of its base branch.
    async fn hand_in(&self, way: &Way, pull: &Pull) -> Result<(Store, [String; 2]), Wait> {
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

    /// Start a turn that sees to `causes`. It goes on with the fix that is held, if there is
    /// one: they are pushed together, and count as one.
    async fn fix(self: &Arc<Self>, way: &Way, pull: &Pull, causes: Vec<Cause>) -> Result<(), Wait> {
        let number = pull.number;
        let limits = self.hub.config().limits;
        let (followed, _) = self.both(number).ok_or(Wait::Later)?;
        let before = self.unfinished(number);
        let again = before.is_some();
        let spent = before.map_or(0, |before| before.spent);
        if !again && followed.counted >= limits.fixes {
            return Err(Wait::Pause(match limits.fixes {
                1 => "it made its 1 fix".to_owned(),
                many => format!("it made its {many} fixes"),
            }));
        }
        let limit = limits.cost * 1_000_000.0;
        let cost = followed.cost.saturating_add(spent);
        if cost > 0 && cost as f64 >= limit {
            return Err(Wait::Pause(format!(
                "its fixes cost ${:.2}",
                cost as f64 / 1_000_000.0
            )));
        }
        for cause in &causes {
            if let Cause::Check { name } = cause
                && followed
                    .tried
                    .get(name)
                    .is_some_and(|tried| *tried >= limits.same_check)
            {
                return Err(Wait::Pause(format!(
                    "{name} still fails after {} fixes",
                    limits.same_check
                )));
            }
        }
        // It merges and commits on top of what GitHub has.
        let (store, refs) = self.hand_in(way, pull).await?;
        let head = store.tip(&pull.branch).await.map_err(push_failed)?;
        let compared = store.compare(&self.ctx, &pull.branch, Some(&head), &pull.base);
        let behind = matches!(
            compared.await.map_err(push_failed)?,
            Compared::Behind | Compared::Apart
        );
        let mut conflicts = Vec::new();
        if causes.contains(&Cause::Conflict) {
            let base = store.tip(&pull.base).await.map_err(push_failed)?;
            conflicts = store.conflicts(&head, &base).await;
        }
        let causes = self.name(number, causes);
        let waits = match causes.contains(&Cause::Conflict) {
            true => 0,
            false => pull.running(),
        };
        // What was made while checks ran is pushed by the model.
        let held = followed.given_for(&pull.head).is_some();
        let pushes = held && waits == 0 && !causes.contains(&Cause::Conflict);
        let brief = crate::brief::Brief {
            repository: &way.repository,
            pull,
            causes: &causes,
            conflicts: &conflicts,
            behind,
            refs: &refs,
            settings: followed.settings,
            waits,
            again,
            pushes,
        };
        let talk = self.state().talks.get(&number).cloned().unwrap_or_default();
        let trusted = self.trusted(&*way.reader, number, &talk).await?;
        let outside = brief.outside(&*way.reader, &talk, &trusted).await;
        let turn = OwnTurn::new(crate::ID, brief.cause(), brief.text()).with_outside(outside);
        let session = self.ctx.session().ok_or(Wait::Later)?;
        // One may have begun while GitHub was asked.
        let started = session.start_turn(turn).await;
        let started = started.map_err(|error| Wait::Pause(error.to_string()))?;
        self.runs(number, started.clone(), spent);
        self.update(|state| {
            let Some(one) = state.kept.followed.get_mut(&number) else {
                return;
            };
            one.yes = None;
            let keys = causes.iter().map(|cause| cause.key(&pull.head));
            match &mut one.given {
                Some(given) if given.head == pull.head => given.keys.extend(keys),
                given => {
                    *given = (waits > 0).then(|| Given {
                        head: pull.head.clone(),
                        keys: keys.collect(),
                        asked: false,
                    });
                }
            }
            for cause in &causes {
                match cause {
                    Cause::Check { name } => {
                        *one.tried.entry(name.clone()).or_default() += 1;
                    }
                    Cause::Comment {
                        node,
                        what,
                        by,
                        person,
                        ..
                    } => {
                        if *what == Said::Conversation {
                            one.seen.insert(node.clone());
                            one.handed.remove(node);
                            if *person {
                                one.settled.insert(by.clone());
                            }
                        }
                    }
                    Cause::Conflict => {}
                }
            }
            if let Some(fix) = one.fixes.last_mut().filter(|fix| again && !fix.over) {
                fix.causes.extend(causes.iter().cloned());
                return;
            }
            one.counted += 1;
            one.fixes.push(Fix {
                causes: causes.clone(),
                turn: started.to_string(),
                commits: Vec::new(),
                answers: std::collections::BTreeMap::new(),
                over: false,
            });
        });
        Ok(())
    }

    /// The IDs of the comments that the model may read.
    pub(crate) async fn trusted(
        &self,
        reader: &dyn GitHubReader,
        number: u64,
        talk: &pull::Talk,
    ) -> Result<BTreeSet<String>, GitHubProblem> {
        let (owner, given) = {
            let state = self.state();
            let owner = state.place.as_ref().map(|place| place.owner.clone());
            let followed = state.kept.followed.get(&number);
            let given = followed.map(|followed| followed.handed.clone());
            (owner.unwrap_or_default(), given.unwrap_or_default())
        };
        let mut notes: Vec<(bool, &pull::Note)> = Vec::new();
        for thread in &talk.threads {
            let handed = given.contains(&thread.id);
            notes.extend(thread.notes.iter().map(|note| (handed, note)));
        }
        for note in talk.reviews.iter().chain(&talk.comments) {
            notes.push((given.contains(&note.id), note));
        }
        let mut trusted = BTreeSet::new();
        for (handed, note) in notes {
            if handed || self.counts_for(reader, &note.by, &owner).await? {
                trusted.insert(note.id.clone());
            }
        }
        Ok(trusted)
    }

    /// Give each comment a name that the model can type.
    fn name(&self, number: u64, causes: Vec<Cause>) -> Vec<Cause> {
        self.update(|state| {
            let named = causes.into_iter().map(|mut cause| {
                name_in(state, number, &mut cause);
                cause
            });
            named.collect()
        })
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
        if pull.in_the_way == InTheWay::Behind && pull.merges != Some(false) && !pull.runs() {
            if followed.updating.as_ref() != Some(&pull.head) {
                let writer = self.writer(&way.repository).await.map_err(Wait::Pause)?;
                self.update(|state| {
                    if let Some(one) = state.kept.followed.get_mut(&number) {
                        one.updating = Some(pull.head.clone());
                    }
                });
                if let Err(refusal) = writer.update(number, &pull.head).await {
                    return Err(Wait::Pause(format!(
                        "GitHub didn't update its branch: {}",
                        refusal.says
                    )));
                }
                return Ok(true);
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
        let talk = self.state().talks.get(&number).cloned().unwrap_or_default();
        let warning = unusual(&followed, &pull, &talk.below, &missing);
        // Without a way to do it, it is the owner's.
        let writer = self.writer(&way.repository).await;
        let merge = match &writer {
            Ok(_) => followed.settings.merge,
            Err(_) => Merge::None,
        };
        if let Some(yes) = &followed.yes
            && yes.head == pull.head
            && yes.base == pull.base
        {
            return self.merge(way, &pull, yes.clone()).await;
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
                let yes = Yes {
                    head: pull.head.clone(),
                    base: pull.base.clone(),
                    asked_ms: None,
                };
                self.merge(way, &pull, yes).await
            }
            _ => self.ask_to_merge(way, &pull, warning).await,
        }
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
        let fixes: Vec<&Fix> = followed.fixes.iter().filter(|fix| fix.over).collect();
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
        let (label, shows) = if fixes.is_empty() {
            let store = self.store(way).await?;
            let branches = [pull.branch.as_str(), pull.base.as_str()];
            store.fetch(&branches).await.map_err(push_failed)?;
            let changes = store.changes(&pull.branch, &pull.base).await;
            let changes = changes.map_err(push_failed)?;
            ("Show the changes".to_owned(), changes.trim_end().to_owned())
        } else {
            let label = match fixes.len() {
                1 => "Show the fix".to_owned(),
                many => format!("Show the {many} fixes"),
            };
            let shown: Vec<String> = fixes.iter().map(|fix| shown(fix)).collect();
            (label, shown.join("\n"))
        };
        let shows = format!("{shows}\n\n{ends}");
        let ask = Ask {
            key: format!("merge:{like}"),
            title: format!("Merge #{number} into {}?", pull::line(&pull.base, 60)),
            text: pull.title.clone(),
            warning,
            shows: Some((label, servo_agent_sdk::display_safe(&shows).into_owned())),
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
                let yes = Yes {
                    head: pull.head.clone(),
                    base: pull.base.clone(),
                    asked_ms: Some(now_ms()),
                };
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
        self.update(|state| {
            if let Some(one) = state.kept.followed.get_mut(&number) {
                one.yes = Some(yes.clone());
                if yes.asked_ms.is_some() {
                    // They have looked.
                    one.settled.clear();
                    one.others.clear();
                }
            }
        });
        // Nothing but this says where it goes, and GitHub does not check it.
        let (place, pulls) = pull::read(&*way.reader, &[], &[number]).await?;
        let now = pulls.into_iter().next().ok_or(Wait::Later)?;
        let same = now.head == yes.head && now.base == yes.base && now.is_ready();
        self.update(|state| state.pulls.insert(number, now.clone()));
        if !same {
            return Ok(true);
        }
        let writer = self.writer(&way.repository).await.map_err(Wait::Pause)?;
        let merges = Merges {
            yes,
            method: place.method.clone(),
            name: None,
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
        let set = |merges: Option<Merges>| {
            self.update(|state| {
                if let Some(one) = state.kept.followed.get_mut(&number) {
                    one.merges = merges;
                }
            });
        };
        match asked {
            Ok(Merging::Pending(name)) => {
                set(Some(Merges {
                    name: Some(name),
                    ..merges
                }));
                Ok(true)
            }
            Ok(Merging::Queued) => {
                set(Some(Merges {
                    name: None,
                    ..merges
                }));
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
                set(Some(merges));
                if let Some((followed, _)) = self.both(number) {
                    self.finished(&followed, &merged);
                }
                Ok(false)
            }
            // Nobody knows whether it began, so what the pull request is like decides.
            Err(refusal) if refusal.status.is_none() => Ok(true),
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
    async fn watch_merge(&self, way: &Way, pull: &Pull, merges: Merges) -> Result<bool, Wait> {
        if let Some(name) = &merges.name {
            let writer = self.writer(&way.repository).await.map_err(Wait::Pause)?;
            let asked = writer.merged(pull.number, name).await;
            return self.merging(pull, merges.clone(), asked);
        }
        if pull.queued {
            return Ok(false);
        }
        // It left the queue, or the request never arrived.
        self.refused(pull, &merges, "it left the merge queue")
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
            state.held.remove(&number);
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
            let late = match self.able().await {
                Ok((_, repository)) => match self.writer(&repository).await {
                    Ok(writer) => writer.leave_queue(&pull.id).await.is_err(),
                    Err(_) => true,
                },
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
            state.held.remove(&number);
            if state
                .running
                .as_ref()
                .is_some_and(|running| running.number == number)
            {
                state.running = None;
            }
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

    fn warn(&self, says: &str, hint: &str) {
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

/// Give a comment the name that it has already, or a new one.
pub(crate) fn name_in(state: &mut State, number: u64, cause: &mut Cause) {
    let whole = cause.clone();
    let Cause::Comment { id, node, .. } = cause else {
        return;
    };
    let known = state
        .names
        .iter()
        .find_map(|(name, (_, known))| match known {
            Cause::Comment { node: known, .. } if known == node => Some(name.clone()),
            _ => None,
        });
    *id = known.unwrap_or_else(|| {
        state.kept.named += 1;
        format!("c{}", state.kept.named)
    });
    let name = id.clone();
    let named = match whole {
        Cause::Comment {
            node,
            what,
            by,
            person,
            place,
            last,
            ..
        } => Cause::Comment {
            id: name.clone(),
            node,
            what,
            by,
            person,
            place,
            last,
        },
        other => other,
    };
    state.names.insert(name, (number, named));
}

/// Whether `causes` are reason enough for a turn, whether checks run or not.
fn starts(causes: &[Cause]) -> bool {
    !causes.iter().all(Cause::is_report)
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

fn push_failed(why: String) -> Wait {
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

/// What is not as usual about merging it, in one line.
fn unusual(followed: &Followed, pull: &Pull, below: &[u64], missing: &[String]) -> Option<String> {
    let names = |all: &BTreeSet<String>, sign: &str| {
        let all: Vec<String> = all.iter().map(|name| format!("{sign}{name}")).collect();
        all.join(", ")
    };
    let mut says = Vec::new();
    if !below.is_empty() {
        let below: Vec<String> = below.iter().map(|number| format!("#{number}")).collect();
        says.push(format!("Merges {} with it", below.join(", ")));
    }
    if !followed.settled.is_empty() {
        says.push(format!(
            "Servo {} a comment by {}",
            if followed.settings.resolves() {
                "resolved"
            } else {
                "answered"
            },
            names(&followed.settled, "@")
        ));
    }
    if !followed.others.is_empty() {
        says.push(format!("Commits by {}", names(&followed.others, "")));
    }
    if pull.checks.is_empty() {
        says.push("It has no checks".to_owned());
    } else if !missing.is_empty() {
        says.push(format!("No longer checked: {}", missing.join(", ")));
    }
    (!says.is_empty()).then(|| pull::line(&says.join(". "), 200))
}

/// A fix with its cause and its commits, in a line or two.
pub(crate) fn shown(fix: &Fix) -> String {
    let causes: Vec<String> = fix.causes.iter().map(Cause::says).collect();
    let mut says = causes.join(", ");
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
fn recorded(cause: &Cause) -> serde_json::Value {
    match cause {
        Cause::Conflict => json!({ "kind": "conflict" }),
        Cause::Check { name } => json!({ "kind": "check", "name": name }),
        Cause::Comment { id, node, what, .. } => {
            json!({ "kind": "comment", "what": what, "id": id, "node": node })
        }
    }
}

#[cfg(test)]
mod tests;
