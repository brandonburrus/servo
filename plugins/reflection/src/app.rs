//! What reflection learned, for the page of an app, and what the owner decides there. It has no
//! session: the app asks about a project by its folder.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::rpc::{
    DecideSuggestion, LearnedChange, LearnedMemory, ReflectionReport, ReflectionSettings,
    SessionRead, Suggested, SuggestionDecided, SuggestionDecision, SuggestionDetail,
    SuggestionEdit, SuggestionEvidence, SuggestionKind, SuggestionMade, SuggestionPlace,
    SuggestionPlaces, SuggestionPull, SuggestionState,
};
use servo_agent_plugin_sdk::{
    Memories, NewSession, PastSession, PluginConfig, Result, SessionId, display_safe,
};
use sha2::{Digest as _, Sha256};

use crate::accept::CHANGED;
use crate::branch::{Made, Opened};
use crate::config::ProjectConfig;
use crate::kept::{Did, Kept, Pass, Shown};
use crate::page::{self, FIRST_RULE, HOOK_MAY_CHANGE, HOOK_RUNS, LINE_STAYS, Stands};
use crate::pass::{Hub, Reflection};
use crate::review::About;
use crate::settings::Settings;
use crate::suggest::{self, Does, Draft, Maker, State, Suggestion};
use crate::{by_hand, helpers, jobs, outside};

pub use crate::page::Redact;

/// The most accepted suggestions that are told of, the latest.
const ACCEPTED: usize = 30;
/// The most changes to memories, and the most sessions, the latest.
const LATEST: usize = 30;

const GONE: &str = "The suggestion is not there any more";
const THERE: &str = "The project has it already";

type Said<T> = std::result::Result<T, String>;

/// How the owner set reflection up, and what it cost today over all projects.
///
/// # Errors
///
/// When the settings are wrong.
pub fn standing(config: &PluginConfig) -> Result<(ReflectionSettings, u64)> {
    let settings = Settings::read(config)?;
    let home = config.host().servo_home();
    let spent = home.and_then(|home| Kept::new(home).spent().ok());
    Ok((shown(&settings), spent.unwrap_or_default()))
}

fn shown(settings: &Settings) -> ReflectionSettings {
    ReflectionSettings::new(
        settings.auto,
        settings.every.as_secs() / 60,
        settings.idle.as_secs() / (60 * 60),
        settings.day_micros,
    )
    .with_model(settings.model.clone())
}

/// What reflection made of the sessions of one project.
pub struct Desk {
    reflection: Arc<Reflection>,
    /// The folder that the app asked about.
    cwd: PathBuf,
    config: Arc<dyn ProjectConfig>,
    redact: Arc<Redact>,
}

impl std::fmt::Debug for Desk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut shown = f.debug_struct("Desk");
        shown.field("cwd", &self.cwd).finish_non_exhaustive()
    }
}

/// A suggestion, and the pass that made it while its session is there.
struct Found {
    suggestion: Suggestion,
    from: Option<(SessionId, String, Shown)>,
}

impl Desk {
    /// The one for the project of `config`, where the project was asked about as `cwd`. `None`
    /// outside of a project, and for one that the owner does not trust. The services on the
    /// host of `config` have to be there.
    ///
    /// # Errors
    ///
    /// When the settings are wrong.
    pub fn open(
        config: &PluginConfig,
        cwd: &Path,
        project: Arc<dyn ProjectConfig>,
        redact: Arc<Redact>,
    ) -> Result<Option<Self>> {
        let settings = Settings::read(config)?;
        let host = config.host();
        let Some(home) = host.servo_home().filter(|_| !host.project_refused()) else {
            return Ok(None);
        };
        let reflection = crate::of_project(host, home, settings, Arc::new(Hub::default()));
        Ok(reflection.map(|reflection| Self {
            reflection: Arc::new(reflection),
            cwd: cwd.to_path_buf(),
            config: project,
            redact,
        }))
    }

    fn maker(&self) -> Maker {
        Maker {
            root: self.reflection.root.clone(),
            project: self.reflection.project(),
            config: Some(Arc::clone(&self.config)),
            servers: self.reflection.servers.get(),
        }
    }

