//! The rows of `/permissions` and what there is to read of each.

use servo_agent_plugin_sdk::CHOSEN_BY_SERVO;
use servo_agent_plugin_sdk::{
    ApprovalBy, ApprovalDecision, ApprovalPolicy, ApprovalRecord, ApprovalReport, Browser,
    BrowserCell, BrowserColumn, BrowserRow, BrowserRowKind, BrowserSource, BrowserView,
    NetworkGrant, NetworkMode, Page, PageAction, PageKey, PagePart, PermissionAccess,
    PermissionEntry, PermissionMode, PermissionModeSource, PermissionPattern, PermissionReport,
    PermissionVerdict, ReviewContext, ReviewResult, ReviewedLine, ReviewerReport, Role,
    SandboxPosture, Sheet,
};

use super::rule::Owned;
use super::words::{self, VERDICTS, ago, counted, group, mark, named};
use crate::inspect::asks;
use crate::text::plain;

pub(super) const TITLE: &str = "Permissions";

/// The parts the page opens on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Mode,
    Rules,
    Reviews,
    Sandbox,
}

impl Part {
    const ALL: [Self; 4] = [Self::Mode, Self::Rules, Self::Reviews, Self::Sandbox];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Mode => "Mode",
            Self::Rules => "Rules",
            Self::Reviews => "Reviews",
            Self::Sandbox => "Sandbox",
        }
    }

    /// What it is for.
    fn about(self) -> &'static str {
        match self {
            Self::Mode => "The mode decides what happens to a command that no rule names.",
            Self::Rules => {
                "A rule decides a command by its name. When several match, the strictest wins."
            }
            Self::Reviews => {
                "In auto mode, a model reviews the commands no rule decides. These are the latest."
            }
            Self::Sandbox => {
                "Rules decide whether a command may start. The sandbox limits what it can touch \
                 once it runs, whatever the rules say."
            }
        }
    }
}

/// What a row stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Item {
    Part(Part),
    Label,
    Mode(PermissionMode),
    Rule {
        entry: PermissionEntry,
        /// It is in the owner's config, so it can be changed.
        own: bool,
    },
    /// Something the owner allowed for this session.
    Answer(PermissionPattern),
    /// A local port the owner allowed jobs to listen on.
    Grant {
        port: u16,
        project: bool,
    },
    ReadOnly,
    /// What Servo refuses by itself.
    AlwaysRefused,
    Review(ReviewedLine),
    /// A part of what the sandbox does.
    Limit,
}

/// What the ids of the actions say.
pub(super) mod action {
    pub(crate) const USE: &str = "use";
    pub(crate) const DEFAULT: &str = "default";
    pub(crate) const CHANGE: &str = "change";
    pub(crate) const MAKE: &str = "make";
    pub(crate) const ADD: &str = "add";
    pub(crate) const CHECK: &str = "check";
    pub(crate) const REVIEWER: &str = "reviewer";
}

/// What the page is made from, read again each time something changed.
#[derive(Clone, Debug, Default)]
pub(super) struct Facts {
    pub(super) report: Option<PermissionReport>,
    pub(super) posture: Option<SandboxPosture>,
    pub(super) reruns: Option<ApprovalReport>,
    pub(super) approvals: Vec<ApprovalRecord>,
    /// The owner's own rules. Nothing can be written without them.
    pub(super) owned: Option<Owned>,
    /// The surface can offer other reviewers.
    pub(super) reviewers: bool,
}

/// The page as it was last shown.
#[derive(Debug, Default)]
pub(super) struct Shown {
    rows: Vec<BrowserRow>,
    items: Vec<Item>,
    sheets: Vec<Vec<PagePart>>,
    writes: bool,
}

/// What is behind the rows.
struct Sheets(Vec<Vec<PagePart>>);

