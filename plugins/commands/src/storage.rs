//! `/storage`, what stored sessions take on disk, and `/sessions keep`, which protects
//! the one on screen.

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    CommandDoc, Completion, Error, FrontendServices, NoticeKind, PickItem, Result, SessionHandle,
    SessionId, SlashCommand, StorageAdmin, StoragePart, StorageReport, StoredSize, TrimReport,
    TrimRequest, Warning, readable_size as size,
};

use crate::text::{cell, first_word, plain};

/// Every form `/storage` takes, for whoever typed another.
const FORMS: &str = "use /storage to see what is stored, /storage sessions to keep or trim one \
                     session, or /storage trim [--older-than <days>] [<kind>...] to remove old files";

/// How many of the sessions a trim takes something from are named one by one.
const NAMED: usize = 10;

pub(super) struct Storage;

#[async_trait]
impl SlashCommand for Storage {
    fn name(&self) -> &str {
        "storage"
    }

    fn usage(&self) -> &str {
        "[sessions | trim]"
    }

    fn summary(&self) -> &str {
        "Show the disk space stored sessions take, or trim or keep one"
    }

    fn details(&self) -> &str {
        "Shows the disk space stored sessions take, by kind, against the limit.\n\n\
         - With no argument, what is stored and what the next cleanup removes\n\
         - `sessions` lists the largest sessions: pick one to keep it or trim it\n\
         - `trim` removes old checkpoints, saved output, and job logs now, after showing what goes and asking\n\
         - Conversations are never removed, and a session that is open or kept is left alone"
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new(
                "sessions",
                "Pick one of the largest sessions to keep or trim",
            )
            .with_details(
                "Lists the ten largest with what can be removed from each. Trimming one shows \
                     what goes, then asks.",
            ),
            CommandDoc::new("trim", "Remove files old sessions can do without")
                .with_usage("[--older-than <days>] [<kind>...]")
                .with_details(
                    "Shows what goes, then asks. With no argument it does what the daily cleanup \
                     does. A kind, such as `checkpoints`, removes only that. `--older-than` trims \
                     every session unused for that many days, whatever the settings say.",
                ),
        ]
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let admin = admin(services)?;
        match first_word(args) {
            ("", "") => {
                let report = admin.storage().await?;
                services.print(&report_markdown(&report));
                services.done();
                Ok(())
            }
            ("sessions", "") => largest(services, &*admin, &session.id()).await,
            ("trim", rest) => match request(rest) {
                Some(request) => trim(services, &*admin, request).await,
                None => refuse(services, args),
            },
            _ => refuse(services, args),
        }
    }
}

fn admin(services: &dyn FrontendServices) -> Result<Arc<dyn StorageAdmin>> {
    services.storage().ok_or_else(|| {
        Error::Invalid("this surface cannot say what stored sessions take".to_owned())
    })
}

fn refuse(services: &dyn FrontendServices, args: &str) -> Result<()> {
    let problem = format!("/storage does not take {}", args.trim());
    services.warn(&Warning::new(problem, FORMS));
    Ok(())
}

/// What `/storage trim <rest>` asks for, or `None` when it does not read.
fn request(rest: &str) -> Option<TrimRequest> {
    let mut words = rest.split_whitespace();
    let mut request = TrimRequest::new();
    while let Some(word) = words.next() {
        if let Some(days) = word.strip_prefix("--older-than") {
            let days = match days.strip_prefix('=') {
                Some(days) => days,
                None if days.is_empty() => words.next()?,
                None => return None,
            };
            if request.older_than_days.is_some() {
                return None;
            }
            request.older_than_days = Some(days.parse().ok()?);
        } else if word.starts_with('-') {
            return None;
        } else {
            request.kinds.push(word.to_owned());
        }
    }
    Some(request)
}

/// Offer the largest sessions, and what can be done with the one picked.
async fn largest(
    services: &dyn FrontendServices,
    admin: &dyn StorageAdmin,
    here: &SessionId,
) -> Result<()> {
    let report = admin.storage().await?;
    services.done();
    if report.largest.is_empty() {
        services.notice(NoticeKind::Feedback, "No sessions are stored yet");
        return Ok(());
    }
    let items = report
        .largest
        .iter()
        .map(|stored| {
            PickItem::new(named(stored))
                .with_detail(about(stored, here))
                .with_trailing(stored.id.to_string())
        })
        .collect();
    let picked = services.pick("The largest sessions", items).await?;
    match picked.and_then(|at| report.largest.get(at)) {
        Some(stored) => act(services, admin, stored, here).await,
        None => Ok(()),
    }
}

