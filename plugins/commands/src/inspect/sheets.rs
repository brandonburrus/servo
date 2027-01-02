//! What is behind a row: its details, its records, and what the model was sent.

use serde_json::Value;
use servo_agent_plugin_sdk::{
    ApprovalDecision, AssistantBlock, COMPACTION_PURPOSE, ContentPart, EventPayload, InspectedStep,
    Message, PERMISSIONS_ID, PagePart, PromptSection, QuestionOutcome, REVIEW_PURPOSE,
    ReviewResult, Role, SentRequest, Sheet, StepKind, ToolDefinition, hook_words, is_late_answer,
    prompt_shares, protocol::ExecOutcome,
};

use super::aside;
use super::beside::{blocked_details, called_details, calls, hooks, refused_by};
use super::book::{AGENT, Book, Log, leads, ran as made_by};
use super::compaction::{self, Unsent};
use super::figures::{Figures, Span, Spent, count, covered, many, money, share, time, tokens};
use super::message;
use super::permissions::{asked_because, decided, ran_because, reviewed, who};
use super::words::{Outcome, asked_reviewer, ended, failure, first, said, told};

/// How many steps a list of the slowest or the most expensive names.
const TOP: usize = 3;
/// How many other runs of the same command are listed.
const SAME: usize = 12;

impl Book {
    pub(super) fn details(&self, row: usize) -> Vec<PagePart> {
        let Some((log, step)) = self.step(row) else {
            return Vec::new();
        };
        let mut parts = self.gone(log, step).unwrap_or_default();
        parts.extend(self.kept(row, log, step));
        parts
    }

    /// What there is to say of the step, whether or not the model still gets it.
    fn kept(&self, row: usize, log: &Log, step: &InspectedStep) -> Vec<PagePart> {
        match step.kind {
            StepKind::Session => self.whole_details(row, log, step),
            StepKind::SystemPrompt => self.prompt_details(step),
            StepKind::Tools => tools_details(step),
            StepKind::Message => self.message_details(row, log, step),
            StepKind::Agent => self.agent_details(step),
            StepKind::Command | StepKind::Shell => {
                let mut parts = self.command_details(row, step);
                self.costs(&mut parts, row, log, step);
                parts
            }
            StepKind::Compaction => {
                let mut parts = self.compaction_details(row, step);
                parts.extend(aside::summarizers(log, step));
                self.costs(&mut parts, row, log, step);
                parts
            }
            StepKind::Thinking | StepKind::Reply => {
                let mut parts = vec![PagePart::text(step.text.clone())];
                if cut_off(step) {
                    parts.push(PagePart::note("It was interrupted here"));
                }
                parts.extend(hooks(step));
                self.costs(&mut parts, row, log, step);
                parts
            }
            StepKind::End => {
                let mut parts = self.ending_details(row, log, step);
                parts.extend(hooks(step));
                self.costs(&mut parts, row, log, step);
                parts
            }
            _ => {
                if let Some(unsent) = Unsent::of(step) {
                    return self.unsent_details(row, log, step, &unsent);
                }
                let asides = aside::details(log, step);
                if !asides.is_empty() {
                    let mut parts = asides;
                    self.costs(&mut parts, row, log, step);
                    return parts;
                }
                // What it is called stands over it.
                let mut parts = Vec::new();
                let reviews = step.events.iter();
                parts.extend(reviews.flat_map(|event| reviewed(&event.payload, true)));
                parts.extend(own_records(step));
                self.costs(&mut parts, row, log, step);
                parts
            }
        }
    }

    fn whole_details(&self, row: usize, log: &Log, step: &InspectedStep) -> Vec<PagePart> {
        let index = self.places[row].0;
        let mut parts = Vec::new();
        parts.extend(problem(log));
        let (sum, took) = self.total(index);
        let own = covered(log.spans.clone());
        if !log.below.is_empty() {
            self.timeline(&mut parts, index);
        }
        parts.push(PagePart::heading_with("Time", time(took), Role::Prose));
        time_bars(&mut parts, &log.own, own, took);
        if took > own {
            let only = took - own;
            parts.push(bar("Only agents working", only, took, AGENT));
        }

        parts.push(cost_heading(&sum));
        if log.below.is_empty() {
            cost_fields(&mut parts, "Model", &sum);
        } else {
            let requests = |sum: &Figures| {
                let spent = sum.spent();
                let asked = many(spent.requests, "request");
                match spent.money() {
                    Some(money) => format!("{money} for {asked}"),
                    None if spent.requests == 0 => "Nothing yet".to_owned(),
                    None => format!("Unknown for {asked}"),
                }
            };
            let own_name = if index == 0 {
                "This session"
            } else {
                "This agent"
            };
            parts.push(PagePart::field(own_name, requests(&log.own)));
            for below in &log.below {
                let agent = &self.logs[*below];
                let spent = match agent.unread {
                    Some(_) if agent.steps.is_empty() => "Unknown".to_owned(),
                    _ => requests(&agent.own),
                };
                parts.push(PagePart::field(&agent.label, spent));
            }
            if !sum.review.is_none() {
                parts.push(PagePart::field("Reviews in it", for_requests(&sum.review)));
            }
            if !sum.compact.is_none() {
                parts.push(PagePart::field(
                    "Compacting in it",
                    for_requests(&sum.compact),
                ));
            }
            token_fields(&mut parts, &sum.spent());
        }
        self.leaders(&mut parts, index);

        parts.push(PagePart::heading("Session"));
        if !step.clock.is_empty() {
            parts.push(PagePart::field("Started", step.clock.as_str()));
        }
        for event in &step.events {
            match &event.payload {
                EventPayload::SessionCreated {
                    session_id,
                    cwd,
                    model,
                    provider,
                    executor,
                    servo_version,
                    forked_from,
                    handed_off_from,
                    ..
                } => {
                    parts.push(PagePart::field(
                        "Model",
                        self.names.text(&format!("{provider}/{model}")),
                    ));
                    parts.push(PagePart::field("Folder", cwd.as_str()));
                    parts.push(PagePart::field("Sandbox", executor.as_str()));
                    parts.push(PagePart::field("Servo", servo_version.as_str()));
                    parts.push(PagePart::field("Session", session_id.to_string()));
                    if forked_from.is_some() {
                        parts.push(PagePart::field("Began as", "a fork of another session"));
                    }
                    if let Some(from) = handed_off_from {
                        // One that was deleted has only its id left.
                        let title = self.handoffs.from.clone();
                        let from = title.unwrap_or_else(|| from.to_string());
                        parts.push(PagePart::field("Handed off from", from));
                    }
                }
                EventPayload::SessionRenamed { title, .. } => {
                    parts.push(PagePart::field("Name", title.as_str()));
                }
                _ => {}
            }
        }
        if index == 0 {
            for to in &self.handoffs.to {
                parts.push(PagePart::field("Handed off to", to.as_str()));
            }
        }
        parts
    }