impl BrowserSource for Sheets {
    fn read(&self, row: usize, _sheet: Sheet) -> Vec<PagePart> {
        self.0.get(row).cloned().unwrap_or_default()
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let says = |part: &PagePart| match part {
            PagePart::Text { text: said, .. }
            | PagePart::Note { text: said }
            | PagePart::Command { text: said }
            | PagePart::Heading { text: said, .. } => said.to_lowercase().contains(&text),
            PagePart::Field { name, value, .. } => {
                name.to_lowercase().contains(&text) || value.to_lowercase().contains(&text)
            }
            _ => false,
        };
        // A part says what its rows say, which are found themselves.
        let rows = self.0.iter().enumerate().skip(Part::ALL.len());
        rows.filter(|(_, parts)| parts.iter().any(says))
            .map(|(row, _)| row)
            .collect()
    }
}

impl Shown {
    pub(super) fn of(facts: &Facts) -> Self {
        let mut shown = Self {
            writes: facts.owned.is_some(),
            ..Self::default()
        };
        for part in Part::ALL {
            let row = BrowserRow::new(part.name(), BrowserCell::default(), vec![0])
                .with_id(part.name().to_owned())
                .with_cells(vec![BrowserCell::new(facts.value(part), Role::Dim)]);
            shown.add(row, Item::Part(part), Vec::new());
        }
        if let Some(report) = &facts.report {
            shown.modes(report, facts.reviewers);
            shown.rules(report, facts.owned.as_ref());
            shown.reviews(report.reviewer.as_ref());
        }
        shown.limits(facts);
        for (at, part) in Part::ALL.into_iter().enumerate() {
            let mut parts = shown.summary(part);
            parts.push(PagePart::note(""));
            parts.push(PagePart::note(part.about()));
            shown.sheets[at] = parts;
        }
        shown
    }

    /// The page to show, with the person on `start` when it is not 0.
    pub(super) fn page(&self, start: usize) -> Page {
        let views = vec![BrowserView::new("All", vec![0])];
        let columns = vec![BrowserColumn::new("About")];
        let mut actions = Vec::new();
        if self.writes {
            actions.push(PageAction::new(
                action::ADD,
                Some(PageKey::Letter('a')),
                "Add rule",
            ));
        }
        actions.push(PageAction::new(
            action::CHECK,
            Some(PageKey::Letter('c')),
            "Check",
        ));
        let browser = Browser::new(views, columns, self.rows.clone())
            .with_start(start)
            .with_actions(actions);
        Page::browser(TITLE, browser, Sheets(self.sheets.clone()))
    }

    pub(super) fn part(part: Part) -> usize {
        let place = Part::ALL.iter().position(|one| *one == part);
        place.unwrap_or_default()
    }

    /// What the row called `id` stands for.
    pub(super) fn item(&self, id: Option<&str>) -> Option<&Item> {
        let at = self.rows.iter().position(|row| Some(&*row.id) == id)?;
        self.items.get(at)
    }

    /// The row of the owner's rule for `pattern`.
    pub(super) fn rule(&self, pattern: &PermissionPattern) -> Option<usize> {
        self.items.iter().position(
            |item| matches!(item, Item::Rule { entry, own: true } if entry.pattern == *pattern),
        )
    }

    fn add(&mut self, row: BrowserRow, item: Item, sheet: Vec<PagePart>) -> usize {
        self.rows.push(row);
        self.items.push(item);
        self.sheets.push(sheet);
        self.rows.len() - 1
    }

    fn within(&self, part: Part) -> impl Iterator<Item = (&BrowserRow, &Item)> {
        let part = Self::part(part);
        let rows = self.rows.iter().zip(&self.items);
        rows.filter(move |(row, _)| row.within == Some(part))
    }