    fn passes(&self, sessions: &[PastSession]) -> Vec<(SessionId, Pass)> {
        let mut read = Vec::new();
        for session in sessions {
            let about = self.reflection.kept.about(&session.id);
            let passes = about.unwrap_or_default().passes.into_iter();
            read.extend(passes.map(|pass| (session.id.clone(), pass)));
        }
        read.sort_by_key(|(_, pass)| std::cmp::Reverse(pass.at));
        read
    }

    /// What there is of the project, whose sessions are `sessions`.
    pub async fn report(&self, sessions: &[PastSession]) -> ReflectionReport {
        let (own, all) = (Arc::clone(&self.reflection), sessions.to_vec());
        let desk = self.same();
        let read = tokio::task::spawn_blocking(move || (own.suggestions(), desk.passes(&all)));
        let (there, passes) = read.await.unwrap_or_default();
        let (mut waits, decided): (Vec<_>, Vec<_>) =
            there.into_iter().partition(|one| one.state == State::Waits);
        waits.sort_by_key(|one| (one.rank, one.at));
        let (maker, mut shown, mut later) = (self.maker(), Vec::new(), 0);
        for suggestion in waits {
            if shown.len() == suggest::MOST {
                later += 1;
                continue;
            }
            // Somebody did it already, or it holds on this branch.
            if maker.draft(&suggestion.does).await != Draft::There {
                shown.push(suggestion);
            }
        }
        let mut accepted: Vec<Suggestion> = decided.into_iter().collect();
        accepted.retain(|one| one.state == State::Accepted);
        accepted.sort_by_key(|one| std::cmp::Reverse(one.decided));
        accepted.truncate(ACCEPTED);
        shown.extend(accepted);
        let suggestions = shown.into_iter().map(|suggestion| {
            let found = found(suggestion, &passes);
            self.suggested(&found, &passes)
        });
        let suggestions = suggestions.collect();
        let memories = match self.reflection.memories.get() {
            Some(store) => store.read().await.unwrap_or_default(),
            None => Memories::default(),
        };
        let spent = self.reflection.kept.spent().unwrap_or_default();
        let mut report = ReflectionReport::new(self::shown(&self.reflection.settings), spent)
            .with_suggestions(suggestions)
            .with_later(later)
            .with_memories(self.learned(&passes, &memories))
            .with_read(self.sessions(passes));
        for text in report.texts_mut() {
            *text = (self.redact)(text);
        }
        report
    }

    fn same(&self) -> Self {
        Self {
            reflection: Arc::clone(&self.reflection),
            cwd: self.cwd.clone(),
            config: Arc::clone(&self.config),
            redact: Arc::clone(&self.redact),
        }
    }

    /// The changes to memories that still stand.
    fn learned(&self, passes: &[(SessionId, Pass)], memories: &Memories) -> Vec<LearnedMemory> {
        // What a later pass made of a memory is what counts.
        let (mut told, mut all) = (Vec::new(), Vec::new());
        for (session, pass) in passes {
            for outcome in &pass.outcomes {
                let is_new = !told.contains(&&outcome.name);
                if !is_new || page::stands(outcome, memories) != Stands::Is {
                    continue;
                }
                told.push(&outcome.name);
                let did = match (outcome.removed, &outcome.was) {
                    (true, _) => LearnedChange::Removed,
                    (false, Some(_)) => LearnedChange::Corrected,
                    (false, None) => LearnedChange::Added,
                };
                let (name, about) = (&outcome.name, &outcome.about);
                let (cwd, session) = (&self.cwd, session.clone());
                all.push(LearnedMemory::new(cwd, name, about, did, session, pass.at));
            }
        }
        all.truncate(LATEST);
        all
    }