    /// When the log `index` and its agents worked, one bar each on the same line of time.
    fn timeline(&self, parts: &mut Vec<PagePart>, index: usize) {
        let logs = std::iter::once(&index).chain(&self.logs[index].below);
        let logs: Vec<&Log> = logs.map(|log| &self.logs[*log]).collect();
        let all = || logs.iter().flat_map(|log| log.spans.iter());
        let (Some(from), Some(to)) = (
            all().map(|(from, _)| *from).min(),
            all().map(|(_, to)| *to).max(),
        ) else {
            return;
        };
        parts.push(PagePart::heading("Who worked when"));
        for (at, log) in logs.iter().enumerate() {
            if log.spans.is_empty() {
                continue;
            }
            let place = |(begins, ends): &Span| {
                let begin = share(begins - from, to - from);
                (begin, share(ends - from, to - from) - begin)
            };
            parts.push(PagePart::Bar {
                name: match at {
                    0 if index == 0 => "This session".to_owned(),
                    0 => "This agent".to_owned(),
                    _ => log.label.clone(),
                },
                fill: log.spans.iter().map(place).collect(),
                value: time(covered(log.spans.clone())),
                tone: match at {
                    0 => Role::Accent,
                    _ => AGENT,
                },
            });
        }
    }

    /// The steps that took and cost the most, each a way to it.
    fn leaders(&self, parts: &mut Vec<PagePart>, index: usize) {
        let steps: Vec<usize> = self
            .inside(index)
            .filter(|row| {
                self.step(*row).is_some_and(|(_, step)| {
                    !matches!(
                        step.kind,
                        StepKind::Session | StepKind::Message | StepKind::Agent
                    )
                })
            })
            .collect();
        let mut top = |name: &str, value: &dyn Fn(usize) -> u128, say: &dyn Fn(usize) -> String| {
            let mut most: Vec<usize> = steps
                .iter()
                .copied()
                .filter(|row| value(*row) > 0)
                .collect();
            most.sort_by_key(|row| std::cmp::Reverse(value(*row)));
            if most.is_empty() {
                return;
            }
            parts.push(PagePart::heading(name));
            for row in most.into_iter().take(TOP) {
                let label = match self.places[row].0 {
                    log if log == index => self.label(row),
                    log => format!("{}: {}", self.logs[log].label, self.label(row)),
                };
                parts.push(link(format!("{:>7}  {label}", say(row)), row));
            }
        };
        top(
            "Slowest steps",
            &|row| u128::from(self.figures[row].ms()),
            &|row| time(self.figures[row].ms()),
        );
        top(
            "Most expensive steps",
            &|row| self.figures[row].spent().cost,
            &|row| money(self.figures[row].spent().cost),
        );
    }

    /// What the list says of `row`.
    pub(super) fn label(&self, row: usize) -> String {
        let Some((log, step)) = self.step(row) else {
            return String::new();
        };
        match step.kind {
            StepKind::Session => "Whole session".to_owned(),
            StepKind::SystemPrompt => "System prompt".to_owned(),
            StepKind::Tools => "Tool definitions".to_owned(),
            StepKind::Agent => step.agent.map_or_else(
                || "Agent".to_owned(),
                |agent| format!("Agent {}", self.logs[agent + 1].label),
            ),
            StepKind::Message => said(step, false, |id| self.called(log, id)).text,
            StepKind::End => self.ending(row).0,
            StepKind::Event => match Unsent::of(step) {
                Some(unsent) => self.unsent(row, &unsent),
                None => told(step, &self.names).text,
            },
            StepKind::Compaction => self.compacted(row, step),
            _ => first(&step.text),
        }
    }

    fn prompt_details(&self, step: &InspectedStep) -> Vec<PagePart> {
        let mut parts = vec![
            PagePart::field("Sent", sent_with(step.requests)),
            PagePart::field("Size", tokens(step.text.len())),
        ];
        let named = self.prompt.as_ref().filter(|now| now.text == step.text);
        let sections = named.map(|now| now.sections.as_slice()).unwrap_or_default();
        for (id, text) in PromptSection::pieces(&step.text, sections) {
            parts.push(PagePart::heading(id.unwrap_or("Text")));
            parts.push(PagePart::text(text));
        }
        parts
    }

