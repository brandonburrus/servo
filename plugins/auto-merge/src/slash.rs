//! The `/auto-merge` slash command.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::protocol::{AutoMergeFacts, CommandFacts, CommandNews, WhoMerges};
use servo_agent_sdk::{
    CommandActivity, CommandDoc, Completion, ConfigAdmin, FrontendServices, GitHubNeed,
    GitHubReader, GitHubRepository, NoticeKind, Page, PageAnswer, PickItem, Result, SessionHandle,
    SlashCommand,
};

use crate::form::{self, For};
use crate::pages;
use crate::pull::Pull;
use crate::settings::{ID, Merge, Settings};
use crate::track::{Around, Hub, Track};
use crate::words::{self, Asked};
use crate::work::Way;

const SUMMARY: &str =
    "Have the model take this session's pull requests to a merge, and ask you before it.";
const USAGE: &str =
    "[PR#...] [conflicts] [ci] [comments] [resolve] [reply] [all] [merge=none|ask|auto]";
const DETAILS: &str = "Servo watches the pull request on GitHub and wakes the model for what is new. The model \
     fixes it, pushes, and answers comments. Servo merges once everything is ready: never, after \
     asking you, or by itself. If there is no pull request yet, the model opens one.\n\n\
     - `/auto-merge` starts with your defaults, which you choose the first time\n\
     - `/auto-merge 312` is about that pull request\n\
     - `/auto-merge ci` wakes it only for failed checks, and doesn't merge\n\
     - `/auto-merge all merge=auto` wakes it for everything and merges without asking";

pub(crate) struct AutoMergeSlash {
    pub(crate) hub: Arc<Hub>,
    pub(crate) around: Around,
}

/// Why the command did nothing, for the owner.
type Said<T> = std::result::Result<T, String>;

#[async_trait]
impl SlashCommand for AutoMergeSlash {
    fn name(&self) -> &str {
        "auto-merge"
    }

    fn summary(&self) -> &str {
        SUMMARY
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Checking pull requests")
            .with_form("stop", "Turning off auto-merge")
            .with_form("configure", "Opening auto-merge settings")
    }

    fn opens(&self) -> bool {
        true
    }

    fn usage(&self) -> &str {
        USAGE
    }

    fn details(&self) -> &str {
        DETAILS
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("status", "Show your pull requests and how they stand")
                .with_usage("[PR#]")
                .with_details(
                    "Lists this session's pull requests with what each waits for. With a number, \
                     or with only one, it shows what is in the way of the merge, the pushes so \
                     far, and the settings, which you can change there.",
                ),
            CommandDoc::new("stop", "Turn it off")
                .with_usage("[PR#...]")
                .with_details(
                    "Turns auto-merge off for the pull requests you name, or for all. A turn \
                     that Servo started for it is interrupted. Commits that were pushed stay.",
                ),
            CommandDoc::new("configure", "Change your defaults").with_details(
                "Opens the settings that a pull request starts with. Those that auto-merge is on \
                 for already keep theirs.",
            ),
        ]
    }

    async fn completions(
        &self,
        args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        let pulls: Vec<Pull> = self.hub.known().map_or_else(Vec::new, |track| {
            let state = track.state();
            crate::adornment::in_order(&state)
                .into_iter()
                .cloned()
                .collect()
        });
        let shows_all = args.trim_start().starts_with("status");
        let named: Vec<(u64, String)> = pulls
            .iter()
            .filter(|pull| shows_all || pull.is_open())
            .map(|pull| (pull.number, pull.title.clone()))
            .collect();
        let before = args
            .rfind(char::is_whitespace)
            .map_or("", |at| &args[..=at]);
        words::complete(args, &named)
            .into_iter()
            .map(|(word, says)| {
                let mut row = Completion::new(format!("{before}{word}"), says);
                let number = words::number(&word);
                let pull = pulls.iter().find(|pull| Some(pull.number) == number);
                row.state = pull.map(|pull| pull.state);
                row.label = Some(word);
                row
            })
            .collect()
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        if let Err(problem) = self.answer(args, services, session.clone()).await {
            services.notice(NoticeKind::Feedback, &session.redact_text(&problem));
        }
        Ok(())
    }
}

/// One run of the command.
struct Run<'a> {
    hub: &'a Arc<Hub>,
    track: Arc<Track>,
    services: &'a dyn FrontendServices,
    session: Arc<dyn SessionHandle>,
    /// What the owner typed.
    line: String,
}

