use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::protocol::{ForkedFiles, safe_string};
use servo_agent_sdk::{
    ChangeStatus, ChangedFile, Completion, ContentPart, Error, EventPayload, ForkFiles, ForkOpts,
    ForkStart, FrontendServices, NoticeKind, PickItem, Result, SessionHandle, SlashCommand,
    StoredSession, SwitchTo, TurnReason, display_safe, outside_words,
};

use crate::turn::running;

/// The most turns the prompt offers.
const OFFERED: usize = 100;

/// How many events are read at a time to find what each turn was asked.
const PAGE: usize = 500;

/// `/fork`: this session copied up to a finished turn, as a session of its own.
pub(super) struct Fork;

#[async_trait]
impl SlashCommand for Fork {
    fn name(&self) -> &str {
        "fork"
    }

    fn summary(&self) -> &str {
        "Try another direction in a copy of this session, in a worktree of its own"
    }

    fn usage(&self) -> &str {
        "[turn] [--here] [--files turn|now]"
    }

    fn details(&self) -> &str {
        "Copies this session up to a finished turn and switches to the copy.\n\n\
         - With no argument, the copy ends on the latest finished turn\n\
         - With a number, on that turn, counting from 1\n\
         - The copy gets a Git worktree on a branch of its own, with the files as they are now, uncommitted ones too\n\
         - With `--here`, it works in the same folder as this session instead\n\
         - When this session went on after that turn and files changed since, `/fork` asks which ones the copy gets, and `--files turn` or `--files now` answers it\n\
         - Where no worktree can be made, such as outside a Git repository, it works in the same folder and says why\n\
         - After a space, the prompt lists the finished turns, newest first; words narrow them to the messages that have them\n\
         - A change made after that turn and before the next message comes along, such as a model switch or a compaction\n\
         - This session is unchanged, and `/resume` with its id returns to it\n\
         - Refused while a turn is running that the switch would end"
    }

    async fn completions(
        &self,
        args: &str,
        _services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        finished_turns(&*session, args).await.unwrap_or_default()
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let Some(asked) = Asked::read(args) else {
            services.notice(NoticeKind::Feedback, USAGE);
            return Ok(());
        };
        // Switching to the fork closes a session that cannot go on by itself, and closing it
        // mid-turn would interrupt the turn; the person decides that with Esc.
        let ends = session.activity().surfaces.is_none();
        if ends && running(&*session).await {
            services.notice(
                NoticeKind::Feedback,
                "This session is running a turn; interrupt it with Esc, then fork",
            );
            return Ok(());
        }
        // A session that has not finished a turn may not be stored yet, and the
        // store would answer that it has no such session, which is true and no
        // help: this says what the person can do about it.
        let finished = session
            .snapshot()
            .await?
            .turns
            .iter()
            .any(|turn| turn.reason.is_some());
        if !finished {
            services.notice(
                NoticeKind::Feedback,
                "This session has no finished turn to fork",
            );
            return Ok(());
        }

        // Read before anything is made: a working directory that is gone would fail
        // the resume after the fork is stored, and the fork would be left with
        // nothing said about it.
        here()?;
        let source = session.id();
        let opts = ForkOpts::new(source.to_string())
            .with_here(asked.here)
            .with_files(asked.files);
        let opts = match asked.turn {
            Some(turn) => opts.at(turn),
            None => opts,
        };
        let manager = services.sessions();
        let start = manager.fork_start(&opts).await?;
        let opts = match start.is_choice() {
            true => match choose(&start, services).await? {
                Some(files) => opts.with_files(Some(files)),
                None => return Ok(()),
            },
            false => opts,
        };
        let forked = manager.fork(opts).await?;
        let mut said = format!(
            "Forked {source} at turn {}{} into {}",
            forked.from.turn,
            ended(forked.reason),
            forked.id
        );
        let place = forked.from.workspace.as_ref();
        if let Some((worktree, branch)) =
            place.and_then(|place| place.worktree.as_ref().zip(place.branch.as_ref()))
        {
            said.push_str(&format!(", in {worktree} on branch {branch}"));
        }
        if place.is_some_and(|place| place.files == ForkedFiles::Turn) {
            said.push_str(", with the files as of that turn");
        }
        let notes: String = forked
            .notes
            .iter()
            .map(|note| format!("\n{note}"))
            .collect();
        let to = SwitchTo::Stored(StoredSession::new(forked.id.to_string()));
        match services.switch_to(to).await {
            Ok(_) => {
                services.notice(
                    NoticeKind::Feedback,
                    &format!("{said}; /resume {source} goes back to the source{notes}"),
                );
                Ok(())
            }
            // The fork is stored whatever happened to the resume, so it is named
            // rather than lost behind the error.
            Err(error) => {
                services.notice(
                    NoticeKind::Feedback,
                    &format!("{said}, but it could not be opened: {error}{notes}"),
                );
                Ok(())
            }
        }
    }
}