fn report_markdown(report: &StorageReport) -> String {
    let limit = match report.limit {
        Some(limit) => format!("{} of {}", size(report.total), size(limit)),
        None => format!("{}, no limit", size(report.total)),
    };
    let mut text =
        format!("**Stored sessions: {limit}**\n\n| | Size | Share | |\n| - | -: | -: | - |\n");
    let read = |part: &StoragePart| part.bytes.map_or_else(|| "?".to_owned(), size);
    for part in &report.parts {
        let share = match report.total {
            0 => 0.0,
            total => part.bytes.unwrap_or(0) as f64 * 100.0 / total as f64,
        };
        let _ = writeln!(
            text,
            "| {} | {} | {share:.0}% | {} |",
            cell(&part.name),
            read(part),
            cell(&part.note)
        );
    }
    if !report.outside.is_empty() {
        text.push_str("\n**Outside the limit**\n\n| | Size | |\n| - | -: | - |\n");
        for part in &report.outside {
            let _ = writeln!(
                text,
                "| {} | {} | {} |",
                cell(&part.name),
                read(part),
                cell(&part.note)
            );
        }
    }
    let _ = write!(
        text,
        "\n{}\n\n`/storage sessions` keeps or trims one session, and `/storage trim` removes old \
         files now.\n",
        report.next
    );
    text
}

fn named(stored: &StoredSize) -> String {
    let title = stored.title.as_deref().map(plain);
    title.unwrap_or_else(|| "Untitled session".to_owned())
}

/// What the row of a session says below its name.
fn about(stored: &StoredSize, here: &SessionId) -> String {
    let mut said = size(stored.bytes);
    if stored.kept {
        said.push_str(" · kept");
    } else if stored.id == *here {
        said.push_str(" · this session");
    } else if stored.removable > 0 {
        let _ = write!(said, " · {} can be removed", size(stored.removable));
    }
    let _ = write!(said, " · {}", day(&stored.last_used));
    said
}

/// The day of a stamp, which is all it takes to tell an old session from a new one.
fn day(stamp: &str) -> &str {
    stamp.split_once('T').map_or(stamp, |(day, _)| day)
}

/// What a person can do with one session.
#[derive(Clone, Copy, PartialEq)]
enum Act {
    Trim,
    Keep(bool),
}

/// Offer what can be done with `stored`, and do it.
async fn act(
    services: &dyn FrontendServices,
    admin: &dyn StorageAdmin,
    stored: &StoredSize,
    here: &SessionId,
) -> Result<()> {
    let mut acts = vec![match stored.kept {
        true => (
            Act::Keep(false),
            PickItem::new("Stop keeping it").with_detail("the cleanup may trim it again"),
        ),
        false => (
            Act::Keep(true),
            PickItem::new("Keep it").with_detail("nothing is ever removed from it"),
        ),
    }];
    // The session on screen is open, so it cannot be trimmed.
    if !stored.kept && stored.removable > 0 && stored.id != *here {
        let what = format!(
            "removes about {}, and the conversation stays",
            size(stored.removable)
        );
        acts.push((Act::Trim, PickItem::new("Trim it").with_detail(what)));
    }
    let items = acts.iter().map(|(_, item)| item.clone()).collect();
    let picked = services.pick(&named(stored), items).await?;
    match picked.and_then(|at| acts.get(at)) {
        Some((Act::Trim, _)) => {
            let request = TrimRequest::new().with_session(Some(stored.id.clone()));
            trim(services, admin, request).await
        }
        Some((Act::Keep(kept), _)) => keep(services, admin, &stored.id, *kept).await,
        None => Ok(()),
    }
}

/// Show what `request` removes, ask, and remove it.
async fn trim(
    services: &dyn FrontendServices,
    admin: &dyn StorageAdmin,
    request: TrimRequest,
) -> Result<()> {
    let would = match admin.trim(request.clone().with_preview(true)).await {
        Ok(would) => would,
        Err(error) => return refused(services, "nothing was trimmed", &error),
    };
    if would.freed.is_empty() {
        services.done();
        services.notice(NoticeKind::Feedback, "Nothing to trim");
        return say_failed(services, &would);
    }
    services.print(&going(&would));
    let from = sessions(would.freed.len());
    let items = vec![
        PickItem::new("Leave them").with_detail("nothing is removed"),
        PickItem::new("Remove").with_detail("these files cannot be brought back"),
    ];
    let question = format!("Remove {} from {from}?", size(would.bytes()));
    if services.pick(&question, items).await? != Some(1) {
        services.notice(NoticeKind::Feedback, "Nothing was removed");
        return Ok(());
    }
    let done = match admin.trim(request.with_preview(false)).await {
        Ok(done) => done,
        Err(error) => return refused(services, "nothing was trimmed", &error),
    };
    services.done();
    services.notice(
        NoticeKind::Feedback,
        &format!(
            "Freed {} from {}; stored sessions take {}",
            size(done.bytes()),
            sessions(done.freed.len()),
            size(done.total)
        ),
    );
    say_failed(services, &done)
}