    /// Each session that was read, for the last time.
    fn sessions(&self, passes: Vec<(SessionId, Pass)>) -> Vec<SessionRead> {
        let mut all: Vec<SessionRead> = Vec::new();
        for (session, pass) in passes {
            if all.len() == LATEST {
                break;
            }
            if all.iter().any(|one| one.session == session) {
                continue;
            }
            let kept = pass.outcomes.iter().filter(|one| one.did != Did::Theirs);
            all.push(
                SessionRead::new(session, &self.cwd, pass.at)
                    .with_suggestions(pass.offered.len() as u64)
                    .with_memories(kept.count() as u64)
                    .with_cost_micros(pass.cost_micros),
            );
        }
        all
    }

    fn suggested(&self, found: &Found, passes: &[(SessionId, Pass)]) -> Suggested {
        let one = &found.suggestion;
        let (kind, changes, about, place) = described(&one.does);
        let state = match one.state {
            State::Waits => SuggestionState::Waits,
            State::Accepted => SuggestionState::Accepted,
            State::Declined => SuggestionState::Declined,
        };
        let since = one.decided.unwrap_or(i64::MAX);
        let mut read: Vec<&SessionId> = Vec::new();
        for (session, pass) in passes {
            if pass.at > since && !read.contains(&session) {
                read.push(session);
            }
        }
        let shown = found.from.as_ref().map(|(_, _, shown)| shown);
        let said = shown.and_then(|shown| typed(shown).first().cloned());
        let by_hand = matches!(shown, Some(Shown::Directed { .. } | Shown::Asked { .. }));
        Suggested::new(&one.id, &self.cwd, kind, one.says(), state, one.at)
            .with_changes(changes)
            .with_about(about)
            .with_place(place)
            .with_decided_at(one.decided)
            .with_repeated_at(one.repeated.as_ref().map(|repeated| repeated.on))
            .with_read_since(read.len() as u64)
            .with_said(said)
            .with_by_hand(by_hand)
            .with_session(found.from.as_ref().map(|(session, ..)| session.clone()))
            .with_made((one.state == State::Accepted).then(|| went(one)).flatten())
    }

    fn find(&self, id: &str) -> Said<Suggestion> {
        let mut there = self.reflection.suggestions().into_iter();
        there.find(|one| one.id == id).ok_or(GONE.to_owned())
    }

    /// The suggestion `id` whole, with what it would change now.
    ///
    /// # Errors
    ///
    /// It is not there.
    pub async fn read(&self, id: &str, sessions: &[PastSession]) -> Said<SuggestionDetail> {
        let (desk, id, sessions) = (self.same(), id.to_owned(), sessions.to_vec());
        let read = move || Ok::<_, String>((desk.find(&id)?, desk.passes(&sessions)));
        let read = tokio::task::spawn_blocking(read).await;
        let (suggestion, passes) = read.map_err(|error| error.to_string())??;
        let found = found(suggestion, &passes);
        let draft = self.maker().draft(&found.suggestion.does).await;
        let places = self.places(&found.suggestion).await;
        let (desk, listed) = (self.same(), self.suggested(&found, &passes));
        let whole = move || desk.whole(&found, listed, &draft, places);
        let mut detail = tokio::task::spawn_blocking(whole)
            .await
            .map_err(|error| error.to_string())?;
        for text in detail.texts_mut() {
            *text = (self.redact)(text);
        }
        Ok(detail)
    }

    /// Where a suggestion that waits can go. `None` when there is only one place.
    async fn places(&self, suggestion: &Suggestion) -> Option<SuggestionPlaces> {
        if suggestion.state != State::Waits {
            return None;
        }
        let (own, does) = (Arc::clone(&self.reflection), suggestion.does.clone());
        let look = move || {
            let places = SuggestionPlaces::new(own.new_branch(&does)?)
                .with_last(own.last_branch())
                .with_open(own.repository().and_then(|repository| repository.open()));
            Some(places)
        };
        let places = tokio::task::spawn_blocking(look).await.ok().flatten()?;
        let can_pull = match self.reflection.github.get() {
            Some(github) => github.repository().await.is_some(),
            None => false,
        };
        Some(places.with_can_pull(can_pull))
    }

