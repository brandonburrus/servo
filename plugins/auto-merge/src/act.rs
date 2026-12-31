//! What the model does on GitHub with its command: push, answer and resolve comments, and have
//! a check run again.
//!
//! The model only says what. Servo does it outside the sandbox, with the owner's login, on a
//! pull request that they turned auto-merge on for, and after the same looks each time. It
//! works in every turn. Only in one that the owner's message began do their settings and limits
//! not hold.

use std::sync::Arc;
use std::time::Instant;

use serde_json::json;

use crate::ask::Ask;
use crate::brief::{also, quoted, some};
use crate::events::in_the_way;
use crate::git::{Compared, New};
use crate::pull::{self, Pull, short};
use crate::track::{Answer, Cause, Followed, Posted, Said, Track, Yes};
use crate::work::{SIGNED, Wait, Way};
use crate::write::harmless;

type Done = Result<String, String>;

/// Why a push did not happen.
enum NoPush {
    /// The owner, or something of theirs, said no. Servo waits until they have looked.
    Pause(String),
    Not(String),
}

impl From<Wait> for NoPush {
    fn from(wait: Wait) -> Self {
        match wait {
            Wait::Pause(why) => Self::Pause(why),
            wait @ Wait::Later => Self::Not(wait.says()),
        }
    }
}

impl Track {
    /// Whether the turn that runs is one that Servo started for `number`.
    fn is_woken_for(&self, number: u64) -> bool {
        let woken = self.state().woken_for();
        woken == Some(number)
    }

    /// Whether the turn that runs is one that the owner's message began. In every other one,
    /// whoever started it, their settings and limits hold.
    fn is_owners_turn(&self) -> bool {
        let state = self.state();
        state.owners && state.woken_for().is_none()
    }

    /// Which pull request a command is about that does not have to name one.
    fn which(&self, number: Option<u64>) -> Result<u64, String> {
        let state = self.state();
        if state.turn.is_none() {
            return Err("this works only while a turn of yours runs".to_owned());
        }
        let followed = &state.kept.followed;
        if let Some(number) = number {
            return match followed.contains_key(&number) {
                true => Ok(number),
                false => Err(format!("auto-merge is not on for #{number}")),
            };
        }
        if let Some(number) = state.woken_for() {
            return Ok(number);
        }
        let current = state.kept.branches.last();
        let mut on = followed.values().filter(|one| Some(&one.branch) == current);
        if let (Some(one), None) = (on.next(), on.next()) {
            return Ok(one.number);
        }
        let numbers: Vec<String> = followed.keys().map(|number| format!("#{number}")).collect();
        match followed.keys().next() {
            None => Err("auto-merge is not on for a pull request of this session".to_owned()),
            Some(one) if numbers.len() == 1 => Ok(*one),
            Some(_) => Err(format!(
                "say which pull request, such as `auto-merge push {}`. It is on for {}",
                numbers[0],
                numbers.join(", ")
            )),
        }
    }

    /// `number` as it is now, for something that is done in the turn that runs.
    async fn at_hand(self: &Arc<Self>, number: u64) -> Result<(Way, Followed, Pull), String> {
        let (reader, repository) = self.able().await?;
        if self.look().await.is_err() {
            return Err("GitHub can't be asked now. Try again in a minute".to_owned());
        }
        let (followed, pull) = self
            .both(number)
            .ok_or_else(|| format!("#{number} is not known"))?;
        if !pull.is_open() {
            return Err(format!("#{number} is {} already", pull.state.name()));
        }
        if let Some(why) = &followed.paused
            && !self.is_owners_turn()
        {
            return Err(format!(
                "auto-merge is paused for #{number}, and waits for the user: {}",
                quoted(why)
            ));
        }
        Ok((Way { reader, repository }, followed, pull))
    }