    fn message_details(&self, row: usize, log: &Log, step: &InspectedStep) -> Vec<PagePart> {
        let mut parts =
            message::details(step).unwrap_or_else(|| vec![PagePart::text(step.text.clone())]);
        for event in &step.events {
            match &event.payload {
                EventPayload::UserMessage { steered: true, .. }
                | EventPayload::OutsideMessage { steered: true, .. } => {
                    parts.push(PagePart::note("Sent while the agent was working"));
                }
                EventPayload::AgentReport { agents, .. } => {
                    for ended in agents {
                        if let Some((label, row)) = self.agent(log, &ended.id) {
                            parts.push(link(format!("Open agent {label} ›"), row));
                        }
                    }
                }
                _ => {}
            }
        }
        parts.extend(self.ended_early(row));
        parts.extend(hooks(step));
        let rows = self.turn(row);
        let sum = self.sum(&rows);
        let took = self.took(row);
        parts.push(PagePart::heading_with("Time", time(took), Role::Prose));
        time_bars(&mut parts, &sum, took, took);
        parts.push(cost_heading(&sum));
        cost_fields(&mut parts, "Model", &sum);
        let tally = self.tally(rows);
        if tally.commands > 0 {
            let mut said = many(tally.commands, "command");
            let bad = tally.failed + tally.refused + tally.blocked + tally.held;
            if bad > 0 {
                said = format!("{said}, {bad} with a problem");
            }
            parts.push(PagePart::field("Commands", said));
        }
        parts
    }

    fn agent_details(&self, step: &InspectedStep) -> Vec<PagePart> {
        let Some(index) = step.agent.map(|agent| agent + 1) else {
            return own_records(step).collect();
        };
        let log = &self.logs[index];
        let (sum, took) = self.total(index);
        let (state, tone, _) = ended(log.state);
        let mut after = format!(
            "after {}, {}",
            time(took),
            many(sum.spent().requests, "request")
        );
        if let Some(money) = sum.spent().money() {
            after = format!("{after}, {money}");
        }
        let mut parts = vec![PagePart::heading_with(state, after, tone)];
        parts.extend(problem(log));
        if !log.steps.is_empty() {
            parts.push(PagePart::key_hint("Enter opens everything it did"));
        }
        for event in &step.events {
            if let EventPayload::AgentQueued { spec, .. } = &event.payload {
                parts.push(PagePart::heading("Its task"));
                parts.push(PagePart::text(spec.task.clone()));
            }
        }
        let answer = log
            .steps
            .iter()
            .rev()
            .find(|step| step.kind == StepKind::Reply);
        if let Some(answer) = answer {
            parts.push(PagePart::heading("Its answer"));
            parts.push(PagePart::text(answer.text.clone()));
        }
        let bad: Vec<usize> = self
            .inside(index)
            .filter(|row| self.tally([*row]).problems() > 0)
            .collect();
        if !bad.is_empty() {
            parts.push(toned("Problems in it", Role::Warn));
            parts.extend(bad.into_iter().map(|row| self.result_link(row, "")));
        }
        let steps: Vec<PagePart> = log
            .steps
            .iter()
            .enumerate()
            .filter_map(|(at, step)| {
                let mark = match step.kind {
                    StepKind::Command => Outcome::of(step).mark(false).text,
                    StepKind::Reply => "●".to_owned(),
                    StepKind::Agent => "◇".to_owned(),
                    _ => return None,
                };
                let row = log.from + at;
                Some(link(format!("{mark} {}", self.label(row)), row))
            })
            .collect();
        if !steps.is_empty() {
            parts.push(PagePart::heading("Its steps"));
            parts.extend(steps);
        }
        parts
    }