    /// What a part holds, short.
    fn summary(&self, part: Part) -> Vec<PagePart> {
        let mut parts: Vec<PagePart> = Vec::new();
        for (row, item) in self.within(part) {
            if *item == Item::Label && !parts.is_empty() {
                parts.push(PagePart::note(""));
            }
            parts.push(match item {
                Item::Label => PagePart::note(row.text.clone()),
                Item::Mode(mode) => {
                    let (name, does, _) = words::mode(*mode);
                    let sign = if row.mark.text.is_empty() { " " } else { "●" };
                    PagePart::field(format!("{sign} {name}"), does)
                }
                Item::Review(_) => PagePart::Field {
                    name: format!("{} {}", row.mark.text, row.at),
                    value: row.text.clone(),
                    tone: Role::Prose,
                },
                Item::Limit => {
                    let said = row.cells.first().map(|cell| cell.text.clone());
                    PagePart::field(row.text.clone(), said.unwrap_or_default())
                }
                Item::Grant { .. } => {
                    let beside = row.cells.first().map_or("", |cell| cell.text.as_str());
                    let gap = if beside.is_empty() { "" } else { "  " };
                    PagePart::text(format!("{} {}{gap}{beside}", row.mark.text, row.text))
                }
                _ => {
                    let beside = row.cells.first().map_or("", |cell| cell.text.as_str());
                    let gap = if beside.is_empty() { "" } else { "  " };
                    PagePart::text(format!("{} {}{gap}{beside}", row.mark.text, row.text))
                }
            });
        }
        if parts.is_empty() {
            parts.push(PagePart::text(match part {
                Part::Reviews => "No command was reviewed in this session",
                Part::Sandbox => "This session does not say what limits its commands",
                _ => "This session does not say what decides its commands",
            }));
        }
        parts
    }

    fn modes(&mut self, report: &PermissionReport, reviewers: bool) {
        let within = Some(Self::part(Part::Mode));
        for mode in PermissionMode::MODES {
            let (name, does, more) = words::mode(mode);
            let current = mode == report.mode;
            let mut sheet = vec![PagePart::text(does), PagePart::note(more)];
            if current {
                sheet.push(PagePart::note(""));
                sheet.push(PagePart::field("In use", "yes"));
                let by = match &report.mode_source {
                    PermissionModeSource::Config(file) => {
                        format!("your config, {}", words::file(file))
                    }
                    PermissionModeSource::Session => "you, for this session".to_owned(),
                    PermissionModeSource::Parent => "the session that started this one".to_owned(),
                    PermissionModeSource::Sender => {
                        "a session that wrote to this one, until you write here".to_owned()
                    }
                    _ => "nobody, it is what Servo starts with".to_owned(),
                };
                sheet.push(PagePart::field("Set by", by));
                if let Some(project) = &report.project_mode {
                    let (asked, ..) = words::mode(project.mode);
                    let file = words::file(&project.file);
                    sheet.push(PagePart::field(
                        "Project",
                        format!("asks for {asked}, in {file}. Yours wins."),
                    ));
                }
            }
            if let Some(reviewer) = report
                .reviewer
                .as_ref()
                .filter(|_| mode == PermissionMode::Auto)
            {
                sheet.push(PagePart::note(""));
                sheet.extend(goes_by(reviewer));
                // A narrow terminal has no room for the hint.
                if self.writes && reviewers {
                    sheet.push(PagePart::note(""));
                    sheet.push(PagePart::key_hint("r chooses another reviewer"));
                }
            }
            let mut actions = Vec::new();
            if !current {
                let enter = Some(PageKey::Enter);
                actions.push(PageAction::new(action::USE, enter, "Use this mode"));
            }
            if self.writes {
                let save = Some(PageKey::Ctrl('S'));
                actions.push(PageAction::new(action::DEFAULT, save, "Make default"));
            }
            if self.writes && reviewers && mode == PermissionMode::Auto {
                let key = Some(PageKey::Letter('r'));
                actions.push(PageAction::new(action::REVIEWER, key, "Change reviewer"));
            }
            let sign = match current {
                true => BrowserCell::new("●", Role::Key),
                false => BrowserCell::default(),
            };
            let row = BrowserRow::new(name, sign, vec![0])
                .with_id(format!("mode {}", mode.as_str()))
                .with_within(within)
                .with_actions(actions);
            self.add(row, Item::Mode(mode), sheet);
        }
    }

    fn label(&mut self, part: Part, text: &str) -> Option<usize> {
        let row = BrowserRow::new(text, BrowserCell::default(), vec![0])
            .with_kind(BrowserRowKind::Label)
            .with_within(Some(Self::part(part)));
        Some(self.add(row, Item::Label, Vec::new()))
    }

