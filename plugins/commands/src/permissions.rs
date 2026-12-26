//! `/permissions`: what decides a command before it runs, and how the sandbox's own
//! questions were answered.

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    ApprovalBy, ApprovalDecision, ApprovalRecord, ApprovalReport, CommandDoc, Error,
    FrontendServices, NetworkGrant, NoticeKind, PermissionAccess, PermissionMode,
    PermissionModeSource, PermissionPattern, PermissionReport, Result, ReviewAnswer, ReviewContext,
    ReviewResult, ReviewerReport, SessionHandle, SlashCommand, Warning,
};

use crate::text::{cell, first_word, plain};

/// Every form the command takes, for whoever typed another.
const FORMS: &str = "use /permissions to see them, /permissions all, auto, or manual to set the mode, \
                      or /permissions forget <glob> or --all to take an answer back";

pub(super) struct Permissions;

#[async_trait]
impl SlashCommand for Permissions {
    fn name(&self) -> &str {
        "permissions"
    }

    fn usage(&self) -> &str {
        "[command]"
    }

    fn summary(&self) -> &str {
        "Show what decides a command before it runs, or change the mode"
    }

    fn details(&self) -> &str {
        "Shows what decides a command before it runs, or changes the mode.\n\n\
         - With no argument, `ls`, or `list`, the mode and every entry with its source, what you allowed for this session, the read-only list, whether the sandbox holds the file rules too, and what the sandbox's own questions granted\n\
         - `all`, `auto`, and `manual` set the mode for this session, and a resume keeps it\n\
         - `forget` drops one answer you gave for this session, spelled as it is listed, or all of them with `--all`; `rm`, `remove`, and `delete` do the same\n\
         - A change applies from the next command, so it works while a turn is running"
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("ls", "Show what decides a command before it runs")
                .with_aliases(vec!["list".to_owned()])
                .with_details("With no argument, `/permissions` does the same."),
            CommandDoc::new("all", "Run every command no entry stops")
                .with_details("Sets the mode for this session, which a resume keeps."),
            CommandDoc::new("auto", "Have a model review a command no entry decides").with_details(
                "The reviewer is the model your config names in `model.permissions`, or your \
                 decision or default model. A command it flags is refused first, and you are \
                 asked when the agent tries again. Sets the mode for this session, which a \
                 resume keeps.",
            ),
            CommandDoc::new("manual", "Ask before a command no entry allows")
                .with_details("Sets the mode for this session, which a resume keeps."),
            CommandDoc::new("forget", "Take back what you allowed for this session")
                .with_usage("<glob> | --all")
                .with_aliases(["rm", "remove", "delete"].map(str::to_owned).to_vec())
                .with_details(
                    "Takes the glob or path as `/permissions` lists it. An entry in a config file \
                     stays; remove that with `/config unset`.",
                ),
        ]
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let (verb, rest) = first_word(args);
        let done = match (verb, rest, PermissionMode::parse(verb)) {
            ("" | "ls" | "list", "", _) => return show(services, &*session).await,
            (_, "", Some(mode)) => choose(&*session, mode).await,
            ("forget" | "rm" | "remove" | "delete", "--all", _) => forget(&*session, None).await,
            ("forget" | "rm" | "remove" | "delete", glob, _) if !glob.is_empty() => {
                forget(&*session, Some(glob)).await
            }
            _ => Err(Warning::new(
                format!("/permissions does not take {}", args.trim()),
                FORMS,
            )),
        };
        // Nothing changed when this warns, and the session goes on as it was.
        match done {
            Ok(said) => {
                services.done();
                services.notice(NoticeKind::Feedback, &said);
            }
            Err(warning) => services.warn(&warning),
        }
        Ok(())
    }
}