    fn command_details(&self, row: usize, step: &InspectedStep) -> Vec<PagePart> {
        let mut parts = Vec::new();
        if let Some(line) = &self.lines[row] {
            parts.push(PagePart::Command { text: line.clone() });
        }
        let outcome = Outcome::of(step);
        match &outcome {
            Outcome::Worked(ran) => result(&mut parts, "Worked".to_owned(), ran, Role::User),
            Outcome::Job(ran, job) => {
                let said = format!("Went on as background job {job}");
                result(&mut parts, said, ran, Role::Dim);
            }
            Outcome::Failed(ran) => {
                let code = failure(ran);
                let said = match ran.timed_out {
                    true => code,
                    false => format!("Failed, {code}"),
                };
                result(&mut parts, said, ran, Role::Alert);
            }
            Outcome::Interrupted(ran) => {
                result(&mut parts, "Interrupted".to_owned(), ran, Role::Warn);
            }
            Outcome::Blocked | Outcome::Hooked | Outcome::Held | Outcome::Refused => {}
            Outcome::Waiting => parts.push(toned("It waits for your answer", Role::Warn)),
            Outcome::Open => parts.push(toned("It has no result yet", Role::Dim)),
            Outcome::NotRun => parts.push(toned("It was not run", Role::Dim)),
        }
        parts.extend(blocked_details(step));
        parts.extend(called_details(&calls(step, self.lines[row].as_deref())));
        let mut from = None;
        let mut judged = false;
        // Why Servo asked, until the answer that it stands under is known.
        let mut why = None;
        let mut flagged = false;
        let mut allowed = None;
        for (at, (event, record)) in step.events.iter().zip(&step.records).enumerate() {
            let mut answered = |parts: &mut Vec<PagePart>| {
                if let Some((asked, clock)) = from.take() {
                    let after = record
                        .at_ms
                        .zip(asked)
                        .map(|(to, from): (u64, u64)| to.saturating_sub(from));
                    parts.push(PagePart::field("Asked", clock));
                    parts.push(PagePart::field(
                        "Answered",
                        match after {
                            Some(after) => format!("{}, after {}", record.clock, time(after)),
                            None => record.clock.clone(),
                        },
                    ));
                }
            };
            match &event.payload {
                EventPayload::PermissionReviewed { result, .. } => {
                    // A script can call many commands, and one that ran is as it should be.
                    let within = step.events[..at]
                        .iter()
                        .any(|event| matches!(event.payload, EventPayload::ToolStarted { .. }));
                    if !(within && *result == ReviewResult::Allow) {
                        parts.extend(reviewed(&event.payload, matches!(outcome, Outcome::Held)));
                    }
                    flagged = *result != ReviewResult::Allow;
                    judged = true;
                }
                EventPayload::PermissionRequested {
                    items,
                    unreadable,
                    rerun,
                    ..
                } => {
                    why = asked_because(items, unreadable.as_deref(), *rerun, flagged);
                    from = Some((record.at_ms, record.clock.clone()));
                    judged = true;
                }
                EventPayload::ApprovalRequested { .. } => {
                    from = Some((record.at_ms, record.clock.clone()));
                    judged = true;
                }
                EventPayload::PermissionResolved {
                    answer, by, reason, ..
                } => {
                    parts.push(decided(*answer, *by));
                    parts.extend(why.take().map(PagePart::text));
                    parts.extend(reason.clone().map(PagePart::text));
                    answered(&mut parts);
                }
                EventPayload::ApprovalResolved { decision, by, .. } => {
                    let who = who(*by);
                    parts.push(match decision {
                        ApprovalDecision::AllowUnsandboxed => toned(
                            format!("{who} let it run again without the sandbox"),
                            Role::User,
                        ),
                        ApprovalDecision::AllowOnce => toned(
                            format!("{who} let it run again with more access"),
                            Role::User,
                        ),
                        _ => toned(format!("{who} kept it in the sandbox"), Role::Alert),
                    });
                    answered(&mut parts);
                }
                EventPayload::QuestionRequested { question, .. } => {
                    parts.push(PagePart::heading("It asked you"));
                    parts.push(PagePart::text(question.clone()));
                    from = Some((record.at_ms, record.clock.clone()));
                }
                EventPayload::QuestionResolved { outcome, .. } => {
                    answered(&mut parts);
                    if *outcome != QuestionOutcome::Answered {
                        parts.push(PagePart::note("You did not answer it"));
                    }
                }
                EventPayload::ToolStarted { allowed: by, .. } => allowed = Some(by.as_ref()),
                EventPayload::ToolVetoed { plugin, reason, .. } => {
                    judged = true;
                    if matches!(outcome, Outcome::Hooked)
                        && let Some((hook, took, _)) = refused_by(step)
                    {
                        parts.push(toned("A hook said no", Role::Alert));
                        parts.push(PagePart::field(
                            "Hook",
                            format!("{hook}, before the command, {}", time(took)),
                        ));
                    }
                    if matches!(outcome, Outcome::Blocked) {
                        parts.push(toned("Blocked, not run", Role::Warn));
                        parts.push(PagePart::field(
                            "By",
                            match plugin.as_str() {
                                PERMISSIONS_ID => "your permission settings".to_owned(),
                                plugin => format!("plugin {plugin}"),
                            },
                        ));
                    }
                    parts.push(PagePart::heading("What the agent was told"));
                    parts.push(PagePart::text(reason.clone()));
                }
                _ => {}
            }
        }
        parts.extend(why.map(PagePart::text));
        if let (false, Some(allowed)) = (judged, allowed) {
            parts.push(PagePart::heading("Permission"));
            parts.push(match allowed {
                Some(allowed) => PagePart::text(ran_because(allowed)),
                None => PagePart::note("The log does not say why it ran without a question"),
            });
        }
        parts.extend(hooks(step));
        self.repeats(&mut parts, row, judged || outcome.is_problem());
        parts
    }

    /// The other times the command at `row` came up, when some of them went wrong or were
    /// asked about.
    fn repeats(&self, parts: &mut Vec<PagePart>, row: usize, notable: bool) {
        let line = &self.lines[row];
        if line.is_none() {
            return;
        }
        let same: Vec<usize> = (0..self.lines.len())
            .filter(|at| self.lines[*at] == *line)
            .collect();
        if same.len() < 2 || !(notable || self.tally(same.iter().copied()).problems() > 0) {
            return;
        }
        parts.push(PagePart::heading("The same command in this session"));
        // The ones around this one, when there are many.
        let at = same.iter().position(|other| *other == row).unwrap_or(0);
        let from = at
            .saturating_sub(SAME / 2)
            .min(same.len().saturating_sub(SAME));
        for other in same.iter().skip(from).take(SAME) {
            let this = if *other == row { "  (this one)" } else { "" };
            parts.push(self.result_link(*other, this));
        }
    }

    /// A way to `row` that says when it was and how it came out.
    fn result_link(&self, row: usize, after: &str) -> PagePart {
        let Some((_, step)) = self.step(row) else {
            return PagePart::note("");
        };
        let came = match step.kind {
            StepKind::Command | StepKind::Shell => Outcome::of(step).cell().text,
            _ => String::new(),
        };
        let label = self.label(row);
        link(format!("{}  {came:<11}  {label}{after}", step.clock), row)
    }