/// What a trim takes, the largest first.
fn going(would: &TrimReport) -> String {
    let mut freed: Vec<_> = would.freed.iter().collect();
    freed.sort_by_key(|freed| std::cmp::Reverse(freed.bytes()));
    let mut text = "| Session | Frees | What |\n| - | -: | - |\n".to_owned();
    for freed in freed.iter().take(NAMED) {
        let kinds: Vec<&str> = freed.kinds.iter().map(|(kind, _)| kind.as_str()).collect();
        let title = freed.title.as_deref().map(plain);
        let _ = writeln!(
            text,
            "| {} | {} | {} |",
            cell(&title.unwrap_or_else(|| freed.id.to_string())),
            size(freed.bytes()),
            kinds.join(", ")
        );
    }
    if let Some(more) = freed.get(NAMED..).filter(|more| !more.is_empty()) {
        let bytes = more.iter().map(|freed| freed.bytes()).sum();
        let sessions = match more.len() {
            1 => "session",
            _ => "sessions",
        };
        let _ = write!(
            text,
            "\nand {} from {} more {sessions}\n",
            size(bytes),
            more.len()
        );
    }
    text
}

fn sessions(count: usize) -> String {
    match count {
        1 => "1 session".to_owned(),
        many => format!("{many} sessions"),
    }
}

fn say_failed(services: &dyn FrontendServices, report: &TrimReport) -> Result<()> {
    for (id, why) in &report.failed {
        services.warn(&Warning::new(
            format!("session {id} could not be trimmed: {why}"),
            "check that its folder is writable, then try again",
        ));
    }
    Ok(())
}

fn refused(services: &dyn FrontendServices, what: &str, error: &Error) -> Result<()> {
    let fallback = match error {
        // What the host will not do to a session, rather than what went wrong.
        Error::Invalid(_) => {
            "a session that is open can be trimmed once it is closed, and a kept one once you stop \
             keeping it"
        }
        _ => "correct that, then try again",
    };
    services.warn(&Warning::new(format!("{what}: {error}"), fallback));
    Ok(())
}

async fn keep(
    services: &dyn FrontendServices,
    admin: &dyn StorageAdmin,
    id: &SessionId,
    kept: bool,
) -> Result<()> {
    let changed = match admin.keep(id, kept).await {
        Ok(changed) => changed,
        Err(error) => {
            services.warn(&Warning::new(
                format!("the session could not be changed: {error}"),
                "check that its folder is writable, then try again",
            ));
            return Ok(());
        }
    };
    services.done();
    let said = match (kept, changed) {
        (true, true) => "Kept: nothing is removed from this session to free disk space",
        (true, false) => "This session is kept already",
        (false, true) => "No longer kept: the cleanup may trim this session once it is old",
        (false, false) => "This session was not kept",
    };
    services.notice(NoticeKind::Feedback, said);
    Ok(())
}

/// `/sessions`: what can be done with a stored session.
pub(super) struct Sessions;

#[async_trait]
impl SlashCommand for Sessions {
    fn name(&self) -> &str {
        "sessions"
    }

    fn usage(&self) -> &str {
        "keep [off]"
    }

    fn summary(&self) -> &str {
        "Keep this session's files from being trimmed"
    }

    fn details(&self) -> &str {
        "Protects the session on screen.\n\n\
         - `keep` keeps every file of this session and its agents: the daily cleanup and `/storage trim` leave them alone\n\
         - `keep off` stops that\n\
         - `/resume` opens another session, and `/storage sessions` lists the largest ones"
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("keep", "Keep this session's files from being trimmed")
                .with_usage("[off]")
                .with_details("With `off`, the cleanup may trim the session again."),
        ]
    }

    async fn completions(
        &self,
        args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        match first_word(args) {
            ("keep", rest) if "off".starts_with(rest) && args.len() > "keep".len() => {
                vec![Completion::new("keep off", "Stop keeping this session")]
            }
            _ => Vec::new(),
        }
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let kept = match first_word(args) {
            ("keep", "") => true,
            ("keep", "off") => false,
            (asked, rest) => {
                let problem = match asked {
                    "" => "/sessions needs to know what to do".to_owned(),
                    _ => format!(
                        "/sessions does not take {}",
                        format!("{asked} {rest}").trim()
                    ),
                };
                services.warn(&Warning::new(
                    problem,
                    "use /sessions keep or /sessions keep off; /resume opens another session",
                ));
                return Ok(());
            }
        };
        keep(services, &*admin(services)?, &session.id(), kept).await
    }
}

#[cfg(test)]
mod tests;