    fn whole(
        &self,
        found: &Found,
        listed: Suggested,
        draft: &Draft,
        places: Option<SuggestionPlaces>,
    ) -> SuggestionDetail {
        let one = &found.suggestion;
        let waits = one.state == State::Waits;
        let edits = draft.edits().into_iter().map(|edit| {
            let root = self.reflection.root.as_deref();
            let inside = root.and_then(|root| edit.file.strip_prefix(root).ok());
            let path = inside.unwrap_or(&edit.file).to_string_lossy().into_owned();
            let diff = suggest::diff(&edit);
            SuggestionEdit::new(display_safe(&path), edit.old.is_none(), diff)
        });
        let edits = edits.collect();
        let words = one.does.words();
        // Words that hide a secret would be written back without it.
        let is_whole = (self.redact)(words) == words;
        let (mut plan, mut limits) = (Vec::new(), None);
        if let Does::Workflow(flow) = &one.does {
            limits = Some(flow.limits.clone());
            let checked = self.reflection.workflows.get();
            let checked = checked.and_then(|sources| sources.check(&flow.text).ok());
            plan = checked.map(|draft| draft.plan).unwrap_or_default();
        }
        let cannot = match draft {
            Draft::Not(why) => Some(why.clone()),
            Draft::There => Some(THERE.to_owned()),
            _ => None,
        };
        SuggestionDetail::new(listed, seen(&one.does, draft))
            .with_edits(edits)
            .with_cannot(cannot.filter(|_| waits))
            .with_text((waits && is_whole).then(|| words.to_owned()))
            .with_plan(plan)
            .with_limits(limits)
            .with_notes(notes(found, draft))
            .with_evidence(evidence(found))
            .with_model(found.from.as_ref().map(|(_, model, _)| model.clone()))
            .with_places(places)
    }

    /// Do what the owner decided about a suggestion. What is outside the project is corrected
    /// by a session that `start` starts on the task that it is given.
    ///
    /// # Errors
    ///
    /// Nothing was changed, for the reason that it gives.
    pub async fn decide<Started>(
        &self,
        asked: &DecideSuggestion,
        start: impl FnOnce(NewSession, String) -> Started,
    ) -> Said<SuggestionDecided>
    where
        Started: Future<Output = Result<SessionId>>,
    {
        let suggestion = self.find(&asked.id)?;
        let (own, waits) = (&self.reflection, suggestion.state == State::Waits);
        let maker = self.maker();
        match &asked.decision {
            SuggestionDecision::Accept { to } if waits => {
                let draft = maker.draft(&suggestion.does).await;
                self.as_seen(asked, &suggestion.does, &draft)?;
                match &draft {
                    Draft::Not(why) => return Err(why.clone()),
                    Draft::There => return Err(THERE.to_owned()),
                    _ => {}
                }
                if let Does::Correct(fix) = &suggestion.does {
                    let mut new = NewSession::default()
                        .without_worktree()
                        .with_purpose(outside::PURPOSE)
                        .with_only_command(&fix.command);
                    new.cwd = Some(self.cwd.clone());
                    let started = start(new, outside::task(fix)).await;
                    started.map_err(|error| error.to_string())?;
                    own.note(&suggestion, State::Accepted, None).await?;
                    return Ok(SuggestionDecided::default());
                }
                let to = match own.look_for_repository()? {
                    Some(_) => *to,
                    None => SuggestionPlace::OpenFiles,
                };
                own.accept(&maker, &suggestion, &draft, to).await?;
                Ok(SuggestionDecided::new(went(&self.find(&asked.id)?)))
            }
            SuggestionDecision::Decline if waits => {
                own.note(&suggestion, State::Declined, None).await?;
                Ok(SuggestionDecided::default())
            }
            SuggestionDecision::TakeBack => {
                own.take_back(&maker, &suggestion).await?;
                Ok(SuggestionDecided::default())
            }
            SuggestionDecision::Edit { text } if waits => {
                let draft = maker.draft(&suggestion.does).await;
                self.as_seen(asked, &suggestion.does, &draft)?;
                self.edit(&suggestion, text).await?;
                Ok(SuggestionDecided::default())
            }
            _ => Err(CHANGED.to_owned()),
        }
    }