    /// What the step took and cost, and where to read what the model was sent for it.
    fn costs(&self, parts: &mut Vec<PagePart>, row: usize, log: &Log, step: &InspectedStep) {
        let own = &self.figures[row];
        let at = row - log.from;
        let mut lines = Vec::new();
        let mut asked = None;
        for event in &step.events {
            match &event.payload {
                EventPayload::ModelRequest { model, .. } => asked = Some(model),
                EventPayload::ModelResponse {
                    usage,
                    latency_ms,
                    served,
                    ..
                } => {
                    let model = served
                        .as_ref()
                        .and_then(|served| served.model.as_ref())
                        .or(asked);
                    let took = format!("answered in {}", time(*latency_ms));
                    lines.push(PagePart::field(
                        "Model",
                        match model {
                            Some(model) => format!("{model}, {took}"),
                            None => took,
                        },
                    ));
                    // Those of the whole reply, which its first step is charged for.
                    let first = (0..=at).rev().find(|at| leads(&log.steps, *at));
                    let whole = first.map_or(*own, |at| self.figures[log.from + at]);
                    token_fields(&mut lines, &whole.model);
                    if let Some(thought) = usage.reasoning_tokens.filter(|thought| *thought > 0) {
                        lines.push(PagePart::field("Thinking", many(thought, "token")));
                    }
                    lines.push(PagePart::field("Cost", money_or_unknown(&whole.model)));
                    if self.is_for_app {
                        room_fields(
                            &mut lines,
                            log,
                            at,
                            usage.input_tokens + usage.output_tokens,
                        );
                    }
                    let of = log
                        .steps
                        .iter()
                        .filter(|other| {
                            other.request == step.request && other.kind != StepKind::Event
                        })
                        .count();
                    if of > 1 {
                        lines.push(PagePart::note(format!(
                            "One request made {of} steps, so they share these figures"
                        )));
                    }
                }
                EventPayload::ModelSideRequest { purpose, model, .. }
                    if ![REVIEW_PURPOSE, COMPACTION_PURPOSE].contains(&purpose.as_str()) =>
                {
                    lines.push(PagePart::field(
                        "Model",
                        format!("{model}, answered in {}", time(own.model_ms)),
                    ));
                    token_fields(&mut lines, &own.model);
                    lines.push(PagePart::field("Cost", money_or_unknown(&own.model)));
                }
                EventPayload::ModelUnfinished { model, .. } if own.model.requests == 0 => {
                    lines.push(PagePart::field("Model", model.as_str()));
                    token_fields(&mut lines, &own.model);
                    lines.push(PagePart::field("Cost", money_or_unknown(&own.model)));
                }
                EventPayload::ToolFinished { outcome, cwd, .. } => {
                    ran(&mut lines, step, outcome);
                    if let Some(cwd) = cwd {
                        lines.push(PagePart::field("Folder", cwd.as_str()));
                    }
                }
                EventPayload::ShellFinished { outcome, .. } => ran(&mut lines, step, outcome),
                _ => {}
            }
        }
        if let Some(asked) = compaction::asked(step, own.compact_ms, &self.names) {
            lines.push(asked);
            token_fields(&mut lines, &own.compact);
            lines.push(PagePart::field("Cost", money_or_unknown(&own.compact)));
        }
        if !own.review.is_none() {
            let mut said = format!(
                "{}, {} tokens",
                time(own.review_ms),
                grouped(own.review.input + own.review.output)
            );
            if let Some(money) = own.review.money() {
                said = format!("{said}, {money}");
            }
            lines.push(PagePart::field("Review", said));
        }
        if own.wait_ms > 0 {
            lines.push(PagePart::field("Your answer", time(own.wait_ms)));
        }
        if !lines.is_empty() {
            parts.push(PagePart::heading("Cost and time"));
            if !step.clock.is_empty() {
                parts.push(PagePart::field("Started", step.clock.as_str()));
            }
            parts.append(&mut lines);
        }
        let sent = [
            (
                step.request.is_some(),
                "To the model: system prompt, tools, and every message ›",
                Sheet::Request,
            ),
            (
                asked_reviewer(step).next().is_some(),
                "To the reviewer: the command and what it could see ›",
                Sheet::Review,
            ),
        ];
        if sent.iter().any(|(is, ..)| *is) {
            parts.push(PagePart::heading("What was sent"));
        }
        for (_, text, sheet) in sent.into_iter().filter(|(is, ..)| *is) {
            parts.push(PagePart::Link {
                text: text.to_owned(),
                row: None,
                sheet: Some(sheet),
            });
        }
    }

    pub(super) fn records(&self, row: usize) -> Vec<PagePart> {
        let Some((log, step)) = self.step(row) else {
            return Vec::new();
        };
        let mut parts: Vec<PagePart> = problem(log).into_iter().collect();
        let rows: Vec<usize> = match step.kind {
            StepKind::Session => (log.from..log.from + log.steps.len()).collect(),
            StepKind::Message => self.turn(row),
            _ => Vec::new(),
        };
        if rows.len() > 1 {
            let mut listed = std::collections::BTreeMap::new();
            for row in rows {
                let step = &log.steps[row - log.from];
                for record in &step.records {
                    listed.entry(record.seq).or_insert((record, row));
                }
            }
            parts.push(PagePart::note(format!(
                "{}. Pick one to open its step.",
                many(listed.len() as u64, "record")
            )));
            for (seq, (record, row)) in listed {
                parts.push(PagePart::Link {
                    text: format!(
                        "{seq:>4}  {}  {:<22}  {}",
                        record.clock,
                        record.kind,
                        self.label(row)
                    ),
                    row: Some(row),
                    sheet: Some(Sheet::Records),
                });
            }
        }
        parts.extend(all_records(step));
        parts
    }

    /// The request that the step at `row` came of.
    fn sent(&self, row: usize) -> Option<(&Log, Result<SentRequest, String>)> {
        let (log, step) = self.step(row)?;
        let sent = log.sent.read(step.request?);
        Some((log, sent.map_err(|error| error.to_string())))
    }

    pub(super) fn body(&self, row: usize) -> Vec<PagePart> {
        let sent = match self.sent(row) {
            None => return Vec::new(),
            Some((_, Err(why))) => return vec![PagePart::note(why)],
            Some((_, Ok(sent))) => sent,
        };
        match sent.body {
            Some(body) => vec![
                PagePart::note(format!(
                    "The exact body, {} bytes. It was built again from the log, and it matches the hash that was recorded when it was sent.",
                    body.len()
                )),
                PagePart::Output { text: body },
            ],
            None => vec![PagePart::note(unverified(&sent))],
        }
    }