/// Set the mode, and name the project's when it asks for another.
async fn choose(
    session: &dyn SessionHandle,
    mode: PermissionMode,
) -> std::result::Result<String, Warning> {
    session
        .set_permission_mode(mode)
        .await
        .map_err(|error| refused("the permission mode could not be changed", &error))?;
    let what = match mode {
        PermissionMode::All => "a command runs unless an entry stops it",
        PermissionMode::Auto => "a model reviews a command no entry decides",
        _ => "a command no entry allows is asked about",
    };
    let mut said = format!(
        "Permission mode is now `{}` for this session: {what}",
        mode.as_str()
    );
    if let Ok(PermissionReport {
        project_mode: Some(project),
        ..
    }) = session.permissions().await
    {
        let _ = write!(
            said,
            "\n\nThe project asks for `{}` in {}",
            project.mode.as_str(),
            plain(&project.file)
        );
    }
    Ok(said)
}

/// Take back one answer or all of them.
async fn forget(
    session: &dyn SessionHandle,
    glob: Option<&str>,
) -> std::result::Result<String, Warning> {
    let gone = session
        .forget_permission(glob)
        .await
        .map_err(|error| refused("the answer could not be forgotten", &error))?;
    match (gone, glob) {
        (0, Some(glob)) => Err(Warning::new(
            format!("no answer in this session is spelled {glob}"),
            "/permissions lists the answers as they are spelled; an entry in a config file is \
             removed with /config unset",
        )),
        (0, None) => Err(Warning::new(
            "there is nothing to forget: no answer was given for this session",
            "/permissions lists the entries in force; one in a config file is removed with \
             /config unset",
        )),
        (1, _) => Ok("Forgot 1 answer; it is asked about again from the next command".to_owned()),
        (gone, _) => Ok(format!(
            "Forgot {gone} answers; they are asked about again from the next command"
        )),
    }
}

fn refused(what: &str, error: &Error) -> Warning {
    let hint = match error {
        Error::Reentrant(_) => {
            "start a child session to ask for another turn; a command cannot start one from inside the running session"
        }
        _ => "nothing changed; check that the session directory is writable, then try again",
    };
    Warning::new(format!("{what}: {error}"), hint)
}

/// Print what decides this session's commands, then how the sandbox's questions are
/// answered. A handle that cannot say one of them still says the other.
async fn show(services: &dyn FrontendServices, session: &dyn SessionHandle) -> Result<()> {
    let mut sections = Vec::new();
    if let Ok(report) = session.permissions().await {
        sections.push(report_markdown(&report));
    }
    if let Some(report) = session.approval_report() {
        let approvals = session.snapshot().await?.approvals;
        sections.push(format!(
            "**Sandbox reruns**\n\n{}",
            reruns_markdown(report, &approvals)
        ));
    }
    if sections.is_empty() {
        // An answer to what was asked, as each readout is.
        services.done();
        services.notice(
            NoticeKind::Feedback,
            "This session has no permissions to report.",
        );
        return Ok(());
    }
    services.print(&sections.join("\n"));
    Ok(())
}