    /// Refuse when the owner had something else in front of them.
    fn as_seen(&self, asked: &DecideSuggestion, does: &Does, draft: &Draft) -> Said<()> {
        match asked.seen.as_ref() == Some(&seen(does, draft)) {
            true => Ok(()),
            false => Err(CHANGED.to_owned()),
        }
    }

    async fn edit(&self, suggestion: &Suggestion, text: &str) -> Said<()> {
        let (own, was, text) = (
            Arc::clone(&self.reflection),
            suggestion.does.clone(),
            text.to_owned(),
        );
        let does = tokio::task::spawn_blocking(move || rewritten(&own, &was, &text));
        let does = does.await.map_err(|error| error.to_string())??;
        let Some(does) = does else {
            return Ok(());
        };
        let project = &self.reflection.project;
        let kept = self.reflection.kept.change_suggestions(project, |there| {
            let as_it_was = |one: &&mut Suggestion| {
                one.id == suggestion.id && one.does == suggestion.does && one.state == State::Waits
            };
            let Some(one) = there.iter_mut().find(as_it_was) else {
                return false;
            };
            // The words are the owner's now.
            (one.does, one.before) = (does, None);
            true
        });
        match kept.await {
            Ok(true) => Ok(()),
            Ok(false) => Err(CHANGED.to_owned()),
            Err(error) => Err(format!("What you wrote could not be kept: {error}")),
        }
    }

    /// Push `branch` and open a pull request for what was accepted there.
    ///
    /// # Errors
    ///
    /// There is none, for the reason that it gives.
    pub async fn pull(&self, branch: &str) -> Said<SuggestionPull> {
        let opened = self.reflection.pull(branch, &*self.redact).await?;
        Ok(pulled(&opened))
    }

    /// Have `session` talk the suggestion `id` over.
    ///
    /// # Errors
    ///
    /// The session does not know which one is meant.
    pub fn review(&self, id: &str, session: &SessionId) -> Said<()> {
        let suggestion = self.find(id)?;
        let about = About {
            suggestion: suggestion.id,
            told: false,
        };
        let noted = self.reflection.kept.set_review(session, &about);
        noted.map_err(|error| format!("Servo does not know which suggestion you mean: {error}"))
    }
}

/// `was` with the `text` that the owner wrote for it. `None` when nothing changed.
fn rewritten(own: &Reflection, was: &Does, text: &str) -> Said<Option<Does>> {
    let whole = format!("{}\n", text.trim());
    if text.trim().is_empty() {
        return Err("It has to say something. Decline it if you do not want it".to_owned());
    }
    if whole == was.words() {
        return Ok(None);
    }
    let kept = |name: &str, is: &str| match name == is {
        true => Ok(()),
        false => Err(format!("The name has to stay {name}")),
    };
    Ok(Some(match was {
        Does::Workflow(flow) => {
            let sources = own.workflows.get().ok_or("The workflows plugin is off")?;
            let new = by_hand::checked(&*sources, &whole, flow.old.clone())?;
            flow.old
                .iter()
                .try_for_each(|_| kept(&flow.name, &new.name))?;
            Does::Workflow(new)
        }
        Does::Agent(helper) => {
            let sources = own.agents.get().ok_or("The agents plugin is off")?;
            let file = match helper.old {
                Some(_) => helper.file.clone(),
                None => {
                    let name = sources.check(&whole)?.name;
                    helper.file.with_file_name(format!("{name}.md"))
                }
            };
            let old = helper.old.clone();
            let new = helpers::checked(&*sources, Path::new(""), &file, &whole, old)?;
            helper
                .old
                .iter()
                .try_for_each(|_| kept(&helper.name, &new.name))?;
            Does::Agent(new)
        }
        Does::Skill(skill) => {
            let sources = own.skills.get().ok_or("The skills plugin is off")?;
            let file = match skill.old {
                Some(_) => skill.file.clone(),
                None => jobs::file_for(&skill.file, &sources.check(&whole)?.name),
            };
            let old = skill.old.clone();
            let new = jobs::checked(&*sources, Path::new(""), &file, &whole, old)?;
            skill
                .old
                .iter()
                .try_for_each(|_| kept(&skill.name, &new.name))?;
            Does::Skill(new)
        }
        _ => return Ok(was.reworded(text)),
    }))
}