    /// Push what the project has on the branch of a pull request.
    pub(crate) async fn push_now(self: &Arc<Self>, number: Option<u64>, now: bool) -> Done {
        let number = self.which(number)?;
        let (way, followed, pull) = self.at_hand(number).await?;
        let own = self.is_woken_for(number);
        if !self.is_owners_turn()
            && let Err(why) = self.has_room(&followed, false)
        {
            self.pause(number, &why);
            return Err(format!(
                "nothing was pushed, because {why}. The user has to look now"
            ));
        }
        let new = self.new_commits(&way, &pull).await?;
        if !now && pull.merges != Some(false) {
            match pull.running() {
                0 => {}
                many => {
                    let (runs, them) = match many {
                        1 => ("1 check still runs".to_owned(), "it is"),
                        many => (format!("{many} checks still run"), "they are"),
                    };
                    let wakes = if own {
                        format!("End your turn, and Servo wakes you when {them} done.")
                    } else {
                        self.wakes_for(number);
                        format!("Servo wakes you when {them} done.")
                    };
                    return Err(format!(
                        "{runs} on #{number}, and a push starts them all again, so nothing was \
                         pushed. {wakes} If the user wants it pushed now, add --now"
                    ));
                }
            }
            let unheard = self.unheard(number);
            if !unheard.is_empty() {
                self.update(|state| {
                    let keys = unheard.iter().map(|cause| cause.key(&pull.head));
                    let keys: Vec<String> = keys.collect();
                    match state.kept.followed.get_mut(&number).filter(|_| own) {
                        Some(one) => one.hand(&unheard, &pull.head),
                        None => state.mentioned.extend(keys),
                    }
                });
                return Err(format!(
                    "nothing was pushed yet, because there is something new that the same push can \
                     cover. If it needs no commit, push again.\n{}",
                    also(&pull, &unheard)
                ));
            }
        }
        match self.push(&way, &followed, &pull, &new, own).await {
            Ok(()) => Ok(format!(
                "Pushed {} to #{number}, up to {}.",
                some(new.commits.len(), "commit", "commits"),
                short(&new.tip)
            )),
            Err(NoPush::Not(why)) => Err(why),
            Err(NoPush::Pause(why)) => {
                self.pause(number, &why);
                Err(format!("{why}. Auto-merge waits for the user now"))
            }
        }
    }

    /// The model is woken for the commits that are there, though they are from the owner's turn.
    fn wakes_for(&self, number: u64) {
        self.state().unpushed.insert(number, true);
    }

    /// The commits of the project that GitHub's branch lacks, if they go on top of it.
    async fn new_commits(&self, way: &Way, pull: &Pull) -> Result<New, String> {
        let number = pull.number;
        let (store, [head, _]) = self.hand_in(way, pull).await.map_err(Wait::says)?;
        let onto = store.tip(&pull.branch).await?;
        let compared = store.compare(&self.ctx, &pull.branch, Some(&onto), &pull.base);
        match compared.await? {
            Compared::New(new) => Ok(new),
            Compared::Apart(_) => Err(format!(
                "GitHub has commits on {} that are missing here, so nothing was pushed. They are \
                 in this repository now: run `git merge {head}` in a checkout of the branch, and \
                 push again. Servo never replaces commits that are on GitHub",
                quoted(&pull.branch)
            )),
            Compared::Gone => Err(format!(
                "this repository has no branch {}",
                quoted(&pull.branch)
            )),
            Compared::Same | Compared::Behind => Err(format!(
                "there is nothing to push: GitHub has every commit of {} for #{number}",
                quoted(&pull.branch)
            )),
        }
    }