/// What `/fork` says to a line it cannot read.
const USAGE: &str = "/fork takes a turn counted from 1, or nothing for the latest finished turn, \
                     --here to work in this folder, and --files turn or --files now for which \
                     files a worktree of its own gets";

/// How many of the files that changed are named in the question.
const NAMED: usize = 6;

/// Ask which files the fork gets. `None` when the person backs out.
async fn choose(start: &ForkStart, services: &dyn FrontendServices) -> Result<Option<ForkFiles>> {
    let turn = start.turn;
    let now = PickItem::new("Files as they are now");
    let mut answers = Vec::new();
    let title = match &start.unknown {
        Some(why) => {
            let detail = format!("The files as of turn {turn} are not known: {why}");
            answers.push((now.with_detail(detail), Some(ForkFiles::Now)));
            format!("Fork from turn {turn}")
        }
        None => {
            let then = PickItem::new(format!("Files as of turn {turn}"))
                .with_detail("What the conversation remembers");
            answers.push((then, Some(ForkFiles::Turn)));
            answers.push((
                now.with_detail(changes(&start.changed)),
                Some(ForkFiles::Now),
            ));
            let since = match start.changed.len() {
                1 => "1 file has".to_owned(),
                count => format!("{count} files have"),
            };
            format!("Fork from turn {turn}: {since} changed since then")
        }
    };
    answers.push((PickItem::new("Cancel"), None));
    let (items, files): (Vec<_>, Vec<_>) = answers.into_iter().unzip();
    let picked = services.pick(&title, items).await?;
    Ok(picked.and_then(|row| files.get(row).copied().flatten()))
}

/// The first of `files` on one line, each after the letter of what happened to it.
fn changes(files: &[ChangedFile]) -> String {
    let mut named: Vec<String> = files
        .iter()
        .take(NAMED)
        .map(|file| {
            let letter = match file.status {
                ChangeStatus::Added => 'A',
                ChangeStatus::Deleted => 'D',
                ChangeStatus::Renamed => 'R',
                _ => 'M',
            };
            format!("{letter} {}", safe_string(file.path.clone()))
        })
        .collect();
    if let Some(more) = files.len().checked_sub(NAMED).filter(|more| *more > 0) {
        named.push(format!("{more} more"));
    }
    named.join(", ")
}

/// What a `/fork` line asks for.
#[derive(Default)]
struct Asked {
    turn: Option<u32>,
    here: bool,
    files: Option<ForkFiles>,
}

impl Asked {
    /// Read `args`, or `None` for a line that is not one of `/fork`.
    fn read(args: &str) -> Option<Self> {
        let mut asked = Self::default();
        let mut words = args.split_whitespace();
        while let Some(word) = words.next() {
            match word {
                "--files" if asked.files.is_none() => {
                    asked.files = Some(ForkFiles::parse(words.next()?)?);
                }
                "--here" if !asked.here => asked.here = true,
                turn if asked.turn.is_none() => {
                    asked.turn = Some(turn.parse().ok().filter(|turn| *turn > 0)?);
                }
                _ => return None,
            }
        }
        Some(asked)
    }
}