    fn rules(&mut self, report: &PermissionReport, owned: Option<&Owned>) {
        let within = Some(Self::part(Part::Rules));
        let change = || {
            vec![PageAction::new(
                action::CHANGE,
                Some(PageKey::Enter),
                "Change",
            )]
        };
        for verdict in VERDICTS {
            let entries = report.entries.iter();
            let mut entries: Vec<_> = entries.filter(|entry| entry.verdict == verdict).collect();
            if entries.is_empty() {
                continue;
            }
            entries.sort_by_key(|entry| entry.pattern.access);
            let under = self.label(Part::Rules, group(verdict));
            for entry in entries {
                let own = owned.is_some_and(|owned| owned.holds(entry));
                let source = entry.source.as_deref().map(plain);
                let project = !own && source.as_deref().is_some_and(is_project);
                let mut sheet = vec![verdict_heading(verdict), covers(&entry.pattern)];
                sheet.push(PagePart::field(
                    "Saved in",
                    source
                        .as_deref()
                        .map_or_else(|| "your config".to_owned(), words::file),
                ));
                if entry.pattern.access.is_some() && !report.files_enforced {
                    sheet.push(PagePart::note(""));
                    sheet.push(PagePart::note(
                        "Servo checks it where a command names the file. No sandbox holds it \
                         while a command runs.",
                    ));
                }
                if project {
                    sheet.push(PagePart::note(""));
                    sheet.push(PagePart::note(
                        "The project sets this one, so change it in that file.",
                    ));
                }
                let beside = if project { "this project" } else { "" };
                let from = source.filter(|_| !own).unwrap_or_default();
                let access = entry.pattern.access.map_or("run", PermissionAccess::as_str);
                let row = BrowserRow::new(named(&entry.pattern), mark(verdict), vec![0])
                    .with_id(format!("rule {access} {} {from}", entry.pattern.pattern))
                    .with_cells(vec![BrowserCell::new(beside, Role::Dim)])
                    .with_under(under)
                    .with_within(within)
                    .with_actions(if own { change() } else { Vec::new() });
                let entry = entry.clone();
                self.add(row, Item::Rule { entry, own }, sheet);
            }
        }
        if !report.answers.is_empty() {
            let under = self.label(Part::Rules, "Allowed for this session");
            for answer in &report.answers {
                let sheet = vec![
                    verdict_heading(PermissionVerdict::Allow),
                    covers(answer),
                    PagePart::field("Saved in", "this session only"),
                ];
                let access = answer.access.map_or("run", PermissionAccess::as_str);
                let row = BrowserRow::new(named(answer), mark(PermissionVerdict::Allow), vec![0])
                    .with_id(format!("answer {access} {}", answer.pattern))
                    .with_under(under)
                    .with_within(within)
                    .with_actions(change());
                self.add(row, Item::Answer(answer.clone()), sheet);
            }
        }
        self.built_in(report, within);
    }

    /// What Servo decides by itself, which no row here can change.
    fn built_in(&mut self, report: &PermissionReport, within: Option<usize>) {
        if report.always_refused.is_empty() && report.read_only_commands.is_empty() {
            return;
        }
        let under = self.label(Part::Rules, "Built in");
        if !report.always_refused.is_empty() {
            let mut sheet = vec![
                PagePart::text("Servo refuses these in every mode."),
                PagePart::note(""),
            ];
            for refused in &report.always_refused {
                sheet.push(PagePart::text(format!("• {}", plain(refused))));
            }
            sheet.push(PagePart::note(""));
            sheet.push(PagePart::note(
                "A rule of yours can allow one, or ask about it, by spelling it out: sudo, or \
                 rm -rf /usr/local. Servo reads the line only, so a script can still do any of \
                 this.",
            ));
            let row = BrowserRow::new(
                "Commands that are always refused",
                mark(PermissionVerdict::Deny),
                vec![0],
            )
            .with_id("always refused".to_owned())
            .with_under(under)
            .with_within(within);
            self.add(row, Item::AlwaysRefused, sheet);
        }
        if !report.read_only_commands.is_empty() {
            let sheet = vec![
                PagePart::text(
                    "They run at once in auto and manual mode, unless a rule stops them.",
                ),
                PagePart::note(""),
                PagePart::note(plain(&report.read_only_commands.join(", "))),
                PagePart::note(""),
                PagePart::note(
                    "Only with options that read: sort runs, and sort -o out.txt doesn't.",
                ),
            ];
            let count = counted(report.read_only_commands.len(), "command", "commands");
            let row = BrowserRow::new(
                "Commands that only read",
                mark(PermissionVerdict::Allow),
                vec![0],
            )
            .with_id("built in".to_owned())
            .with_cells(vec![BrowserCell::new(count, Role::Dim)])
            .with_under(under)
            .with_within(within);
            self.add(row, Item::ReadOnly, sheet);
        }
    }