    async fn push(
        &self,
        way: &Way,
        followed: &Followed,
        pull: &Pull,
        new: &New,
        own: bool,
    ) -> Result<(), NoPush> {
        let number = pull.number;
        let counts = !self.is_owners_turn();
        let asked = self.may_push(followed, pull, new).await?;
        let store = self.store(way).await?;
        // A merge of the base branch and nothing else leaves a yes as it is.
        let before = store.tip(&pull.branch).await.map_err(NoPush::Not)?;
        let base = store.tip(&pull.base).await.map_err(NoPush::Not)?;
        let clean = store.is_merge_of(&new.tip, &before, &base).await;
        let pushed = store.push(&new.tip, &pull.branch).await;
        pushed.map_err(|why| NoPush::Not(format!("git couldn't push: {why}")))?;
        self.update(|state| {
            state.pushed.insert(number, Instant::now());
            state.due = true;
            if let Some(running) = &mut state.running {
                running.did |= own;
            }
            if let Some(one) = state.kept.followed.get_mut(&number) {
                one.yes = one.yes.take().filter(|_| clean).map(|yes| Yes {
                    head: new.tip.clone(),
                    ..yes
                });
                one.doubts.extend(new.changes_checks().filter(|_| !clean));
                one.pushed(&new.tip, new.commits.clone(), counts);
            }
            if let Some(pull) = state.pulls.get_mut(&number) {
                // What GitHub said was about the commit before.
                pull.head.clone_from(&new.tip);
                pull.checks.clear();
                pull.merges = None;
                pull.in_the_way = pull::InTheWay::Unknown;
            }
        });
        let turn = self.state().turn.clone();
        self.record_push(number, new, turn.as_ref());
        let yes = if asked { ". You said yes" } else { "" };
        let tip = short(&new.tip);
        self.note(&match new.commits.len() {
            1 => format!("Pushed {tip} to #{number}{yes}"),
            many => format!("Pushed {many} commits to #{number}, up to {tip}{yes}"),
        });
        Ok(())
    }

    /// Whether these commits may leave, and whether the owner had to be asked for it. It stays
    /// until they have answered.
    async fn may_push(&self, followed: &Followed, pull: &Pull, new: &New) -> Result<bool, NoPush> {
        let number = pull.number;
        if followed.allowed.contains(&new.tip) {
            return Ok(false);
        }
        let caution = self.caution(&pull.branch, new).await;
        let Some(warning) = caution.map_err(NoPush::Pause)? else {
            return Ok(false);
        };
        let commits: Vec<String> = new
            .commits
            .iter()
            .take(20)
            .map(|(id, says)| format!("{id} {says}"))
            .collect();
        let count = some(new.commits.len(), "commit", "commits");
        let ask = Ask {
            key: String::new(),
            title: format!("Push {count} to #{number}?"),
            text: self.ctx.redact(&commits.join("\n")),
            warning: Some(warning),
            shows: None,
            choices: vec!["Don't push".to_owned(), "Push".to_owned()],
        };
        match self.put(ask).await {
            Answer::Chose(1) => {
                self.update(|state| {
                    if let Some(one) = state.kept.followed.get_mut(&number) {
                        one.allowed.insert(new.tip.clone());
                    }
                });
                Ok(true)
            }
            Answer::Nobody => Err(NoPush::Pause(
                "its new commits need your yes, and nobody was there to give it".to_owned(),
            )),
            _ => Err(NoPush::Pause(
                "you didn't want its new commits pushed".to_owned(),
            )),
        }
    }