/// The finished turns that `typed` could mean, newest first: those whose number starts
/// with it, or whose message has it.
///
/// The log is read from its end and only as far as it takes, because this is asked while
/// the person types.
async fn finished_turns(session: &dyn SessionHandle, typed: &str) -> Result<Vec<Completion>> {
    let typed = typed.trim().to_lowercase();
    let numbered = !typed.is_empty() && typed.chars().all(|ch| ch.is_ascii_digit());
    let turns = session.snapshot().await?.turns;
    let finished: HashMap<_, _> = turns
        .into_iter()
        .zip(1u32..)
        .filter_map(|(turn, number)| Some((turn.turn_id, (number, turn.reason?))))
        .collect();
    let row = |(number, reason): (u32, TurnReason), said: Option<String>| {
        let said = said.unwrap_or_else(|| "Started without a message".to_owned());
        let meant = match numbered {
            true => number.to_string().starts_with(&typed),
            false => said.to_lowercase().contains(&typed),
        };
        meant.then(|| {
            let how = ended(reason).trim_start_matches(" (").trim_end_matches(')');
            Completion::new(number.to_string(), how).with_label(format!("{number}  {said}"))
        })
    };

    let mut rows = Vec::new();
    // The turn whose start was read last, and what was said before that start.
    let mut asked: Option<((u32, TurnReason), Option<String>)> = None;
    let mut before = u64::MAX;
    loop {
        let page = session.history(before, PAGE).await?;
        for event in page.events.iter().rev() {
            match &event.payload {
                EventPayload::TurnStarted { turn_id } => {
                    rows.extend(asked.take().and_then(|(turn, said)| row(turn, said)));
                    asked = finished.get(turn_id).map(|turn| (*turn, None));
                }
                // What is further back belongs to the turn that this ended.
                EventPayload::TurnFinished { .. } => {
                    rows.extend(asked.take().and_then(|(turn, said)| row(turn, said)));
                }
                EventPayload::UserMessage {
                    content,
                    typed,
                    steered: false,
                    ..
                } => {
                    if let Some((_, said)) = &mut asked {
                        let text = typed.as_deref().or_else(|| text_of(content));
                        *said = text.and_then(first_line).or_else(|| said.take());
                    }
                }
                EventPayload::OutsideMessage {
                    content,
                    from,
                    steered: false,
                    ..
                } => {
                    if let Some((_, said)) = &mut asked {
                        let text = text_of(outside_words(content)).and_then(first_line);
                        let from = display_safe(from);
                        *said = Some(match text {
                            Some(text) => format!("From {from}: {text}"),
                            None => format!("From {from}"),
                        });
                    }
                }
                _ => {}
            }
        }
        let start = page.events.first().and_then(|event| event.stamp.as_ref());
        match start {
            Some(start) if page.more && rows.len() < OFFERED => before = start.seq,
            _ => break,
        }
        // The surface polls this between its frames, so a long log must not hold it.
        tokio::task::yield_now().await;
    }
    rows.extend(asked.and_then(|(turn, said)| row(turn, said)));
    rows.truncate(OFFERED);
    Ok(rows)
}

fn text_of(content: &[ContentPart]) -> Option<&str> {
    content.iter().find_map(|part| match part {
        ContentPart::Text { text } => Some(text.as_str()),
        _ => None,
    })
}

/// The first line of `text` that has something to read.
fn first_line(text: &str) -> Option<String> {
    let text = display_safe(text);
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    Some(line.to_owned())
}

/// How a turn that did not simply complete ended, for the line that names it.
fn ended(reason: TurnReason) -> &'static str {
    match reason {
        TurnReason::Completed => "",
        TurnReason::Interrupted => " (interrupted)",
        TurnReason::Error => " (ended in an error)",
        TurnReason::Stopped => " (stopped by a plugin)",
        _ => "",
    }
}

/// The directory a session is opened in, which is the one the process runs in.
fn here() -> Result<PathBuf> {
    std::env::current_dir()
        .map_err(|error| Error::Other(format!("the working directory is unreadable: {error}")))
}

#[cfg(test)]
mod tests;