fn found(suggestion: Suggestion, passes: &[(SessionId, Pass)]) -> Found {
    let from = passes.iter().find_map(|(session, pass)| {
        let one = pass.offered.iter().find(|one| one.id == suggestion.id)?;
        Some((session.clone(), pass.model.clone(), one.from.clone()))
    });
    Found { suggestion, from }
}

/// What tells what a suggestion does and would write from anything else.
fn seen(does: &Does, draft: &Draft) -> String {
    let edits = draft.edits();
    let all = serde_json::to_vec(&(does, &edits)).unwrap_or_default();
    let digest = Sha256::digest(&all);
    digest.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

fn pulled(opened: &Opened) -> SuggestionPull {
    SuggestionPull::new(opened.number, &opened.url)
}

fn went(one: &Suggestion) -> Option<SuggestionMade> {
    let can_undo = one.can_undo();
    Some(match one.made.as_ref()? {
        Made::Branch { name, pull, .. } => {
            SuggestionMade::new(Some(name.clone()), pull.as_ref().map(pulled), can_undo)
        }
        Made::Files { .. } => SuggestionMade::new(None, None, can_undo),
    })
}

/// The kind of a suggestion, whether it changes what is there, what it does, and its place.
fn described(does: &Does) -> (SuggestionKind, bool, Option<String>, Option<String>) {
    let text = |path: &Path| Some(path.to_string_lossy().into_owned());
    match does {
        Does::Line { instead_of, .. } => {
            let place = instead_of.as_ref().map(|from| from.path.clone());
            let changes = instead_of.is_some();
            (SuggestionKind::Instructions, changes, None, place)
        }
        Does::Remove { from, .. } => {
            let place = Some(from.path.clone());
            (SuggestionKind::OldInstructions, true, None, place)
        }
        Does::Rule { .. } => (SuggestionKind::Permission, false, None, None),
        Does::Hook { .. } => (SuggestionKind::Hook, false, None, None),
        Does::Workflow(flow) => {
            let (about, file) = (Some(flow.about.clone()), by_hand::file_of(&flow.name));
            (
                SuggestionKind::Workflow,
                flow.old.is_some(),
                about,
                Some(file),
            )
        }
        Does::Agent(one) => {
            let about = Some(one.about.clone());
            (
                SuggestionKind::Agent,
                one.old.is_some(),
                about,
                text(&one.file),
            )
        }
        Does::Skill(one) => {
            let about = Some(one.about.clone());
            (
                SuggestionKind::Skill,
                one.old.is_some(),
                about,
                text(&one.file),
            )
        }
        Does::Correct(fix) => {
            let server = fix.command.strip_prefix("mcp-").unwrap_or(&fix.command);
            let (about, place) = (Some(fix.right.clone()), Some(server.to_owned()));
            (SuggestionKind::Outside, true, about, place)
        }
    }
}

/// What the owner typed, as far as `shown` has it.
fn typed(shown: &Shown) -> &[String] {
    match shown {
        Shown::Said(said)
        | Shown::Directed { said, .. }
        | Shown::Again { said, .. }
        | Shown::Agreed { said, .. }
        | Shown::Asked { said, .. } => said,
        Shown::Ran { .. } | Shown::Reply(_) | Shown::Job { .. } => &[],
    }
}

/// What there is to know before it is accepted.
fn notes(found: &Found, draft: &Draft) -> Vec<String> {
    let one = &found.suggestion;
    let mut notes = Vec::new();
    if one.state == State::Waits {
        if matches!(draft, Draft::Config(rule) if rule.is_first) {
            notes.push(FIRST_RULE);
        }
        if let Does::Hook { .. } = &one.does {
            notes.extend([HOOK_RUNS, HOOK_MAY_CHANGE]);
        }
        if let Does::Hook { from: Some(_), .. } = &one.does {
            notes.push(LINE_STAYS);
        }
        if let Does::Agent(helper) = &one.does {
            notes.push(match helper.read_only {
                true => "This agent changes no files.",
                false => "This agent can change files, as your permissions allow.",
            });
        }
        if matches!(found.from, Some((_, _, Shown::Reply(_)))) {
            notes.push("Only the model said this. You did not.");
        }
    }
    notes.into_iter().map(str::to_owned).collect()
}

/// What speaks for a suggestion, the most telling first.
fn evidence(found: &Found) -> Vec<SuggestionEvidence> {
    let (one, mut all) = (&found.suggestion, Vec::new());
    let part = SuggestionEvidence::new;
    if let Some((why, other)) = one.does.why() {
        let quotes = other.map(str::to_owned).into_iter().collect();
        all.push(part("Why").with_note(Some(why)).with_quotes(quotes));
    }
    let days = |what: &str, days: &[i64]| {
        let mut named: Vec<String> = days.iter().map(|at| page::day(*at)).collect();
        named.dedup();
        Some(format!("{what}, on {}", named.join(" and ")))
    };
    match found.from.as_ref().map(|(_, _, shown)| shown) {
        Some(Shown::Said(said)) => all.push(part("What you said").with_quotes(said.clone())),
        Some(Shown::Directed {
            what,
            days: on,
            said,
            ..
        }) => all.push(
            part("What you did by hand")
                .with_note(days(what, on))
                .with_quotes(said.clone())
                .with_at(on.last().copied()),
        ),
        Some(Shown::Asked {
            what,
            days: on,
            said,
        }) => all.push(
            part("What you asked for by hand")
                .with_note(days(what, on))
                .with_quotes(said.clone())
                .with_at(on.last().copied()),
        ),
        Some(Shown::Job {
            what,
            days: on,
            commands,
        }) => all.push(
            part("What the model did more than once")
                .with_note(days(what, on))
                .with_commands(commands.clone())
                .with_at(on.last().copied()),
        ),
        Some(Shown::Ran { failed, passed }) => {
            all.push(part("What failed").with_commands(vec![failed.clone()]));
            all.push(part("What worked").with_commands(vec![passed.clone()]));
        }
        Some(Shown::Again {
            rule,
            file,
            since,
            on,
            ran,
            said,
        }) => {
            let place = match (file, since) {
                (Some(file), Some(since)) => {
                    format!("{file} has said this since {}", page::day(*since))
                }
                _ => "A memory says this".to_owned(),
            };
            let why = format!(
                "{place}, and you had to say it again. A question stops it where a line did not."
            );
            all.push(
                part("Why")
                    .with_note(Some(why))
                    .with_quotes(vec![rule.clone()]),
            );
            all.push(part("What ran").with_commands(vec![ran.clone()]));
            let said = part("What you said").with_quotes(said.clone());
            all.push(said.with_at(Some(*on)));
        }
        Some(Shown::Agreed { asked, said }) => {
            all.push(part("What the model asked").with_quotes(vec![asked.clone()]));
            all.push(part("What you said").with_quotes(said.clone()));
        }
        Some(Shown::Reply(reply)) => {
            all.push(part("What the model said").with_quotes(vec![reply.clone()]));
        }
        None if one.session.is_empty() => {}
        None => {
            let gone = "The session that it came from was deleted.".to_owned();
            all.push(part("Why").with_note(Some(gone)));
        }
    }
    if let Some(before) = &one.before {
        let was = suggest::said_before(before);
        all.push(part("What it said before a review").with_note(Some(was)));
    }
    if let Some(repeated) = &one.repeated {
        let again = part("You said it again").with_quotes(repeated.said.clone());
        all.push(again.with_at(Some(repeated.on)));
    }
    if let Some(note) = &one.note {
        all.push(part("Noted in a review").with_note(Some(note.clone())));
    }
    all
}

#[cfg(test)]
mod tests;