    pub(super) fn request(&self, row: usize) -> Vec<PagePart> {
        let (log, sent) = match self.sent(row) {
            None => return Vec::new(),
            Some((_, Err(why))) => return vec![PagePart::note(why)],
            Some((log, Ok(sent))) => (log, sent),
        };
        let mut parts = Vec::new();
        let mut asked: Vec<u64> = log.steps.iter().filter_map(|step| step.request).collect();
        asked.dedup();
        let number = asked.iter().position(|seq| *seq == sent.seq).unwrap_or(0) + 1;
        parts.push(PagePart::field(
            "Request",
            format!(
                "{number} of {}, to {}/{}",
                asked.len(),
                sent.provider,
                sent.model
            ),
        ));
        if sent.attempt > 1 {
            parts.push(PagePart::field("Try", sent.attempt.to_string()));
        }
        let settings: Vec<String> = sent
            .settings
            .iter()
            .map(|(name, value)| match value {
                Value::String(text) => format!("{name} {text}"),
                other => format!("{name} {other}"),
            })
            .collect();
        if !settings.is_empty() {
            parts.push(PagePart::field("Settings", settings.join(", ")));
        }
        parts.push(match sent.body {
            Some(_) => PagePart::field("Checked", "matches the hash recorded when it was sent"),
            None => PagePart::Field {
                name: "Checked".to_owned(),
                value: "could not be confirmed, and the exact body says why".to_owned(),
                tone: Role::Warn,
            },
        });
        if sent.rewritten {
            parts.push(PagePart::note(
                "A plugin changed the messages before they were sent",
            ));
        }

        let sizes: Vec<usize> = sent.messages.iter().map(size).collect();
        let known = |at: usize| at < sent.earlier || sent.again.contains(&at);
        let sum = |has: bool| -> usize {
            let sizes = sizes.iter().enumerate();
            sizes
                .filter(|(at, _)| known(*at) == has)
                .map(|(_, size)| size)
                .sum()
        };
        let tools: usize = sent.tools.iter().map(tool_size).sum();
        let pieces = PromptSection::pieces(&sent.system_prompt, &sent.sections).into_iter();
        let mut shares: Vec<_> =
            prompt_shares(pieces.map(|(id, text)| (id.unwrap_or_default(), text.len(), text)))
                .into_iter()
                .map(|(name, bytes)| (name, bytes, Role::Steer))
                .collect();
        let tools = ("Tool definitions".to_owned(), tools, Role::Steer);
        shares.insert(shares.len().min(1), tools);
        shares.extend([
            ("Earlier messages".to_owned(), sum(true), Role::Faint),
            ("New messages".to_owned(), sum(false), Role::Accent),
        ]);
        let whole: usize = shares.iter().map(|(_, size, _)| size).sum();
        parts.push(PagePart::heading_with("Size", tokens(whole), Role::Prose));
        for (name, size, tone) in shares {
            if size > 0 {
                parts.push(PagePart::Bar {
                    name,
                    fill: vec![(0, share(size as u64, whole as u64))],
                    value: tokens(size).trim_end_matches(" tokens").to_owned(),
                    tone,
                });
            }
        }

        parts.push(PagePart::heading("Everything in it"));
        // The first request of a session is new from the first word.
        let first_one = number == 1;
        let prompt = vec![PagePart::text(sent.system_prompt.clone())];
        parts.push(fold(
            "System prompt".to_owned(),
            &sent.system_prompt,
            sent.system_prompt.len(),
            first_one,
            prompt,
        ));
        for tool in &sent.tools {
            parts.push(fold(
                format!("Tool definition: {}", tool.function.name),
                &tool.function.description,
                tool_size(tool),
                first_one,
                tool_parts(tool),
            ));
        }
        // Those that the request before had, in a row, are behind one line.
        let mut at = 0;
        while at < sent.messages.len() {
            let same =
                |other: &usize| known(*other) && (*other < sent.earlier) == (at < sent.earlier);
            let run = match known(at) {
                true => (at..sent.messages.len()).take_while(same).count(),
                false => 1,
            };
            let mut messages: Vec<PagePart> = (at..at + run)
                .map(|at| self.message(log, at + 1, &sent.messages[at], !known(at)))
                .collect();
            if known(at) {
                let after = at
                    .checked_sub(1)
                    .and_then(|at| self.summary_of(log, &sent.messages[at]));
                let preview = match (at < sent.earlier, after) {
                    (true, _) => "the same as in the request before",
                    (_, Some(_)) => "sent before too, and now after the summary",
                    _ => "sent before too, and now after what changed",
                };
                messages = vec![PagePart::Fold {
                    name: many(run as u64, "earlier message"),
                    preview: preview.to_owned(),
                    size: tokens(sizes[at..at + run].iter().sum()),
                    new: false,
                    open: false,
                    parts: messages,
                }];
            }
            parts.append(&mut messages);
            at += run;
        }
        parts
    }

    /// One message of a request, as a part that opens.
    fn message(&self, log: &Log, number: usize, message: &Message, new: bool) -> PagePart {
        let mut parts = Vec::new();
        let mut preview = String::new();
        let who = match message {
            Message::User { content, .. } => {
                contents(&mut parts, content);
                self.summary_of(log, message)
                    .unwrap_or_else(|| "You".to_owned())
            }
            Message::Outside { content, from, .. } => {
                contents(&mut parts, content);
                format!("From {from}")
            }
            Message::Developer { content, .. } => {
                parts.push(PagePart::text(content.clone()));
                "Servo".to_owned()
            }
            Message::Report { content, .. } => {
                let hook = hook_words(content);
                parts.push(PagePart::text(
                    hook.map_or(content.as_str(), |(_, words)| words).to_owned(),
                ));
                match hook {
                    Some((name, _)) => format!("Hook {name}"),
                    None if is_late_answer(content) => "Your answer".to_owned(),
                    None => "Agent's answer".to_owned(),
                }
            }
            Message::Assistant { blocks, .. } => {
                for block in blocks {
                    match block {
                        AssistantBlock::Reasoning(thought) if !thought.text.is_empty() => {
                            parts.push(PagePart::Output {
                                text: format!("Thinking: {}", thought.text),
                            });
                        }
                        AssistantBlock::Text(said) => {
                            parts.push(PagePart::text(said.text.clone()));
                        }
                        AssistantBlock::ToolCall(call) => {
                            let asked: Value =
                                serde_json::from_str(&call.arguments_raw).unwrap_or_default();
                            let field = |name| asked.get(name).and_then(Value::as_str);
                            let line = field("command").unwrap_or(&call.arguments_raw);
                            parts.push(PagePart::Command {
                                text: line.to_owned(),
                            });
                            if let Some(says) = field("description") {
                                parts.push(PagePart::note(format!("description: {says}")));
                            }
                        }
                        _ => {}
                    }
                }
                "The agent".to_owned()
            }
            Message::Tool {
                tool_call_id,
                content,
                ..
            } => {
                contents(&mut parts, content);
                let made = log
                    .steps
                    .iter()
                    .find(|step| made_by(step, tool_call_id.as_str()));
                match made {
                    Some(step) => format!("Result of: {}", first(&step.text)),
                    None => "Result of a command".to_owned(),
                }
            }
            _ => "Message".to_owned(),
        };
        for part in &parts {
            if let PagePart::Text { text, .. }
            | PagePart::Output { text }
            | PagePart::Command { text } = part
            {
                preview.push_str(&first(text));
                preview.push(' ');
            }
        }
        fold(
            format!("{number} {who}"),
            &preview,
            size(message),
            new,
            parts,
        )
    }
}