impl AutoMergeSlash {
    async fn answer(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Said<()> {
        let asked = words::read(args)?;
        if session.depth() > 0 {
            return Err(
                "Auto-Merge works in the session that you started, not in an agent's".into(),
            );
        }
        let ctx = session.plugin_ctx(ID);
        let ctx = ctx.ok_or("Auto-Merge can't be used on this session")?;
        let track = self.hub.track(&ctx, &self.around);
        track.on_branch(ctx.cwd());
        let run = Run {
            hub: &self.hub,
            track,
            services,
            line: session.redact_text(format!("/{} {args}", self.name()).trim_end()),
            session,
        };
        match asked {
            Asked::Configure => run.configure().await,
            Asked::Stop(numbers) => run.stop(numbers).await,
            Asked::Status(number) => {
                run.look().await?;
                pages::status(&run.track, run.services, &run.session, number).await
            }
            Asked::Start { numbers, settings } => run.start(numbers, settings).await,
        }
    }
}

impl Run<'_> {
    fn say(&self, says: &str) {
        self.services.notice(NoticeKind::Feedback, says);
    }

    /// Have the plugin know what GitHub has now, and the owner signed in if that is why it
    /// can't.
    async fn look(&self) -> Said<Way> {
        let (reader, repository) = self.track.able().await?;
        self.track.work();
        match self.read(reader, repository).await {
            Ok(way) => Ok(way),
            Err(why) => {
                let (reader, repository) = self.track.able().await?;
                match reader.need().await {
                    None => Err(why),
                    Some(need) => {
                        self.sign_in(&*reader, &repository, need).await?;
                        self.read(reader, repository).await
                    }
                }
            }
        }
    }

    async fn read(&self, reader: Arc<dyn GitHubReader>, repository: GitHubRepository) -> Said<Way> {
        if self.track.look().await.is_err() {
            let state = self.track.state();
            let why = state.problem.as_ref().map(|(_, why)| why.clone());
            return Err(why.unwrap_or_else(|| "GitHub can't be asked now".to_owned()));
        }
        Ok(Way { reader, repository })
    }

    /// The open pull request of the branch that is worked on, once it is known.
    fn current(&self) -> Option<Pull> {
        let state = self.track.state();
        let branch = state.kept.branches.last()?;
        let mut pulls = state.pulls.values();
        let current = pulls.find(|pull| pull.is_open() && pull.branch == *branch);
        current.cloned()
    }

    /// Have the owner do what is missing before GitHub can be changed for them, if they want
    /// to.
    async fn sign_in(
        &self,
        reader: &dyn GitHubReader,
        repository: &GitHubRepository,
        need: GitHubNeed,
    ) -> Said<()> {
        let page = self.services.open_page(Page::to_ask_on(form::NAME)).await;
        let page = page.map_err(|_| {
            "Auto-Merge needs a sign-in to GitHub: run servo github sign-in in a shell".to_owned()
        })?;
        if need == GitHubNeed::SignIn {
            match page.ask(form::sign_in(self.current(), repository)).await {
                Some(PageAnswer::Chosen(0)) => {}
                Some(PageAnswer::Chosen(1)) => {
                    return Err(
                        "Run gh auth login in another terminal, then /auto-merge again".into(),
                    );
                }
                _ => return Err("Auto-Merge is off: it needs a sign-in to GitHub".into()),
            }
        }
        let login = reader.sign_in(&*page).await;
        let login = login.ok_or("Auto-Merge is off: it needs a sign-in to GitHub")?;
        self.say(&format!("Signed in to GitHub as @{login}"));
        Ok(())
    }

    async fn configure(&self) -> Said<()> {
        let before = self.hub.config().defaults.unwrap_or_default();
        match self.fill(before, For::Defaults).await? {
            None => self.say("Your defaults are as before"),
            Some(settings) => {
                self.save(settings).await?;
                self.say(&format!("Saved your defaults: {}", settings.says()));
            }
        }
        Ok(())
    }

    async fn fill(&self, start: Settings, what: For) -> Said<Option<Settings>> {
        let page = form::empty(self.services).await.map_err(|_| {
            "The settings can't be chosen here. Set the auto_merge keys in the config instead"
                .to_owned()
        })?;
        Ok(form::settings(&*page, start, what, self.track.can_write().await).await)
    }

    /// Keep `settings` as the defaults, in the owner's config.
    async fn save(&self, settings: Settings) -> Said<()> {
        let config = self.services.config();
        let config = config.ok_or("the config can't be changed here")?;
        write(&*config, settings).await?;
        self.hub.choose(settings);
        Ok(())
    }