fn report_markdown(report: &PermissionReport) -> String {
    let source = match &report.mode_source {
        PermissionModeSource::Config(file) => format!("from {}", cell(file)),
        PermissionModeSource::Session => "chosen for this session".to_owned(),
        PermissionModeSource::Parent => "from the session that started this one".to_owned(),
        _ => "the default".to_owned(),
    };
    let mut text = format!(
        "| | |\n| - | - |\n| Mode | `{}`, {source} |\n",
        report.mode.as_str()
    );
    let mut row = |name: &str, value: &str| {
        let _ = writeln!(text, "| {name} | {value} |");
    };
    if let Some(project) = &report.project_mode {
        let asked = format!("`{}`, in {}", project.mode.as_str(), cell(&project.file));
        row("The project asks for", &asked);
    }
    if report.entries.is_empty() {
        row("Entries", "none");
    }
    if report.answers.is_empty() {
        row("Allowed for this session", "nothing");
    }
    if report.read_only_commands.is_empty() {
        row("Read-only commands", "off");
    }
    row(
        "File rules",
        if report.files_enforced {
            "held by the sandbox while a command runs"
        } else {
            "checked only where a command names a path; no sandbox holds them"
        },
    );
    if let Some(reviewer) = &report.reviewer {
        text.push_str(&reviewer_markdown(reviewer));
    }
    // Before what the owner set, which is what a short terminal has to keep in view.
    if !report.read_only_commands.is_empty() {
        let commands: Vec<String> = report
            .read_only_commands
            .iter()
            .map(|command| format!("`{command}`"))
            .collect();
        let _ = writeln!(
            text,
            "\n**Read-only commands**, which run without a question or a review\n\n{}",
            commands.join(", ")
        );
    }
    if !report.entries.is_empty() {
        text.push_str("\n**Entries**\n\n| Entry | Verdict | Source |\n| - | - | - |\n");
        for entry in &report.entries {
            let source = entry
                .source
                .as_deref()
                .map_or_else(|| "allowed always in this session".to_owned(), cell);
            let _ = writeln!(
                text,
                "| {} | {} | {source} |",
                spelled(&entry.pattern),
                entry.verdict.as_str()
            );
        }
    }
    if !report.answers.is_empty() {
        text.push_str("\n**Allowed for this session**\n\n| Answer |\n| - |\n");
        for answer in &report.answers {
            let _ = writeln!(text, "| {} |", spelled(answer));
        }
    }
    text
}

/// Who reviews commands, by what rules, and what came of it lately.
fn reviewer_markdown(reviewer: &ReviewerReport) -> String {
    let mut text = String::from("\n**Reviewer**\n\n| | |\n| - | - |\n");
    let mut row = |name: &str, value: &str| {
        let _ = writeln!(text, "| {name} | {value} |");
    };
    row(
        "Model",
        &format!(
            "`{}`, from `{}`",
            cell(&reviewer.model),
            cell(&reviewer.chosen_by)
        ),
    );
    if let Some(problem) = &reviewer.problem {
        row("Problem", &cell(&plain(problem)));
    }
    let sees = match reviewer.context {
        ReviewContext::Minimal => "the command, what you typed, and facts about the project",
        ReviewContext::Scripts => {
            "that, the earlier commands, and the scripts a command runs. Text in a file can \
             try to talk the reviewer into a yes"
        }
        _ => "the command, what you typed, facts about the project, and the earlier commands",
    };
    row("Sees", &format!("`{}`: {sees}", reviewer.context.as_str()));
    if let Some(cutoff) = &reviewer.flag_above {
        let from = if reviewer.flag_above_set {
            "from your config"
        } else {
            "an estimate that has not been measured"
        };
        row("Flags at", &format!("`{cutoff}` and above, {from}"));
    }
    let policies = [("Fine", &reviewer.allow), ("Careful", &reviewer.flag)];
    if policies.iter().any(|(_, entries)| !entries.is_empty()) {
        text.push_str("\n**Your policy**\n\n| | Entry | Source |\n| - | - | - |\n");
        for (name, entry) in policies
            .iter()
            .flat_map(|(name, entries)| entries.iter().map(move |entry| (name, entry)))
        {
            let source = entry.source.as_deref().map(cell).unwrap_or_default();
            let said = cell(&plain(&entry.text));
            let _ = writeln!(text, "| {name} | {said} | {source} |");
        }
    }
    if !reviewer.reviews.is_empty() {
        text.push_str("\n**Latest reviews**\n\n| Command | Result | Why |\n| - | - | - |\n");
        for review in &reviewer.reviews {
            let line = cell(&plain(&review.line));
            let result = match review.result {
                ReviewResult::Allow => "ran",
                ReviewResult::Flag => "flagged",
                _ => "no answer",
            };
            let mut why = review
                .reason
                .as_deref()
                .map(|reason| cell(&plain(reason)))
                .unwrap_or_default();
            let said = answers(&review.answers);
            if !said.is_empty() {
                // A model often ends its reason as a sentence already.
                let gap = match why.chars().last() {
                    None => "",
                    Some('.' | '!' | '?') => " ",
                    Some(_) => ". ",
                };
                let _ = write!(why, "{gap}{said}");
            }
            let _ = writeln!(text, "| `{line}` | {result} | {why} |");
        }
    }
    text
}