    /// Answer the comment `id` with `text`, resolve it, or both.
    pub(crate) async fn answer(
        self: &Arc<Self>,
        id: &str,
        text: Option<&str>,
        resolve: bool,
    ) -> Done {
        let named = self.state().names.get(id).cloned();
        let (number, known) = named.ok_or_else(|| self.no_comment(id))?;
        self.which(Some(number))?;
        let (way, followed, _) = self.at_hand(number).await?;
        let own = self.is_woken_for(number);
        let limited = !self.is_owners_turn();
        if limited && resolve && !followed.settings.resolve {
            return Err(
                "the user turned resolving off for turns that Servo starts. Leave it open: they \
                 see to it"
                    .to_owned(),
            );
        }
        if limited && text.is_some() && !followed.settings.reply {
            return Err(format!(
                "the user turned replies off for turns that Servo starts{}",
                match resolve {
                    true => format!(". `auto-merge resolve {id}` without a text still works"),
                    false => String::new(),
                }
            ));
        }
        let Cause::Comment {
            node,
            what,
            by,
            person,
            last,
            ..
        } = &known
        else {
            return Err(self.no_comment(id));
        };
        if resolve && *what != Said::Thread {
            return Err(format!(
                "{id} is not about a line of code, so GitHub can't resolve it. `auto-merge reply` \
                 answers it"
            ));
        }
        let on_github = way.repository.host == "github.com";
        let talk = pull::talk(&*way.reader, number, on_github).await;
        let talk = talk.map_err(|problem| problem.to_string())?;
        if *what == Said::Thread {
            let open = self.open_comments(&*way.reader, number, &talk).await;
            let open = open.map_err(|problem| problem.to_string())?;
            let now = open.iter().find_map(|cause| match cause {
                Cause::Comment { node: of, last, .. } if of == node => Some(last),
                _ => None,
            });
            match now {
                None => return Err(format!("{id} is not open any more")),
                Some(now) if resolve && now != last => {
                    return Err(format!(
                        "somebody wrote in {id} since you read it, so it stays open. `auto-merge \
                         status` prints it"
                    ));
                }
                Some(_) => {}
            }
        }
        let writer = self.writer().await?;
        let refused =
            |refusal: crate::write::Refusal| format!("GitHub refused it: {}", refusal.says);
        if let Some(text) = text {
            let text = harmless(&self.ctx.redact(text));
            let text = format!("{text}\n\n{SIGNED}");
            let said = match what {
                Said::Thread => writer.reply(node, &text).await,
                Said::Review | Said::Conversation => writer.comment(number, &text).await,
            };
            said.map_err(refused)?;
        }
        let resolved = match resolve {
            true => Some(writer.resolve(node).await.map_err(refused)),
            false => None,
        };
        let done = matches!(resolved, Some(Ok(())));
        if text.is_some() || done {
            let says = match (text.is_some(), done) {
                (true, true) => "Replied and resolved",
                (true, false) => "Replied",
                _ => "Resolved",
            };
            self.update(|state| {
                if let Some(running) = &mut state.running {
                    running.did |= own;
                }
                let owner = state.place.as_ref().map(|place| place.owner.clone());
                state.posted.push(Posted {
                    number,
                    by: Some(by.clone()).filter(|by| Some(by) != owner.as_ref()),
                    replied: text.is_some(),
                    resolved: done,
                });
                if let (true, Some(pull)) = (done, state.pulls.get_mut(&number)) {
                    pull.threads = pull.threads.saturating_sub(1);
                }
                if done && let Some(open) = state.open.get_mut(&number) {
                    open.retain(|cause| cause.key("") != known.key(""));
                }
                let Some(one) = state.kept.followed.get_mut(&number) else {
                    return;
                };
                one.told_model.insert(known.key(""));
                if *what != Said::Thread {
                    one.seen.insert(node.clone());
                }
                if done && *person {
                    one.settled.insert(by.clone());
                }
                if let Some(fix) = one.fixes.last_mut() {
                    fix.answers.insert(id.to_owned(), says.to_owned());
                }
            });
            self.ctx.record(
                "auto_merge.comment",
                json!({
                    "number": number, "id": id, "node": node, "what": what,
                    "replied": text.is_some(), "resolved": done,
                }),
            );
        }
        match (text.is_some(), resolved) {
            (true, Some(Err(why))) => Err(format!("replied to {id}, but it stays open. {why}")),
            (_, Some(Err(why))) => Err(why),
            (true, Some(Ok(()))) => Ok(format!("Replied to {id} and resolved it.")),
            (_, Some(Ok(()))) => Ok(format!("Resolved {id}.")),
            (_, None) => Ok(format!("Replied to {id}.")),
        }
    }

    fn no_comment(&self, id: &str) -> String {
        let state = self.state();
        let known: Vec<&str> = state.names.keys().map(String::as_str).collect();
        match known.as_slice() {
            [] => "there is no comment with a name yet. `auto-merge status` lists them".to_owned(),
            known => format!(
                "there is no comment {}. There are {}",
                quoted(id),
                known.join(", ")
            ),
        }
    }

    /// Tell the owner what was posted since the last time, in a line for each pull request.
    pub(crate) fn say_posted(&self) {
        let posted = std::mem::take(&mut self.state().posted);
        let mut numbers: Vec<u64> = posted.iter().map(|one| one.number).collect();
        numbers.dedup();
        for number in numbers {
            let of: Vec<&Posted> = posted.iter().filter(|one| one.number == number).collect();
            self.note(&format!("{} on #{number}", says(&of)));
        }
    }