pub(super) fn fold(
    name: String,
    preview: &str,
    size: usize,
    new: bool,
    parts: Vec<PagePart>,
) -> PagePart {
    PagePart::Fold {
        name,
        preview: preview
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(200)
            .collect(),
        size: tokens(size),
        new,
        open: new,
        parts,
    }
}

/// What a message says, with the name of each file where it stands.
pub(super) fn contents(parts: &mut Vec<PagePart>, content: &[ContentPart]) {
    for part in content {
        parts.push(match part {
            ContentPart::Text { text } => PagePart::text(text.clone()),
            ContentPart::Image { name, .. } => {
                PagePart::note(format!("[{}]", name.as_deref().unwrap_or("image")))
            }
            ContentPart::Document { name, .. } | ContentPart::Audio { name, .. } => {
                PagePart::note(format!("[{name}]"))
            }
            _ => PagePart::note("[file]"),
        });
    }
}

/// About how many bytes `message` is of a request.
fn size(message: &Message) -> usize {
    serde_json::to_vec(message).map_or(0, |bytes| bytes.len())
}

fn tool_size(tool: &ToolDefinition) -> usize {
    serde_json::to_vec(tool).map_or(0, |bytes| bytes.len())
}

fn unverified(sent: &SentRequest) -> String {
    let why = sent.unverified.as_deref();
    let why = why.unwrap_or("nothing says why");
    format!("The exact body could not be built again from the log: {why}")
}

fn tools_details(step: &InspectedStep) -> Vec<PagePart> {
    let mut parts = vec![
        PagePart::field("Sent", sent_with(step.requests)),
        PagePart::field("Size", tokens(step.text.len())),
    ];
    match serde_json::from_str::<Vec<ToolDefinition>>(&step.text) {
        Ok(tools) => parts.extend(tools.iter().flat_map(|tool| {
            std::iter::once(PagePart::heading(tool.function.name.clone())).chain(tool_parts(tool))
        })),
        Err(_) => parts.push(PagePart::note(step.text.clone())),
    }
    parts
}

/// What a tool says it does, each of its arguments, and the whole of it as it is sent.
fn tool_parts(tool: &ToolDefinition) -> Vec<PagePart> {
    let schema = &tool.function.parameters;
    let mut parts = vec![PagePart::text(tool.function.description.clone())];
    let required = schema.get("required").and_then(Value::as_array);
    let arguments = schema.get("properties").and_then(Value::as_object);
    for (name, argument) in arguments.into_iter().flatten() {
        let kind = argument.get("type").and_then(Value::as_str);
        let must = required.is_some_and(|all| all.iter().any(|one| one == name));
        let must = if must { "required" } else { "optional" };
        parts.push(PagePart::heading_with(
            name.clone(),
            match kind {
                Some(kind) => format!("{kind}, {must}"),
                None => must.to_owned(),
            },
            Role::Prose,
        ));
        if let Some(says) = argument.get("description").and_then(Value::as_str) {
            parts.push(PagePart::text(says));
        }
    }
    parts.push(PagePart::heading("As sent, in JSON"));
    parts.push(PagePart::Output {
        text: serde_json::to_string_pretty(tool).unwrap_or_default(),
    });
    parts
}

fn sent_with(requests: usize) -> String {
    match requests {
        0 => "with no request yet".to_owned(),
        1 => "with 1 request".to_owned(),
        _ => format!("with {requests} requests, unchanged"),
    }
}

/// What a command printed, under how it came out.
fn result(parts: &mut Vec<PagePart>, said: String, ran: &ExecOutcome, tone: Role) {
    let note = format!("{said}, {}", time(ran.duration_ms));
    parts.push(PagePart::heading_with("Result", note, tone));
    if ran.binary {
        parts.push(PagePart::note(format!(
            "{} of binary output",
            many(ran.output_bytes, "byte")
        )));
    } else if ran.output_bytes == 0 {
        parts.push(PagePart::note("No output"));
    } else {
        parts.push(PagePart::Output {
            text: ran.output_inline.trim_end_matches('\n').to_owned(),
        });
    }
    if let Some(path) = &ran.output_path {
        parts.push(PagePart::field("All of it", path.as_str()));
    }
}

/// How full the context was after the reply that made the step `at`, which used `after`
/// tokens, and how much of that came since the reply before it. A compaction between them
/// leaves nothing to compare.
fn room_fields(lines: &mut Vec<PagePart>, log: &Log, at: usize, after: u64) {
    let own = log.steps[at].request;
    let before = log.steps[..at]
        .iter()
        .rev()
        .take_while(|step| step.kind != StepKind::Compaction)
        .filter(|step| step.request != own)
        .find_map(|step| {
            step.events.iter().find_map(|event| match &event.payload {
                EventPayload::ModelResponse { usage, .. } => {
                    Some(usage.input_tokens + usage.output_tokens)
                }
                _ => None,
            })
        });
    lines.push(PagePart::field("Context after", count(after)));
    if let Some(added) = before.and_then(|before| after.checked_sub(before)) {
        lines.push(PagePart::field("Added", count(added)));
    }
}

