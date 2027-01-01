//! What is new on a pull request, and what of it the model hears.
//!
//! Each thing has a key, and the model is told of each key once: as the cause of a turn, or in a
//! line under a command's output while one runs. What it makes of it is not judged.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use servo_agent_plugin_sdk::{GitHubProblem, GitHubReader};

use crate::brief::also;
use crate::pull::{self, Pull, Talk, Thread, Who};
use crate::track::{Cause, Followed, Said, State, Track};
use crate::work::{SIGNED, Wait, Way};

/// How long what is known of who can write stays true.
const WRITERS: Duration = Duration::from_secs(600);
/// How long to wait for another comment before the model gets those that are there.
pub(crate) const QUIET: Duration = Duration::from_secs(60);

/// What a look at the comments goes by.
struct Eyes {
    owner: String,
    handed: BTreeSet<String>,
    seen: BTreeSet<String>,
}

impl Eyes {
    /// Whether Servo wrote it, under the owner's name.
    fn is_own(&self, note: &pull::Note) -> bool {
        note.by.name == self.owner && note.text.trim_end().ends_with(SIGNED)
    }
}

impl Track {
    /// Everything that is open on `pull` and that the model may hear of.
    pub(crate) async fn causes(&self, way: &Way, pull: &Pull) -> Result<Vec<Cause>, Wait> {
        let number = pull.number;
        let talk = {
            let state = self.state();
            state.talks.get(&number).cloned().unwrap_or_default()
        };
        let open = self.open_comments(&*way.reader, number, &talk).await?;
        let mut causes = in_the_way(pull);
        causes.extend(open.iter().cloned());
        self.state().open.insert(number, open);
        Ok(causes)
    }