    /// Have a failed check run again that the model takes for a flaky one.
    pub(crate) async fn rerun(self: &Arc<Self>, name: &str) -> Done {
        if self.state().turn.is_none() {
            return Err("this works only while a turn of yours runs".to_owned());
        }
        if self.look().await.is_err() {
            return Err("GitHub can't be asked now. Try again in a minute".to_owned());
        }
        let failed: Vec<(u64, String)> = {
            let state = self.state();
            let on = |pull: &&Pull| state.kept.followed.contains_key(&pull.number);
            let pulls = state.pulls.values().filter(on);
            pulls
                .flat_map(|pull| {
                    let checks = in_the_way(pull).into_iter();
                    checks.filter_map(|cause| match cause {
                        Cause::Check { name, .. } => Some((pull.number, name)),
                        _ => None,
                    })
                })
                .collect()
        };
        let Some((number, _)) = failed.iter().find(|(_, failed)| failed == name) else {
            let names: Vec<String> = failed.iter().map(|(_, name)| quoted(name)).collect();
            return Err(match names.as_slice() {
                [] => "no check has failed".to_owned(),
                names => format!(
                    "no check called {} has failed. Failed: {}",
                    quoted(name),
                    names.join(", ")
                ),
            });
        };
        let number = *number;
        let (_, followed, pull) = self.at_hand(number).await?;
        let job = pull
            .failed()
            .find(|check| check.name == name)
            .and_then(|check| check.job);
        let job = job.ok_or_else(|| {
            format!(
                "{} is not a job of GitHub Actions, so it can't be run again from here",
                quoted(name)
            )
        })?;
        let once = format!("{}:{name}", pull.head);
        if followed.reran.contains(&once) {
            return Err(format!(
                "{} was run again already on this commit, and failed again. So it is not flaky \
                 enough to ignore: fix the cause, or tell the user",
                quoted(name)
            ));
        }
        let writer = self.writer().await?;
        let asked = writer.rerun(job).await;
        // GitHub runs one again only when the rest of its workflow is done.
        let waits = matches!(&asked, Err(refusal) if refusal.status == Some(403) && pull.runs());
        if let (false, Err(refusal)) = (waits, &asked) {
            return Err(format!("GitHub refused it: {}", refusal.says));
        }
        self.update(|state| {
            if let Some(one) = state.kept.followed.get_mut(&number) {
                one.reran.insert(once);
                if waits {
                    one.to_rerun.insert(name.to_owned(), job);
                }
                // It says nothing about a fix.
                if let Some(tried) = one.tried.get_mut(name) {
                    *tried = tried.saturating_sub(1);
                }
            }
            if let Some(running) = &mut state.running {
                running.did = true;
            }
        });
        self.ctx.record(
            "auto_merge.rerun",
            json!({ "number": number, "commit": pull.head, "check": name }),
        );
        if waits {
            return Ok(format!(
                "{} runs again once the other checks of #{number} are done. A push before that \
                 takes its place.",
                quoted(name)
            ));
        }
        self.runs_again(number, name);
        Ok(format!(
            "{} runs again on #{number}. Servo wakes you if it fails.",
            quoted(name)
        ))
    }
}

/// `Replied to @sam and resolved 2 comments`, for what was posted on one pull request.
fn says(posted: &[&Posted]) -> String {
    let mut by: Vec<&str> = posted
        .iter()
        .filter(|one| one.replied)
        .filter_map(|one| one.by.as_deref())
        .collect();
    by.sort_unstable();
    by.dedup();
    let replied = posted.iter().filter(|one| one.replied).count();
    let resolved = posted.iter().filter(|one| one.resolved).count();
    let to = match by.as_slice() {
        [] => String::new(),
        by => format!(" to @{}", by.join(", @")),
    };
    let comments = |count| match count {
        1 => "a comment".to_owned(),
        count => format!("{count} comments"),
    };
    match (replied, resolved) {
        (0, resolved) => format!("Resolved {}", comments(resolved)),
        (replied, 0) if to.is_empty() => format!("Replied to {}", comments(replied)),
        (_, 0) => format!("Replied{to}"),
        (_, resolved) => format!("Replied{to} and resolved {}", comments(resolved)),
    }
}

#[cfg(test)]
mod tests;