/// How long the command of `step` ran, and how much it printed.
fn ran(lines: &mut Vec<PagePart>, step: &InspectedStep, ran: &ExecOutcome) {
    let allowed = step.events.iter().find_map(|event| match &event.payload {
        EventPayload::ToolStarted { timeout_s, .. }
        | EventPayload::ShellStarted { timeout_s, .. } => Some(*timeout_s),
        _ => None,
    });
    let took = time(ran.duration_ms);
    lines.push(PagePart::field(
        "Ran for",
        match allowed {
            Some(allowed) if allowed > 0 => format!("{took}, of {allowed}s allowed"),
            _ => took,
        },
    ));
    if ran.output_bytes > 0 {
        let printed = format!(
            "{}, {}",
            many(ran.output_lines, "line"),
            many(ran.output_bytes, "byte")
        );
        lines.push(PagePart::field("Output", printed));
    }
}

pub(super) fn cut_off(step: &InspectedStep) -> bool {
    step.events.iter().any(|event| {
        matches!(
            event.payload,
            EventPayload::ModelResponse {
                interrupted: true,
                ..
            }
        )
    })
}

/// The records of an event that nothing else on the page tells of, laid out.
fn own_records(step: &InspectedStep) -> impl Iterator<Item = PagePart> + '_ {
    all_records(step).filter(
        |part| !matches!(part, PagePart::Record { kind, .. } if kind.as_str() == "model.request"),
    )
}

fn all_records(step: &InspectedStep) -> impl Iterator<Item = PagePart> + '_ {
    step.records.iter().map(|record| PagePart::Record {
        seq: record.seq,
        kind: record.kind.clone(),
        clock: record.clock.clone(),
        json: record.json.as_deref().map(str::to_owned),
    })
}

/// What is wrong with the log, so that a line it lacks is not taken for one that was never
/// written.
fn problem(log: &Log) -> Option<PagePart> {
    let why = log.unread.as_ref()?;
    Some(PagePart::text(format!("Problem with the log: {why}")))
}

pub(super) fn toned(text: impl Into<String>, tone: Role) -> PagePart {
    PagePart::Heading {
        text: text.into(),
        note: None,
        tone,
        counts: None,
    }
}

pub(super) fn link(text: String, row: usize) -> PagePart {
    PagePart::Link {
        text,
        row: Some(row),
        sheet: None,
    }
}

fn bar(name: &str, part: u64, whole: u64, tone: Role) -> PagePart {
    PagePart::Bar {
        name: name.to_owned(),
        fill: vec![(0, share(part, whole))],
        value: time(part),
        tone,
    }
}

/// Where the `own` time went, each as a share of `whole`.
fn time_bars(parts: &mut Vec<PagePart>, sum: &Figures, own: u64, whole: u64) {
    let rest = own.saturating_sub(sum.ms());
    for (name, part, tone) in [
        ("Model", sum.model_ms, Role::Accent),
        ("Reviews", sum.review_ms, Role::Steer),
        ("Compacting", sum.compact_ms, Role::Steer),
        ("Commands", sum.run_ms, Role::User),
        ("Waiting for you", sum.wait_ms, Role::Warn),
        ("Servo and the rest", rest, Role::Faint),
    ] {
        if part > 0 {
            parts.push(bar(name, part, whole, tone));
        }
    }
}

fn money_or_unknown(sum: &Spent) -> String {
    sum.money()
        .unwrap_or_else(|| "Unknown, because the model has no known price".to_owned())
}

fn cost_heading(sum: &Figures) -> PagePart {
    let spent = sum.spent();
    let cost = spent.money().unwrap_or_else(|| match spent.requests {
        0 => "nothing".to_owned(),
        _ => "Unknown".to_owned(),
    });
    PagePart::heading_with("Cost", cost, Role::Prose)
}

fn cost_fields(parts: &mut Vec<PagePart>, name: &str, sum: &Figures) {
    parts.push(PagePart::field(name, for_requests(&sum.model)));
    if !sum.review.is_none() {
        parts.push(PagePart::field("Reviews", for_requests(&sum.review)));
    }
    if !sum.compact.is_none() {
        parts.push(PagePart::field("Compacting", for_requests(&sum.compact)));
    }
    token_fields(parts, &sum.spent());
}

/// `$0.0013 for 3 requests`.
fn for_requests(spent: &Spent) -> String {
    let asked = many(spent.requests, "request");
    match spent.money() {
        Some(money) => format!("{money} for {asked}"),
        None => asked,
    }
}

fn token_fields(parts: &mut Vec<PagePart>, sum: &Spent) {
    if sum.is_none() {
        return;
    }
    let input = grouped(sum.input);
    parts.push(PagePart::field(
        "Tokens in",
        match sum.cached_share() {
            Some(cached) => format!("{input}, {cached}"),
            None => input,
        },
    ));
    parts.push(PagePart::field("Tokens out", grouped(sum.output)));
    if sum.unpriced > 0 {
        parts.push(PagePart::note(format!(
            "The cost leaves out {} to a model with no known price",
            many(sum.unpriced, "request")
        )));
    }
    if sum.cut > 0 {
        let (was, their) = match sum.cut {
            1 => ("was", "its"),
            _ => ("were", "their"),
        };
        parts.push(PagePart::note(format!(
            "{} {was} cut off, and {their} part of these figures is an estimate",
            many(sum.cut, "request")
        )));
    }
}

/// `64,813`.
fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut grouped = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}