    /// The open comments whose authors count, each with its name.
    pub(crate) async fn open_comments(
        &self,
        reader: &dyn GitHubReader,
        number: u64,
        talk: &Talk,
    ) -> Result<Vec<Cause>, GitHubProblem> {
        let eyes = {
            let state = self.state();
            let owner = state.place.as_ref().map(|place| place.owner.clone());
            let one = state.kept.followed.get(&number);
            Eyes {
                owner: owner.unwrap_or_default(),
                handed: one.map(|one| one.handed.clone()).unwrap_or_default(),
                seen: one.map(|one| one.seen.clone()).unwrap_or_default(),
            }
        };
        let mut open = Vec::new();
        for thread in &talk.threads {
            open.extend(self.thread(reader, thread, &eyes).await?);
        }
        for (what, notes) in [
            (Said::Review, &talk.reviews),
            (Said::Conversation, &talk.comments),
        ] {
            for note in notes.iter().filter(|note| !eyes.is_own(note)) {
                let handed = eyes.handed.contains(&note.id);
                let seen = eyes.seen.contains(&note.id);
                if !handed && (seen || !self.counts_for(reader, &note.by, &eyes.owner).await?) {
                    continue;
                }
                open.push(Cause::Comment {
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
        Ok(self.name(number, open))
    }

    /// `thread` as something to see to, if somebody wrote in it whose word counts.
    async fn thread(
        &self,
        reader: &dyn GitHubReader,
        thread: &Thread,
        eyes: &Eyes,
    ) -> Result<Option<Cause>, GitHubProblem> {
        let handed = eyes.handed.contains(&thread.id);
        let mut last = None;
        let mut person = None;
        for note in thread.notes.iter().filter(|note| !eyes.is_own(note)) {
            if handed || self.counts_for(reader, &note.by, &eyes.owner).await? {
                last = Some(note);
                if !note.by.is_app {
                    person = Some(note.by.name.clone());
                }
            }
        }
        Ok(last.map(|last| Cause::Comment {
            id: String::new(),
            node: thread.id.clone(),
            what: Said::Thread,
            person: person.is_some(),
            by: person.unwrap_or_else(|| last.by.name.clone()),
            place: Some(thread.place()),
            last: last.id.clone(),
        }))
    }

    /// Whether the model may be given what `who` wrote.
    pub(crate) async fn counts_for(
        &self,
        reader: &dyn GitHubReader,
        who: &Who,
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

    /// The IDs of the comments that the model may read.
    pub(crate) async fn trusted(
        &self,
        reader: &dyn GitHubReader,
        number: u64,
        talk: &Talk,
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

    /// The open threads of `number` that only people wrote in whose word does not count, as
    /// far as is known.
    pub(crate) fn strangers(&self, number: u64) -> Vec<Thread> {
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

    /// Give each comment a name that the model can type.
    fn name(&self, number: u64, causes: Vec<Cause>) -> Vec<Cause> {
        if causes.is_empty() {
            return causes;
        }
        self.update(|state| {
            let named = causes.into_iter().map(|mut cause| {
                name_in(state, number, &mut cause);
                cause
            });
            named.collect()
        })
    }

    /// How long the new comments among `fresh` still have to be left alone, for more that may
    /// come. `None` when that is over, or there are none.
    pub(crate) fn quiet(&self, number: u64, fresh: &[Cause]) -> Option<Duration> {
        let keys: BTreeSet<String> = fresh
            .iter()
            .filter(|cause| matches!(cause, Cause::Comment { .. }) && !cause.is_report())
            .map(|cause| cause.key(""))
            .collect();
        let mut state = self.state();
        if keys.is_empty() {
            state.quiet.remove(&number);
            return None;
        }
        let now = Instant::now();
        let known = state
            .quiet
            .entry(number)
            .or_insert_with(|| (keys.clone(), now));
        if known.0 != keys {
            *known = (keys, now);
        }
        QUIET.checked_sub(known.1.elapsed())
    }

    /// What is new since the model last heard, for a line under its command's output while a
    /// turn runs. A turn that Servo started takes it on. One of the owner's may be about
    /// something else, so what is still open after it wakes the model all the same.
    pub(crate) fn mention(&self) -> Option<String> {
        let most = self.hub.config().limits.same_check;
        let news: Vec<(u64, bool, String, Vec<Cause>)> = {
            let state = self.state();
            let turn = state.turn.as_ref()?;
            let own = state.running.as_ref().filter(|run| run.turn == *turn);
            let own = own.map(|run| run.number);
            let followed = state.kept.followed.values();
            followed
                .filter(|one| own.is_none_or(|own| own == one.number))
                .filter_map(|one| {
                    let news = news(&state, one, most);
                    let head = state.pulls.get(&one.number)?.head.clone();
                    (!news.is_empty()).then_some((one.number, own.is_some(), head, news))
                })
                .collect()
        };
        if news.is_empty() {
            return None;
        }
        let says: Vec<String> = self.update(|state| {
            let mut says = Vec::new();
            for (number, own, head, causes) in &news {
                match state.kept.followed.get_mut(number).filter(|_| *own) {
                    Some(one) => one.hand(causes, head),
                    None => {
                        let keys = causes.iter().map(|cause| cause.key(head));
                        state.mentioned.extend(keys);
                    }
                }
                if let Some(pull) = state.pulls.get(number) {
                    says.push(also(pull, causes));
                }
            }
            says
        });
        Some(says.join("\n"))
    }

    /// What of `number` the model has not heard of yet, though a line would say so.
    pub(crate) fn unheard(&self, number: u64) -> Vec<Cause> {
        let most = self.hub.config().limits.same_check;
        let state = self.state();
        let one = state.kept.followed.get(&number);
        one.map_or_else(Vec::new, |one| news(&state, one, most))
    }
}

/// What a line under a command's output is about. A check that fails too often is left out,
/// since Servo pauses for it.
fn news(state: &State, one: &Followed, most: u32) -> Vec<Cause> {
    let Some(pull) = state.pulls.get(&one.number) else {
        return Vec::new();
    };
    if one.paused.is_some() || !pull.is_open() {
        return Vec::new();
    }
    let mut causes = in_the_way(pull);
    causes.retain(|cause| *cause != Cause::Outdated);
    causes.extend(state.open.get(&one.number).into_iter().flatten().cloned());
    let (mut fresh, _) = sort(one, &pull.head, causes);
    fresh.retain(|cause| {
        let often = match cause {
            Cause::Check { name, .. } => one.tried.get(name).is_some_and(|tried| *tried >= most),
            _ => false,
        };
        !often && !cause.is_report() && !state.mentioned.contains(&cause.key(&pull.head))
    });
    fresh
}

/// What GitHub itself says is in the way.
pub(crate) fn in_the_way(pull: &Pull) -> Vec<Cause> {
    let mut causes = Vec::new();
    if pull.merges == Some(false) {
        causes.push(Cause::Conflict);
    }
    for check in pull.failed() {
        let cause = Cause::Check {
            name: check.name.clone(),
            job: check.job,
        };
        if !causes.contains(&cause) {
            causes.push(cause);
        }
    }
    if pull.is_only_behind() {
        causes.push(Cause::Outdated);
    }
    causes
}

/// What of `causes` is new to the model, and what the settings leave to the owner.
pub(crate) fn sort(one: &Followed, head: &str, causes: Vec<Cause>) -> (Vec<Cause>, Vec<Cause>) {
    let settings = one.settings;
    let mut fresh = Vec::new();
    let mut theirs = Vec::new();
    for cause in causes {
        let on = match &cause {
            Cause::Conflict | Cause::Outdated => settings.conflicts,
            Cause::Check { .. } => settings.ci,
            Cause::Comment { node, .. } => settings.comments || one.handed.contains(node),
            Cause::Unpushed { .. } => true,
        };
        match on {
            true if !one.told_model.contains(&cause.key(head)) => fresh.push(cause),
            false if !cause.is_report() => theirs.push(cause),
            _ => {}
        }
    }
    (fresh, theirs)
}

/// Give a comment the name that it has already, or a new one.
fn name_in(state: &mut State, number: u64, cause: &mut Cause) {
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
    state.names.insert(id.clone(), (number, cause.clone()));
}

#[cfg(test)]
mod tests;