    fn reviews(&mut self, reviewer: Option<&ReviewerReport>) {
        let within = Some(Self::part(Part::Reviews));
        let reviews = reviewer.map_or(&[][..], |reviewer| &reviewer.reviews);
        for review in reviews.iter().rev() {
            let ran = review.result == ReviewResult::Allow;
            let (heading, tone) = match review.result {
                ReviewResult::Allow => ("It ran", Role::Key),
                ReviewResult::Flag => ("Held back", Role::Warn),
                _ => ("The reviewer gave no answer", Role::Warn),
            };
            let when = ago(review.at_unix_ms);
            let mut sheet = vec![
                PagePart::Command {
                    text: review.line.clone(),
                },
                PagePart::Heading {
                    text: heading.to_owned(),
                    note: (!when.is_empty()).then(|| when.clone()),
                    tone,
                    counts: None,
                },
            ];
            let why = review.reason.as_deref().map(plain).unwrap_or_default();
            if !why.is_empty() {
                sheet.push(PagePart::text(why));
            }
            let mut noticed: Vec<_> = review.answers.iter().filter(|answer| answer.yes).collect();
            noticed.sort_by(|one, other| {
                other
                    .probability
                    .partial_cmp(&one.probability)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            if !noticed.is_empty() {
                sheet.push(PagePart::heading("What it noticed"));
                sheet.extend(noticed.into_iter().map(|answer| {
                    let sure = answer
                        .probability
                        .map(|likely| format!(", {:.0}%", likely * 100.0));
                    PagePart::text(format!(
                        "• {}{}",
                        asks(&answer.id),
                        sure.unwrap_or_default()
                    ))
                }));
            }
            let mut actions = Vec::new();
            if self.writes && review.suggested.is_some() {
                let enter = Some(PageKey::Enter);
                actions.push(PageAction::new(action::MAKE, enter, "Make a rule"));
            }
            let sign = match ran {
                true => BrowserCell::new("✓", Role::Key),
                false => BrowserCell::new("!", Role::Warn),
            };
            let at = review.at_unix_ms.unwrap_or_default();
            let row = BrowserRow::new(plain(&review.line), sign, vec![0])
                .with_id(format!("review {at} {}", review.line))
                .with_at(when.clone())
                .with_cells(vec![BrowserCell::new(when, Role::Dim)])
                .with_within(within)
                .with_actions(actions);
            self.add(row, Item::Review(review.clone()), sheet);
        }
    }

    fn limit(&mut self, name: &str, short: impl Into<String>, sheet: Vec<PagePart>) {
        let short = short.into();
        let mut parts = vec![PagePart::text(short.clone())];
        if !sheet.is_empty() {
            parts.push(PagePart::note(""));
            parts.extend(sheet);
        }
        let row = BrowserRow::new(name, BrowserCell::default(), vec![0])
            .with_id(format!("limit {name}"))
            .with_cells(vec![BrowserCell::new(short, Role::Dim)])
            .with_within(Some(Self::part(Part::Sandbox)));
        self.add(row, Item::Limit, parts);
    }

    fn limits(&mut self, facts: &Facts) {
        if let Some(posture) = &facts.posture {
            self.files(posture);
            self.network(posture);
        }
        self.grants(facts);
        let sandboxed = facts.posture.as_ref().is_some_and(|it| it.sandboxed);
        if let Some(reruns) = facts.reruns.as_ref().filter(|_| sandboxed) {
            let headless = match reruns.headless {
                ApprovalPolicy::Never => "refuses it".to_owned(),
                _ => "allows it for the folders and hosts below".to_owned(),
            };
            let mut sheet = vec![
                PagePart::field(
                    "In this session",
                    match reruns.asks {
                        true => "asks whether to run it again with more access",
                        false => "does as with nobody there",
                    },
                ),
                PagePart::field("With nobody there", headless),
            ];
            if reruns.headless != ApprovalPolicy::Never {
                let roots = reruns.roots.iter().map(|root| words::path(root)).collect();
                sheet.extend(listed("May change", roots, "no folder"));
                let hosts = reruns.hosts.iter().map(|host| plain(host)).collect();
                sheet.extend(listed("May reach", hosts, "no host"));
            }
            sheet.push(PagePart::note(""));
            sheet.push(PagePart::note(
                "Yes covers one run. Nothing here is remembered. Agents and servo run have \
                 nobody there.",
            ));
            let short = match (reruns.asks, reruns.headless) {
                (true, _) => "Asks you, for one run",
                (_, ApprovalPolicy::Never) => "Refuses it",
                _ => "Allows what your config names",
            };
            self.limit("When it stops a command", short, sheet);
        }
        let given: Vec<_> = facts.approvals.iter().rev().filter_map(given).collect();
        if !given.is_empty() {
            let count = match given.len() {
                1 => "Once".to_owned(),
                times => format!("{times} times"),
            };
            let mut sheet: Vec<_> = given
                .into_iter()
                .map(|(when, what)| PagePart::field(when, what))
                .collect();
            sheet.push(PagePart::note(""));
            sheet.push(PagePart::note("Each one covered a single run."));
            self.limit("Given this session", count, sheet);
        }
        if sandboxed
            && facts
                .posture
                .as_ref()
                .is_some_and(|it| it.hosted_boundary_outside_containment)
        {
            self.limit(
                "Outside the sandbox",
                "Your MCP servers and plugins",
                vec![PagePart::note(
                    "Your own MCP servers, and commands that plugins bring, run on your computer \
                     without these limits. A project's servers have the limits. Your rules still \
                     apply to all of them.",
                )],
            );
        }
    }

    fn files(&mut self, posture: &SandboxPosture) {
        if !posture.sandboxed {
            self.limit(
                "Files",
                "No limits",
                vec![PagePart::note(
                    "Commands run without a sandbox here, and can read and change whatever you \
                     can. Your rules still decide what may start.",
                )],
            );
            return;
        }
        let project = posture.workspace.as_deref();
        let others = posture.writable_paths.iter();
        let others = others
            .filter(|path| Some(path.as_path()) != project)
            .count();
        let short = match others {
            0 => "Can change this project".to_owned(),
            others => format!(
                "Can change this project and {}",
                counted(others, "other folder", "other folders")
            ),
        };
        let paths = |paths: &[std::path::PathBuf]| paths.iter().map(|it| words::path(it)).collect();
        let mut sheet = listed("Can change", paths(&posture.writable_paths), "nothing");
        sheet.extend(listed(
            "Cannot read",
            paths(&posture.protected_paths),
            "nothing",
        ));
        sheet.push(PagePart::note(""));
        sheet.push(PagePart::note(
            "Everything else can be read, and not changed.",
        ));
        sheet.push(PagePart::field("Sandbox", plain(&posture.executor)));
        if !posture.available {
            sheet.push(PagePart::Field {
                name: "Problem".to_owned(),
                value: "it cannot start commands on this computer".to_owned(),
                tone: Role::Alert,
            });
        }
        self.limit("Files", short, sheet);
    }

    fn network(&mut self, posture: &SandboxPosture) {
        if !posture.sandboxed {
            self.limit("Network", "No limits", Vec::new());
            return;
        }
        let network = &posture.network;
        let hosts: Vec<_> = network.effective_allow();
        let hosts: Vec<String> = hosts.iter().map(|host| plain(&host.to_string())).collect();
        let denied = network.deny.iter().map(|host| plain(&host.to_string()));
        let denied: Vec<String> = denied.collect();
        let (short, mut sheet, about) = match network.mode {
            NetworkMode::Open => (
                "Open".to_owned(),
                Vec::new(),
                "Commands can reach any address.",
            ),
            NetworkMode::Allowlist => (
                format!("Only {}", counted(hosts.len(), "host", "hosts")),
                listed("Can reach", hosts, "nothing"),
                "Any other address is blocked. Set the hosts with sandbox.network.allow in your \
                 config.",
            ),
            _ => (
                "Off".to_owned(),
                Vec::new(),
                "Commands cannot reach any address.",
            ),
        };
        if !denied.is_empty() {
            sheet.extend(listed("Cannot reach", denied, "nothing"));
        }
        if !network.listen.is_empty() {
            let ports: Vec<String> = network.listen.iter().map(u16::to_string).collect();
            sheet.extend(listed("Jobs may listen on", ports, "none"));
        }
        if !network.connect.is_empty() {
            let ports: Vec<String> = network.connect.iter().map(u16::to_string).collect();
            sheet.extend(listed("Commands may connect to", ports, "none"));
        }
        if !sheet.is_empty() {
            sheet.push(PagePart::note(""));
        }
        sheet.push(PagePart::note(about));
        self.limit("Network", short, sheet);
    }

    fn grants(&mut self, facts: &Facts) {
        let Some(report) = &facts.report else {
            return;
        };
        let grants = &report.local_ports;
        for (port, project) in grants
            .session
            .iter()
            .map(|port| (*port, false))
            .chain(grants.project.iter().map(|port| (*port, true)))
        {
            let scope = if project { "project" } else { "session" };
            let row = BrowserRow::new(format!("Port {port}"), BrowserCell::default(), vec![0])
                .with_id(format!("grant {scope} {port}"))
                .with_cells(vec![BrowserCell::new(
                    format!("Allowed for this {scope}"),
                    Role::Dim,
                )])
                .with_actions(vec![PageAction::new(
                    action::CHANGE,
                    Some(PageKey::Enter),
                    "Forget",
                )])
                .with_within(Some(Self::part(Part::Sandbox)));
            let sheet = vec![
                PagePart::text(format!("Jobs may listen on port {port}.")),
                PagePart::note(format!(
                    "You allowed this for the {scope}. Taking it back means the next job that \
                     names the port is asked about."
                )),
            ];
            self.add(row, Item::Grant { port, project }, sheet);
        }
    }
}

impl Facts {
    /// What a part comes to, beside its name.
    fn value(&self, part: Part) -> String {
        let report = self.report.as_ref();
        match part {
            Part::Mode => report.map(|report| words::mode(report.mode).0.to_owned()),
            Part::Rules => {
                report.map(|report| (report.entries.len() + report.answers.len()).to_string())
            }
            Part::Reviews => report
                .and_then(|report| report.reviewer.as_ref())
                .map(|reviewer| reviewer.reviews.len().to_string()),
            Part::Sandbox => self.posture.as_ref().map(|posture| {
                let on = match (posture.sandboxed, posture.available) {
                    (false, _) => "Off",
                    (true, true) => "On",
                    (true, false) => "Unavailable",
                };
                on.to_owned()
            }),
        }
        .unwrap_or_default()
    }
}

/// A project's own file, by its name.
pub(super) fn is_project(source: &str) -> bool {
    source.ends_with(".servo.json")
}

fn verdict_heading(verdict: PermissionVerdict) -> PagePart {
    PagePart::Heading {
        text: group(verdict).to_owned(),
        note: None,
        tone: mark(verdict).tone,
        counts: None,
    }
}

fn covers(pattern: &PermissionPattern) -> PagePart {
    let glob = plain(&pattern.pattern);
    let said = match pattern.access {
        None => format!("{glob} and anything after it"),
        Some(PermissionAccess::Read) => format!("any command that reads {glob}"),
        Some(_) => format!("any command that changes {glob}"),
    };
    PagePart::field("Covers", said)
}

/// `values` in one column, with the name beside the first.
fn listed(name: &str, values: Vec<String>, none: &str) -> Vec<PagePart> {
    if values.is_empty() {
        return vec![PagePart::field(name, none)];
    }
    let names = std::iter::once(name).chain(std::iter::repeat(""));
    let fields = names.zip(values);
    fields
        .map(|(name, value)| PagePart::field(name, value))
        .collect()
}

/// What a reviewer is sent.
pub(super) fn sees(context: ReviewContext) -> &'static str {
    match context {
        ReviewContext::Minimal => "the command, what you typed, and facts about the project",
        ReviewContext::Scripts => {
            "the command, what you typed, facts about the project, the earlier commands, and the \
             scripts a command runs"
        }
        _ => "the command, what you typed, facts about the project, and the earlier commands",
    }
}

/// Who reviews commands, and by what.
fn goes_by(reviewer: &ReviewerReport) -> Vec<PagePart> {
    let from = match reviewer.chosen_by.as_str() {
        CHOSEN_BY_SERVO => "chosen by Servo".to_owned(),
        set => format!("from {}", plain(set)),
    };
    let mut parts = vec![PagePart::field(
        "Reviewer",
        format!("{}, {from}", plain(&reviewer.model)),
    )];
    if let Some(problem) = &reviewer.problem {
        parts.push(PagePart::Field {
            name: "Problem".to_owned(),
            value: plain(problem),
            tone: Role::Alert,
        });
    }
    let warns = match reviewer.context {
        ReviewContext::Scripts => ". Text in a file can try to talk the reviewer into a yes",
        _ => "",
    };
    let sees = sees(reviewer.context);
    parts.push(PagePart::field("It sees", format!("{sees}{warns}")));
    if let Some(cutoff) = &reviewer.flag_above {
        let from = match reviewer.flag_above_set {
            true => "from your config",
            false => "an estimate that has not been measured",
        };
        parts.push(PagePart::field("Flags from", format!("{cutoff}, {from}")));
    }
    for (name, entries) in [
        ("Fine for you", &reviewer.allow),
        ("Care with", &reviewer.flag),
    ] {
        if !entries.is_empty() {
            let said = entries.iter().map(|entry| {
                let from = entry.source.as_deref().filter(|source| is_project(source));
                let from = from.map(|source| format!(", in {}", plain(source)));
                format!("{}{}", plain(&entry.text), from.unwrap_or_default())
            });
            parts.extend(listed(name, said.collect(), ""));
        }
    }
    parts
}

/// When something was allowed past the sandbox, and what.
fn given(record: &ApprovalRecord) -> Option<(String, String)> {
    let (decision, by) = record.resolution?;
    if decision == ApprovalDecision::Deny {
        return None;
    }
    let grant = record.detail.grant.as_ref();
    let what = match grant.filter(|_| decision == ApprovalDecision::AllowOnce) {
        Some(grant) => {
            let mut what: Vec<String> = grant
                .write
                .iter()
                .map(|path| format!("change {}", plain(path)))
                .collect();
            match &grant.network {
                Some(NetworkGrant::Open) => what.push("use the network".to_owned()),
                Some(NetworkGrant::Hosts(hosts)) => {
                    what.extend(hosts.iter().map(|host| format!("reach {}", plain(host))));
                }
                _ => {}
            }
            what.join(", ")
        }
        None => "run without the sandbox".to_owned(),
    };
    let by = match by {
        ApprovalBy::User => "you",
        ApprovalBy::Policy => "your config",
        ApprovalBy::Hook => "a hook",
        _ => "something else",
    };
    let when = match ago(record.at_unix_ms) {
        when if when.is_empty() => "Earlier".to_owned(),
        when => when,
    };
    Some((when, format!("{what}, allowed by {by}")))
}