/// The questions a review answered with yes, or for a decision model the highest
/// probabilities, which is what a cutoff is chosen by.
fn answers(answers: &[ReviewAnswer]) -> String {
    const SHOWN: usize = 3;
    let mut scored: Vec<_> = answers
        .iter()
        .filter_map(|answer| Some((answer, answer.probability?)))
        .collect();
    scored.sort_by(|(_, one), (_, other)| other.total_cmp(one));
    if !scored.is_empty() {
        let scored = scored.iter().take(SHOWN);
        let shown: Vec<_> = scored
            .map(|(answer, probability)| format!("`{}` {probability:.2}", cell(&answer.id)))
            .collect();
        return shown.join(", ");
    }
    let yes: Vec<_> = answers
        .iter()
        .filter(|answer| answer.yes)
        .map(|answer| format!("`{}`", cell(&answer.id)))
        .collect();
    if yes.is_empty() {
        String::new()
    } else {
        format!("Yes to {}", yes.join(", "))
    }
}

/// A pattern as `/permissions forget` takes it, with how a file is used before it.
fn spelled(pattern: &PermissionPattern) -> String {
    let glob = cell(&plain(&pattern.pattern));
    match pattern.access {
        None => format!("`{glob}`"),
        Some(PermissionAccess::Read) => format!("reading `{glob}`"),
        Some(_) => format!("writing `{glob}`"),
    }
}

fn reruns_markdown(report: ApprovalReport, approvals: &[ApprovalRecord]) -> String {
    let mut text = String::from("| | |\n| - | - |\n");
    let asked = if report.asks {
        "you"
    } else {
        "the headless policy"
    };
    let _ = writeln!(text, "| A refused command asks | {asked} |");
    let _ = writeln!(text, "| Headless policy | `{}` |", report.headless.as_str());
    let roots = if report.roots.is_empty() {
        "none".to_owned()
    } else {
        report
            .roots
            .iter()
            .map(|root| format!("`{}`", root.display()))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let _ = writeln!(text, "| Headless write roots | {roots} |");
    let hosts = if report.hosts.is_empty() {
        "none".to_owned()
    } else {
        report
            .hosts
            .iter()
            .map(|host| format!("`{host}`"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let _ = writeln!(text, "| Headless hosts | {hosts} |");
    let mut granted = 0;
    for record in approvals {
        let by = match record.resolution {
            Some((ApprovalDecision::Deny, _)) | None => continue,
            Some((_, ApprovalBy::User)) => "you",
            Some((_, ApprovalBy::Policy)) => "policy",
            Some((_, ApprovalBy::Hook)) => "hook",
            _ => "unknown",
        };
        granted += 1;
        let extent = match (&record.resolution, &record.detail.grant) {
            (Some((ApprovalDecision::AllowOnce, _)), Some(grant)) => {
                let mut parts: Vec<String> = grant
                    .write
                    .iter()
                    .map(|path| format!("write {path}"))
                    .collect();
                match &grant.network {
                    Some(NetworkGrant::Open) => parts.push("network access".to_owned()),
                    Some(NetworkGrant::Hosts(hosts)) => {
                        parts.extend(hosts.iter().map(|host| format!("connect to {host}")));
                    }
                    None => {}
                    _ => {}
                }
                parts.join(", ")
            }
            _ => "no sandbox".to_owned(),
        };
        let _ = writeln!(text, "| Granted by {by}, one run | {} |", plain(&extent));
    }
    if granted == 0 {
        let _ = writeln!(text, "| Granted this session | nothing |");
    }
    text
}

#[cfg(test)]
mod tests;