    async fn stop(&self, numbers: Vec<u64>) -> Said<()> {
        let on: Vec<u64> = self.track.state().kept.followed.keys().copied().collect();
        self.track.state().opening = None;
        if on.is_empty() {
            return Err("Auto-Merge is not on for any pull request".to_owned());
        }
        if let Some(other) = numbers.iter().find(|number| !on.contains(number)) {
            return Err(format!(
                "Auto-Merge is not on for #{other}. It is on for {}",
                listed(&on)
            ));
        }
        let numbers = if numbers.is_empty() { on } else { numbers };
        for number in numbers {
            stop(&self.track, &self.session, number).await;
        }
        Ok(())
    }

    async fn start(&self, numbers: Vec<u64>, words: Option<Settings>) -> Said<()> {
        let way = self.look().await?;
        // Reading a public repository needs less than changing it.
        if !matches!(way.reader.writer().await, Ok(Some(_)))
            && let Some(need) = way.reader.need().await
        {
            self.sign_in(&*way.reader, &way.repository, need).await?;
        }
        let on: Vec<u64> = self.track.state().kept.followed.keys().copied().collect();
        if words.is_none() {
            let shown = match numbers.as_slice() {
                [] if !on.is_empty() => Some(None),
                [one] if on.contains(one) => Some(Some(*one)),
                _ => None,
            };
            if let Some(number) = shown {
                return pages::status(&self.track, self.services, &self.session, number).await;
            }
        }
        let open = self.open();
        if let Some(other) = numbers
            .iter()
            .find(|number| !open.iter().any(|pull| pull.number == **number))
        {
            let open: Vec<u64> = open.iter().map(|pull| pull.number).collect();
            return Err(match open.as_slice() {
                [] => {
                    format!("#{other} is not an open pull request of this session, which has none")
                }
                open => format!(
                    "#{other} is not an open pull request of this session. It has {}",
                    listed(open)
                ),
            });
        }
        let defaults = self.hub.config().defaults;
        let settings = match (defaults, words) {
            (Some(_), Some(words)) => words,
            (Some(defaults), None) => defaults,
            (None, words) => {
                let Some(chosen) = self.fill(words.unwrap_or_default(), For::First).await? else {
                    self.say("Auto-Merge was not turned on");
                    return Ok(());
                };
                self.save(chosen).await?;
                chosen
            }
        };
        let (numbers, settings) = if !numbers.is_empty() {
            (numbers, settings)
        } else {
            // With words, it is about those that it is on for already.
            let which: Vec<Pull> = match on.as_slice() {
                [] => open,
                on => open
                    .into_iter()
                    .filter(|pull| on.contains(&pull.number))
                    .collect(),
            };
            match which.as_slice() {
                [] => return self.prepare(&way, settings).await,
                [one] => (vec![one.number], settings),
                _ => match self.choose(&which, settings).await? {
                    Some(chosen) => chosen,
                    None => {
                        self.say("Auto-Merge was not turned on");
                        return Ok(());
                    }
                },
            }
        };
        for number in &numbers {
            self.follow(&way, *number, settings).await?;
        }
        self.leave_line(numbers, settings);
        // What it says is said by the plugin, as it happens.
        self.services.done();
        Ok(())
    }

    fn open(&self) -> Vec<Pull> {
        let state = self.track.state();
        let pulls = crate::adornment::in_order(&state).into_iter();
        pulls.filter(|pull| pull.is_open()).cloned().collect()
    }

    async fn choose(
        &self,
        pulls: &[Pull],
        settings: Settings,
    ) -> Said<Option<(Vec<u64>, Settings)>> {
        let current = self.track.state().kept.branches.last().cloned();
        let has_current = pulls
            .iter()
            .any(|pull| Some(&pull.branch) == current.as_ref());
        let items: Vec<(Pull, bool, String)> = pulls
            .iter()
            .enumerate()
            .map(|(at, pull)| {
                let picked = match has_current {
                    true => Some(&pull.branch) == current.as_ref(),
                    false => at == 0,
                };
                (pull.clone(), picked, form::note(pull, current.as_ref()))
            })
            .collect();
        let numbers: Vec<u64> = pulls.iter().map(|pull| pull.number).collect();
        let page = form::empty(self.services).await.map_err(|_| {
            format!(
                "Say which pull request, such as /auto-merge {}. There are {}",
                numbers[0],
                listed(&numbers)
            )
        })?;
        Ok(form::choose(&*page, &items, settings, self.track.can_write().await).await)
    }

    async fn prepare(&self, way: &Way, settings: Settings) -> Said<()> {
        if !self.track.has_work().await {
            return Err("There is no pull request, and nothing to open one with".to_owned());
        }
        self.track.prepare(way, Some(settings), false).await?;
        self.leave_line(Vec::new(), settings);
        self.services.done();
        Ok(())
    }

    /// Have the conversation show the owner's line, and what it turned on for `pulls`.
    fn leave_line(&self, pulls: Vec<u64>, settings: Settings) {
        let mut facts = AutoMergeFacts::default();
        facts.pulls = pulls;
        facts.ci = settings.ci;
        facts.comments = settings.comments;
        facts.conflicts = settings.conflicts;
        facts.merges = match settings.merge {
            Merge::None => WhoMerges::Owner,
            Merge::Ask => WhoMerges::Asks,
            Merge::Auto => WhoMerges::Servo,
        };
        let (kind, data) = CommandNews::ran(&*self.line, CommandFacts::AutoMerge(facts)).event();
        // It is on all the same.
        let _ = self.session.log_event(ID, &kind, data);
    }

    /// Follow `number`, once the owner has agreed to what is not as usual about it.
    async fn follow(&self, way: &Way, number: u64, settings: Settings) -> Said<()> {
        follow(&self.track, self.services, way, number, settings).await
    }
}

/// Follow `number` with `settings`, once the owner has agreed to what is not as usual.
pub(crate) async fn follow(
    track: &Arc<Track>,
    services: &dyn FrontendServices,
    way: &Way,
    number: u64,
    settings: Settings,
) -> Said<()> {
    let known = {
        let state = track.state();
        let on = state.kept.followed.contains_key(&number);
        state.pulls.get(&number).filter(|_| !on).cloned()
    };
    if let Some(pull) = known {
        let doubts = track.doubts(way, &pull).await?;
        if !doubts.is_empty() {
            let title = format!(
                "Turn on Auto-Merge for #{number} into {}? {}",
                crate::pull::line(&pull.base, 60),
                doubts.join(". ")
            );
            if !agreed(services, &title, "Turn it on").await? {
                services.notice(
                    NoticeKind::Feedback,
                    &format!("Auto-Merge was not turned on for #{number}"),
                );
                return Ok(());
            }
        }
        if pull.set_to_merge {
            let title = format!(
                "GitHub's own auto-merge is on for #{number}, and could merge it first. Turn it off?"
            );
            if !agreed(services, &title, "Turn GitHub's off").await? {
                services.notice(
                    NoticeKind::Feedback,
                    &format!("Auto-Merge was not turned on for #{number}"),
                );
                return Ok(());
            }
            let writer = track.writer(&way.repository).await?;
            let off = writer.leave_merging_to_us(&pull.id).await;
            off.map_err(|refusal| format!("GitHub didn't turn its own off: {}", refusal.says))?;
        }
    }
    track.follow(number, settings).await
}

async fn agreed(services: &dyn FrontendServices, title: &str, yes: &str) -> Said<bool> {
    let items = vec![PickItem::new("Cancel"), PickItem::new(yes)];
    let picked = services.pick(title, items).await;
    Ok(picked.map_err(|error| error.to_string())? == Some(1))
}

/// Turn it off for `number`, and interrupt its turn.
pub(crate) async fn stop(track: &Arc<Track>, session: &Arc<dyn SessionHandle>, number: u64) {
    let runs = {
        let state = track.state();
        let fix = state
            .running
            .as_ref()
            .filter(|running| running.number == number);
        fix.is_some_and(|fix| state.turn.as_ref() == Some(&fix.turn))
    };
    track.stop(number).await;
    if runs {
        // It is off either way.
        let _ = session.interrupt().await;
    }
}

/// `#309, #312`.
fn listed(numbers: &[u64]) -> String {
    let numbers: Vec<String> = numbers.iter().map(|number| format!("#{number}")).collect();
    numbers.join(", ")
}

/// Write `settings` to the owner's config.
async fn write(config: &dyn ConfigAdmin, settings: Settings) -> Said<()> {
    let on = |on: bool| on.to_string();
    let keys = [
        ("conflicts", on(settings.conflicts)),
        ("ci", on(settings.ci)),
        ("comments", on(settings.comments)),
        ("resolve", on(settings.resolve)),
        ("reply", on(settings.reply)),
        ("merge", settings.merge.name().to_owned()),
    ];
    for (key, value) in keys {
        let place = format!("{ID}.{key}");
        let set = config.config_set(&place, &value).await;
        set.map_err(|error| format!("Your defaults were not saved: {error}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
