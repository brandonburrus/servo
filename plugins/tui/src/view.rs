//! Drawing the chrome, the transcript, and the prompt.
//!
//! The chrome is reserved whatever the terminal is doing: a title row naming where
//! the session runs, the turns waiting on a dock, the field the prompt is typed
//! into with a blank row on either side of it, and a status row carrying the model
//! and the keys. The transcript takes what is left, and is read from its newest
//! line upwards so a reply that outgrows the screen shows its end rather than its
//! start. What the session is doing sits in a sticky row directly above the field,
//! so it stays in view while the transcript is scrolled or frozen.
//!
//! Between the transcript and the gestures on it there is one rule worth naming
//! once: every block gets a blank row above and below it, and a turn gets two. A
//! person skimming a long session finds the next thing by the space before it, so
//! the space is enforced when the transcript is assembled rather than by whichever
//! block happened to be drawn last.

mod cache;
pub(crate) mod fade;
pub(crate) mod permission;
pub(crate) mod run;
mod scroll;
pub(crate) mod selected;
mod steps;

use std::borrow::Cow;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use self::selected::{Place, Selected};

use crate::ansi;
use crate::app::editing::Open;
use crate::app::grant::Grant;
use crate::app::hovering::Hover;
use crate::app::modal::Shown;
use crate::app::recall::Recall;
use crate::app::steps::Text;
use crate::app::{
    Above, Aimed, App, Approval, Attachment, AttachmentKind, Block, BlocksRef, Browse, Front,
    NoteKind, Opened, Question, Reveal, Spot, Status, Stood, Summary, Tool, ToolState, TurnEnd,
    Unit, carried_thought, group_normal_start, group_summary_stats, plain, units,
};
use crate::aside::Aside;
use crate::browser::Browser;
use crate::browser::reading::ReadFirst;
use crate::clicks::{Clicks, Press};
use crate::flash::{Flash, Lit};
use crate::input::Draft;
use crate::keymap::{Key, KeyAction, Keymap};
use crate::list;
use crate::markdown::MarkdownCache;
use crate::menu::{Candidate, Menu, Source};
use crate::pager::{Mode, Pager};
use crate::palette_style::PaletteStyle;
use crate::picker::{self, Picker};
use crate::pictures;
use crate::queue::{End, Labelled};
use crate::readout::script::Printed;
use crate::readout::{Facts, Filled, Item, Which, Word};
use crate::selecting::Selection;
use crate::widgets::Lines as WidgetLines;
use servo_agent_plugin_sdk::AgentState;
use servo_agent_plugin_sdk::CommandLevel;
use servo_agent_plugin_sdk::GoalNote;
use servo_agent_plugin_sdk::PermissionMode;
use servo_agent_plugin_sdk::ProgramVersion;
use servo_agent_plugin_sdk::StartupQuestion;
use servo_agent_plugin_sdk::SubmitWhileRunning;
use servo_agent_plugin_sdk::TranscriptVerbosity;
use servo_agent_plugin_sdk::palette::{Paint, Palette, Rgb, Role, Tone};
use servo_agent_plugin_sdk::protocol::PlanNote;
use servo_agent_plugin_sdk::protocol::{
    QuestionLine, RunningWorkflow, ShownWidget, TurnReason, WidgetPlace,
};
use servo_agent_plugin_sdk::protocol::{WorkflowInk, WorkflowNews};
use servo_agent_plugin_sdk::{BrowserCell, GithubState, MentionKind, Rows, ThinkingVerbosity};
use servo_agent_plugin_sdk::{
    PromptAdornment, PromptAdornmentEnv, PromptAdornmentSlot, PromptLights,
};

pub(crate) use cache::draws;
use cache::{Changed, Settings};
pub(crate) use cache::{Moved, Rendered, Snapshot};
pub(crate) use fade::mixed;
use scroll::{Pos, Sheet};

/// How many rows of transcript the field may never take.
///
/// The rows below the title line that stay the transcript's however much is typed
/// into the field: a prompt that grew until it filled the screen would leave the
/// turn it was answering invisible. A completion list may take all of them but one.
const TRANSCRIPT_FLOOR: usize = 5;

/// The rows a screen spends on everything that is not the field, which is what the
/// field's own growth is measured against.
///
/// The title row, the `floor` of rows the transcript keeps whatever else is going on, the
/// dock, the completion list, the sticky activity row directly above the field,
/// the two rows of the field's frame, the blank row under it, and the status row.
/// The activity row is reserved even when idle, so a turn starting or ending never
/// changes how many rows the transcript has.
fn chrome(menu: usize, dock: usize, floor: usize) -> usize {
    1 + floor + dock + menu + 1 + 2 + 1 + 1
}

/// What the view draws, borrowed so a test can build one without a session.
pub(crate) struct View<'a> {
    pub(crate) blocks: BlocksRef<'a>,
    pub(crate) prompt: &'a str,
    /// Where the cursor sits in the prompt, in bytes.
    pub(crate) cursor: usize,
    /// The list of earlier prompts, whose search has the place of the prompt.
    pub(crate) recall: Option<&'a Recall>,
    /// How to come back to what was typed before a prompt was picked there.
    pub(crate) way_back: Option<String>,
    /// Stretches of the prompt drawn in a role of their own: spoken words that may
    /// still change, pasted text, typed mentions, and a typed slash command, in that order of precedence.
    pub(crate) marks: Vec<(Range<usize>, Role)>,
    /// How the Markdown of the prompt looks, below those.
    pub(crate) written: crate::written::Looks,
    /// The words of it that may not say what was meant.
    pub(crate) doubts: crate::proof::Doubts,
    /// Whether the line is one `Enter` runs as a command: it opens with a typed `!`.
    pub(crate) shell: bool,
    /// The most columns the conversation takes, or none for all there are.
    pub(crate) max_width: Option<u16>,
    /// What text fades in from, when it does.
    pub(crate) fades: Option<Rgb>,
    /// What the attention line says that fades out in time.
    pub(crate) passing: &'a crate::passing::Passing,
    pub(crate) flash: Option<Flash>,
    pub(crate) hover: Option<Hover>,
    pub(crate) selection: Option<&'a Selection>,
    pub(crate) since: Option<crate::since::Since>,
    /// The lights around the prompt, and which.
    pub(crate) lights: (crate::lights::Lights, PromptLights),
    /// Whether a line of a thought stays long enough to be read.
    pub(crate) holds: bool,
    /// How much of a thought shows while the model has it.
    pub(crate) thinking: ThinkingVerbosity,
    /// What the title line and the status line show, and what they are filled in with.
    pub(crate) rows: &'a Rows,
    pub(crate) facts: Facts,
    pub(crate) printed: &'a Printed,
    /// What an empty prompt asks.
    pub(crate) nudge: &'static str,
    /// What an empty conversation says at its end.
    pub(crate) tip: Option<&'static str>,
    /// The ticks that pose the mark behind an empty conversation, when it has one.
    pub(crate) logo: Option<u64>,
    /// How many sessions that no terminal shows wait for the person.
    pub(crate) sessions_waiting: usize,
    /// For which sessions this one waits, and which wait for it.
    pub(crate) waits: &'a servo_agent_plugin_sdk::SessionWaits,
    /// Whether a call waits for the permission reviewer, and whether that has stopped
    /// answering.
    pub(crate) reviewing: bool,
    pub(crate) reviewer_silent: bool,
    pub(crate) model: &'a str,
    /// That a backup model answers, and for which.
    pub(crate) on_backup: Option<String>,
    /// What a recording has to say on the field's edge, and how it is drawn.
    pub(crate) dictation: Option<(&'static str, Role)>,
    /// Whether a recording takes the keys that stop it.
    pub(crate) dictating: bool,
    /// What stays on screen about how the surface was started.
    pub(crate) notice: Option<&'a str>,
    /// What happened since the last start.
    pub(crate) news: &'a [BrowserCell],
    /// The reasoning effort the next turn asks for, when one is in effect.
    pub(crate) effort: Option<&'a str>,
    /// How many agents wait for permission or an answer.
    pub(crate) agents_asking: usize,
    /// Whether one of them asks something else than a permission.
    pub(crate) agents_ask_more: bool,
    /// Whether one of them has no box yet.
    pub(crate) agents_held: bool,
    /// What waits for an answer while the model goes on.
    pub(crate) waiting: Option<String>,
    /// Where the session runs.
    pub(crate) cwd: &'a str,
    pub(crate) status: &'a Status,
    /// What is said while the machine of the session cannot be reached.
    pub(crate) cut_off: Option<[String; 2]>,
    /// The live status a plugin reports, shown above the prompt.
    pub(crate) plugin_status: Option<&'a str>,
    /// What the surface itself is waiting on, shown in the same place.
    pub(crate) activity: Option<&'a str>,
    /// A command that `Esc` cancels is running.
    pub(crate) cancellable: bool,
    /// The first row of the transcript to show, once it is scrolled up.
    /// While following, it is also the highest row the view has reached, so a
    /// streaming block that grows and then folds does not move the rows above it
    /// back down.
    pub(crate) scroll: usize,
    /// The transcript area's height on the previous draw, used to rebase a follow
    /// anchor when the viewport geometry changes.
    pub(crate) window: usize,
    /// Whether the transcript follows its newest row.
    pub(crate) follow: bool,
    /// Whether the person made room under the end of it.
    pub(crate) past_end: bool,
    /// What there is above the first of `blocks`.
    pub(crate) above: Above,
    /// What the view goes to on its own, and marks.
    pub(crate) aimed: Option<Aimed<'a>>,
    /// The turns sent that have not started, oldest first, and the lines after them that
    /// could not be sent yet.
    pub(crate) queued: Vec<Docked<'a>>,
    /// The lines steered into the running turn that it has not committed yet,
    /// oldest first.
    pub(crate) steering: Vec<Docked<'a>>,
    /// Lines that were still waiting when the session was last open, and that nothing
    /// sends until the person does.
    pub(crate) unsent: Vec<Docked<'a>>,
    /// How many files go with what is in the prompt.
    pub(crate) files: usize,
    /// The message that waits and is open in the prompt, when one is.
    pub(crate) open: Option<Open>,
    /// The end that has a waiting message to open, when one does.
    pub(crate) opens: Option<End>,
    /// What `Enter` does with a line sent while a turn runs.
    pub(crate) submit_while_running: SubmitWhileRunning,
    /// Whether the terminal reports keys in full: it tells `Ctrl+Enter` from `Enter`
    /// and says when a modifier is held. Where it does not, the hint names `Alt+Enter`
    /// (`Option+Enter` on a Mac), which every terminal sends as its own key, and the
    /// send control draws no word, because it could not follow the key.
    pub(crate) enhanced_keys: bool,
    /// The size of a cell, in a terminal that shows pictures.
    pub(crate) pictures: Option<pictures::Cell>,
    /// Whether Ctrl or Alt is held, which makes `Enter` the alternate submit.
    pub(crate) alternate_held: bool,
    /// The keys the status row and a picker's edge teach.
    pub(crate) keys: &'a Keymap,
    /// The `/keybinds` screen, when it is over the surface.
    pub(crate) keybinds: Option<&'a crate::keybinds::Editor>,
    /// The `/help` screen, when it is over the surface.
    pub(crate) help: Option<&'a crate::help::Screen>,
    /// The `/model` screen, when it is over the surface.
    pub(crate) models: Option<&'a crate::models::Models>,
    /// The message that `/handoff` wrote, while it is in the field or the list of who can get
    /// it is over that.
    pub(crate) handoff: Option<&'a crate::handoff::Screen>,
    /// A step a command leads the person through, which takes the same band.
    pub(crate) form: Option<&'a crate::form::Form>,
    /// The inputs a command asks for, in the field's place.
    pub(crate) inputs: Option<&'a crate::fill::Fill>,
    /// The `/agents` screen, when it is over the surface.
    pub(crate) agents: Option<&'a crate::agents::Screen>,
    /// The `/cost` screen, when it is over the surface.
    pub(crate) cost: Option<&'a crate::cost::Screen>,
    /// The `/usage` screen, when it is over the surface.
    pub(crate) used: Option<&'a crate::usage::Screen>,
    /// The `/diff` screen, when it is over the surface.
    pub(crate) diff: Option<&'a crate::diff::Screen>,
    /// What waits for an answer behind that screen.
    pub(crate) behind: Option<String>,
    /// The `/sessions` screen, while it is what has the keyboard.
    pub(crate) sessions: Option<&'a crate::sessions::Screen>,
    /// The keys of the page in front, listed over it.
    pub(crate) listed_keys: Option<Vec<crate::page_keys::Listed>>,
    /// How long the turn in flight has run, which is the time the model has been
    /// working on the line the reader is waiting on.
    ///
    /// Counted by the surface on the tick and handed here as a number, so a draw is
    /// a function of what the surface already has: a snapshot of the screen does not
    /// depend on when it was taken.
    pub(crate) turn_ms: Option<u64>,
    /// Prompt adornments contributed by the terminal and plugins.
    pub(crate) adornments: &'a [Arc<dyn PromptAdornment>],
    /// How many background jobs the session has running.
    pub(crate) background_jobs: usize,
    /// How many agents below the session are queued or working.
    pub(crate) live_agents: usize,
    /// What the agents of the session itself that work were started from.
    pub(crate) working: Vec<&'a str>,
    /// The workflow that is running.
    pub(crate) workflow: Option<&'a RunningWorkflow>,
    /// Whether the pop-up asking to force-stop the jobs is open.
    pub(crate) force_stop: bool,
    /// How much of each command is drawn before it is expanded.
    pub(crate) commands: CommandLevel,
    /// What the owner's widgets show.
    pub(crate) widgets: &'a [ShownWidget],
    /// Whether something else than the field is to be looked at now, and widgets are quiet.
    pub(crate) widgets_quiet: bool,
    /// The slash commands there are.
    pub(crate) candidates: &'a [Candidate],
    /// The list the field has open, while it is naming a command.
    pub(crate) menu: Option<Menu>,
    /// The list a command is asking a person to choose from, while it waits.
    pub(crate) picker: Option<&'a Picker>,
    /// The answer floated over the transcript, while one is open.
    pub(crate) aside: Option<&'a Aside>,
    /// What the status row says of an answer that is put away, or of what was done with one.
    pub(crate) aside_word: Option<(String, Role)>,
    /// The page a command is showing over everything between the title and the
    /// status row, while it waits.
    pub(crate) page: Option<&'a Pager>,
    /// The question blocking the session from opening, while the surface waits.
    pub(crate) startup: Option<&'a StartupQuestion>,
    /// Whether that question is an approval request, where `Esc` denies.
    pub(crate) approving: bool,
    /// Whether that question is the one asked before leaving, where `Esc` stays.
    pub(crate) leaving: bool,
    /// The grant request on screen, when one is.
    pub(crate) grant: Option<&'a Grant>,
    /// The owner question from the model, while one is waiting for an answer.
    /// Approval and startup take precedence and hide it without discarding its draft.
    pub(crate) question: Option<&'a Question>,
    /// The permission question on screen. Approval and startup hide it, and it hides
    /// an owner question.
    pub(crate) permission: Option<&'a crate::app::permission::Ask>,
    /// How many permission questions wait, the one on screen among them.
    pub(crate) permissions: usize,
    /// Whether live turn and duration clocks are withheld for the visible question.
    pub(crate) hide_timers: bool,
    /// Where an approval request is told how many of its choices were drawn.
    pub(crate) shown: Option<&'a std::cell::Cell<usize>>,
    /// The approval request, when the startup question is one: its whole command
    /// is drawn and scrolls before every choice is offered.
    pub(crate) approval: Option<&'a Approval>,
    /// Which choice of that question is marked, which is none until the reader marks one.
    pub(crate) startup_pick: Option<usize>,
    /// Whether that question takes keys yet: its choices are dim until it does.
    pub(crate) startup_ready: bool,
    /// How many ticks the surface has counted, including while idle, which is
    /// where prompt adornments' spinners come from.
    pub(crate) adornment_ticks: u64,
    /// The tones every mark on the surface is drawn from.
    pub(crate) palette: &'a Palette,
    /// What the transcript drew last, when the surface keeps one.
    pub(crate) cache: Option<&'a RefCell<Rendered>>,
    /// The first block whose lines are no longer the ones the cache holds.
    pub(crate) dirty: usize,
    /// Blocks before `dirty` that changed where they stand.
    pub(crate) touched: &'a [usize],
    /// The transcript as it was when the reader scrolled away from the newest row.
    pub(crate) frozen: Option<&'a Snapshot>,
    /// Rows that have arrived below the frozen view since it froze.
    pub(crate) unseen: usize,
    /// Highest live row count already counted in `unseen`.
    pub(crate) frozen_high: usize,
    /// The thoughts and the folded work that are open.
    pub(crate) opened: &'a Arc<Opened>,
    /// What the person does in the transcript while the keyboard is there.
    pub(crate) browse: Option<&'a Browse>,
    /// What the cursor of the transcript is on, while there is one.
    pub(crate) spot: Option<Spot>,
    /// Whether that opens, whether it is open, and whether it is copied.
    pub(crate) spot_opens: Option<(bool, bool, bool)>,
    /// What this draw brings into the window.
    pub(crate) reveal: Option<(Spot, Reveal)>,
    /// How much of the transcript is folded into working groups.
    pub(crate) transcript: TranscriptVerbosity,
    /// The first block belonging to the turn in flight.
    pub(crate) turn_start: usize,
    /// Where the draw says what takes a click.
    pub(crate) clicks: Option<&'a Clicks<Press>>,
}

impl View<'_> {
    /// Say that `what` is drawn on one row of `area`.
    fn press(&self, area: Rect, row: usize, what: Press) {
        if let Some(clicks) = self.clicks {
            clicks.add_row(area, row, what);
        }
    }

    /// Start a draw, with nothing in it yet that takes a click.
    fn begins(&self) {
        if let Some(clicks) = self.clicks {
            clicks.clear();
        }
    }

    /// Say that something lies over the view in `area`.
    fn covers(&self, area: Rect) {
        if let Some(clicks) = self.clicks {
            clicks.add(area, Press::Over);
        }
    }

    /// How the rows of widgets look now.
    fn widget_look(&self) -> crate::widgets::Look<'_> {
        crate::widgets::Look {
            palette: self.palette,
            turning: spinner(),
            quiet: self.widgets_quiet,
            commands: self.candidates,
        }
    }

    /// Whether what widgets have beside the model stands on the status line, which says
    /// something else on a screen and while an earlier prompt is looked for.
    fn shows_entries(&self) -> bool {
        self.sessions.is_none()
            && self.recall.is_none()
            && self.way_back.is_none()
            && !self.on_a_screen()
            && self.page.is_none()
    }

    /// Whether what is asked could let something through, which takes the key itself: a
    /// click on the hint of that key does nothing.
    fn guarded(&self) -> bool {
        let asks = |app: &App| {
            matches!(
                app.drawn(),
                Front::Approval | Front::Grant | Front::Permission | Front::Startup
            )
        };
        self.startup.is_some()
            || self.permission.is_some()
            || self.force_stop
            || self.question.is_some_and(Question::consents)
            || self
                .page
                .and_then(Pager::question)
                .is_some_and(crate::browser::Question::consents)
            || self.sessions.is_some_and(|screen| {
                use crate::sessions::Mode;
                matches!(screen.mode(), Mode::Confirm | Mode::Delete)
                    || screen.preview().is_some_and(asks)
            })
    }
}

/// What in the field is drawn apart from plain typed text: a paste, a typed
/// leading slash command, a mid-prompt skill or mention, an issue where the project has
/// some, in the color of how it stands, and a typed shell `!`.
/// A paste takes precedence over the other marks.
pub(crate) fn prompt_marks(
    draft: &crate::input::Draft,
    candidates: &[Candidate],
    agents: &[String],
    issues: &crate::numbers::Numbers,
) -> Vec<(Range<usize>, Role)> {
    let mut marks: Vec<(Range<usize>, Role)> = draft
        .pasted
        .iter()
        .cloned()
        .map(|range| (range, Role::Paste))
        .collect();
    if draft.typed_at(0) && draft.text.starts_with('/') {
        marks.extend(command_marks(&draft.text, candidates));
    } else if draft.typed_at(0) && draft.text.starts_with('!') {
        marks.push((0..1, Role::Shell));
    } else if !draft.text.starts_with(['/', '!']) {
        // Ahead of the files, because the first mark over a place wins.
        let agents = crate::mention::agents(draft, agents).into_iter();
        marks.extend(agents.map(|(range, _)| {
            let name = draft.text[range.clone()].trim_start_matches('@');
            let role = Role::of_agent(name);
            (range, role)
        }));
        marks.extend(
            crate::mention::ranges(draft)
                .into_iter()
                .map(|range| (range, Role::Steer)),
        );
        if issues.are_named() {
            let numbers = crate::mention::numbers(draft).into_iter();
            marks.extend(numbers.map(|range| {
                let number = draft.text[range.clone()].trim_start_matches('#');
                let role = crate::menu::number_role(issues.state(number));
                (range, role)
            }));
        }
        marks.extend(skill_marks(draft, candidates));
    }
    marks
}

/// The name of the command that `line` begins with, and the inputs after that of a workflow.
pub(crate) fn command_marks(line: &str, candidates: &[Candidate]) -> Vec<(Range<usize>, Role)> {
    let end = line.find(char::is_whitespace).unwrap_or(line.len());
    let name = &line[1..end];
    let workflow = candidates
        .iter()
        .find(|candidate| candidate.kind == crate::menu::Kind::Workflow && candidate.name == name);
    let Some(workflow) = workflow else {
        return vec![(0..end, Role::Accent)];
    };
    let mut marks = vec![(0..end, Role::Workflow)];
    let is_input = |name: &str| workflow.inputs.iter().any(|input| input == name);
    marks.extend(input_marks(line, end, is_input));
    marks
}

/// [`command_marks`] of the `line` that once asked for `workflow`, which may be gone or have
/// other inputs since.
pub(crate) fn asked_marks(line: &str, workflow: &str) -> Vec<(Range<usize>, Role)> {
    let end = line.find(char::is_whitespace).unwrap_or(line.len());
    if line[..end].strip_prefix('/') != Some(workflow) {
        return vec![(0..end, Role::Accent)];
    }
    let mut marks = vec![(0..end, Role::Workflow)];
    let is_input = |name: &str| {
        let is_word = |char: char| char.is_alphanumeric() || matches!(char, '-' | '_');
        !name.is_empty() && name.chars().all(is_word)
    };
    marks.extend(input_marks(line, end, is_input));
    marks
}

/// The `name=value` words of `text` from `from` on that give an input a value, up to
/// the first word that does not: from there on all of it is text.
fn input_marks(
    text: &str,
    from: usize,
    is_input: impl Fn(&str) -> bool,
) -> Vec<(Range<usize>, Role)> {
    let mut marks = Vec::new();
    let mut at = from;
    loop {
        let rest = &text[at..];
        let start = at + rest.len() - rest.trim_start().len();
        let Some((name, value)) = text[start..].split_once('=') else {
            return marks;
        };
        if !is_input(name) {
            return marks;
        }
        let equals = start + name.len();
        marks.push((start..equals, Role::Workflow));
        marks.push((equals..equals + 1, Role::Dim));
        let mut quoted = false;
        let ends = |char: char| {
            quoted ^= char == '"';
            char.is_whitespace() && !quoted
        };
        let begins = equals + 1;
        at = value
            .find(ends)
            .map_or(text.len(), |length| begins + length);
        if value.trim_start_matches('"').starts_with('@') {
            marks.push((begins..at, Role::Steer));
        }
    }
}

/// The typed mid-prompt `/name` words that name a skill of `candidates`, exact
/// or by alias, for drawing in the accent role. A word only matches when the `/`
/// begins a word, as the completion list reads it.
fn skill_marks(draft: &crate::input::Draft, candidates: &[Candidate]) -> Vec<(Range<usize>, Role)> {
    crate::menu::inline_skills(draft, candidates)
        .into_iter()
        .map(|range| (range, Role::Accent))
        .collect()
}

impl View<'_> {
    /// Whether something other than the field has the keyboard, so that its keys are taught
    /// whatever the status line shows.
    pub(crate) fn boxed(&self) -> bool {
        self.screened()
            || self.picker.is_some()
            || self.inputs.is_some()
            || self.aside.is_some()
            || self.startup.is_some()
            || self.permission.is_some()
            || self.question.is_some()
            || self.browse.is_some()
            || self.force_stop
            || self.cancellable
            || self.dictating
    }

    /// Whether any screen has the band between the title and the status row: a command's
    /// page, or one of [`View::own_screen`]. Ask this or that, and never list the screens
    /// again, so that a new one is added here alone.
    fn screened(&self) -> bool {
        self.own_screen() || self.page.is_some()
    }

    /// The screens that are not a command's page.
    fn own_screen(&self) -> bool {
        self.on_a_screen()
            || self.agents.is_some()
            || self.diff.is_some()
            || self.cost.is_some()
            || self.used.is_some()
            || self.sessions.is_some()
    }

    /// Whether a screen a command opened has the band between the title and the status
    /// row, and the caret with it.
    fn on_a_screen(&self) -> bool {
        self.keybinds.is_some()
            || self.help.is_some()
            || self.models.is_some()
            || self.form.is_some()
            || self.handing_off_to().is_some()
    }

    /// The list of who can get the message that is handed off, while it is up.
    fn handing_off_to(&self) -> Option<&crate::handoff::Screen> {
        self.handoff.filter(|screen| screen.lists())
    }
}

impl<'a> From<&'a App> for View<'a> {
    fn from(app: &'a App) -> Self {
        let draft = app.input.as_draft();
        let prompt = app.input.text();
        // The one of these in front has the field's place.
        let front = app.drawn();
        let approval = app.approval.as_ref().filter(|_| front == Front::Approval);
        let leaving = app.leaving.as_ref().filter(|_| front == Front::Leaving);
        let grant = app.grants.front().filter(|_| front == Front::Grant);
        let permission = app
            .permissions
            .front()
            .filter(|_| front == Front::Permission);
        let question = app.question.as_ref().filter(|_| front == Front::Question);
        // A command's list, page or screen, which hides whatever floats over the
        // transcript as well. An ask has the field, and the field its own list.
        let up = app.shown();
        let handoff = app.handing_off();
        let writing = match handoff {
            Some(screen) => !screen.lists(),
            None => up.is_none_or(Shown::has_the_field),
        };
        let (marks, written) = app.marked(&draft);
        let doubts = app.doubts(&draft, &marks, &written);
        let mut view = Self {
            blocks: app.blocks_shown(),
            prompt,
            cursor: app.input.cursor(),
            recall: app
                .recalling()
                .filter(|_| front == Front::Prompt && writing),
            way_back: app.way_back(),
            marks,
            written,
            doubts,
            shell: draft.typed_at(0) && draft.text.starts_with('!'),
            max_width: app.look.max_width,
            fades: app.palette.ground().filter(|_| app.look.motion),
            passing: &app.passing,
            flash: app.flash(),
            hover: app.hover,
            selection: app.selection.as_ref(),
            since: app.since,
            lights: (app.lights, app.look.prompt_lights),
            holds: app.look.motion,
            thinking: app.look.thinking,
            rows: &app.look.rows,
            facts: Facts::of(app),
            printed: &app.printed,
            nudge: app.nudge(),
            tip: app.tip(),
            logo: app.shows_logo().then(|| {
                if app.moves_logo() {
                    app.adornment_ticks
                } else {
                    0
                }
            }),
            sessions_waiting: app.sessions_waiting,
            waits: &app.waits,
            reviewing: app.mode == PermissionMode::Auto && app.reviews.waits(),
            reviewer_silent: app.mode == PermissionMode::Auto && app.reviews.is_silent(),
            model: &app.model,
            on_backup: app.backup_line(),
            dictation: app.dictation_sign(),
            dictating: app.dictation.is_some(),
            notice: app.notice.as_deref(),
            news: &app.news,
            effort: app.effort.as_deref(),
            agents_asking: app.agents_asking(),
            agents_ask_more: app.agents_ask_more(),
            agents_held: !app.agent_asks.is_empty(),
            waiting: app.waiting_line().filter(|_| up.is_none()),
            cwd: &app.cwd,
            status: &app.status,
            cut_off: app.cut_off.as_ref().map(|it| it.says(Instant::now())),
            plugin_status: app.plugin_status.as_deref(),
            // A command that waits for the person is not something to report as busy.
            activity: app.activity.as_deref().filter(|_| up.is_none()),
            // Said of a line only once it is slow to go: most are gone within a frame.
            cancellable: app.cancellable || (app.placing.is_some() && app.activity.is_some()),
            scroll: app.scroll,
            window: app.window,
            follow: app.follow,
            past_end: app.past_end,
            above: app.above(),
            aimed: app.aimed(),
            queued: app
                .queue
                .queued()
                .into_iter()
                .map(Docked::from)
                .chain(app.line_placed())
                .chain(app.waiting.drafts().map(Docked::from))
                .collect(),
            steering: docked(app.queue.steering()),
            unsent: docked(app.queue.unsent(app.open_unsent())),
            files: app.input.files.len(),
            open: app.open_message(),
            opens: app.queue.opens(),
            submit_while_running: app.submit_while_running,
            enhanced_keys: crate::terminal::enhanced_keys(),
            pictures: pictures::cell(),
            alternate_held: app.alternate_held(),
            keys: &app.keymap,
            keybinds: match up {
                Some(Shown::Keybinds { editor, .. }) => Some(editor),
                _ => None,
            },
            help: match up {
                Some(Shown::Help { screen, .. }) => Some(screen),
                _ => None,
            },
            models: match up {
                Some(Shown::Models { screen, .. }) => Some(screen),
                _ => None,
            },
            handoff,
            form: match up {
                Some(Shown::Form { form, .. }) => Some(form),
                _ => None,
            },
            inputs: match up {
                Some(Shown::Inputs { fill, .. }) => Some(fill),
                _ => None,
            },
            // A question takes the keyboard from the screen, so it takes its place.
            agents: app.agents.as_ref().filter(|_| front == Front::Agents),
            cost: app.cost.as_ref().filter(|_| front == Front::Cost),
            used: app.used.as_ref().filter(|_| front == Front::Usage),
            diff: app.diff.as_ref().filter(|_| front == Front::Diff),
            behind: (app.diff.is_some() || app.cost.is_some() || app.used.is_some())
                .then(|| app.asks_behind())
                .flatten(),
            sessions: app.sessions.as_ref().filter(|_| front == Front::Sessions),
            listed_keys: None,
            turn_ms: app.turn_ms,
            adornments: crate::adornments::builtin_slice(),
            background_jobs: app.background_jobs,
            live_agents: app.live_agents,
            working: app.working.values().map(String::as_str).collect(),
            workflow: app.workflow.as_ref(),
            force_stop: app.force_stop && up.is_none(),
            commands: app.commands,
            widgets: &app.widgets,
            widgets_quiet: front != Front::Prompt,
            candidates: &app.candidates,
            menu: app.list().filter(|_| writing),
            picker: match up {
                Some(Shown::List { picker, .. }) => Some(picker),
                _ => None,
            },
            aside: app.aside.as_ref().filter(|_| up.is_none()),
            aside_word: app.aside_word(),
            page: match up {
                Some(Shown::Page { pager, .. }) => Some(pager),
                _ => None,
            },
            startup: app
                .startup
                .as_ref()
                .or_else(|| approval.map(|approval| &approval.question))
                .or_else(|| leaving.map(|leaving| &leaving.question))
                .or_else(|| grant.map(|grant| &grant.question)),
            startup_pick: match (approval, leaving, grant) {
                (Some(approval), _, _) => Some(approval.pick),
                (None, Some(leaving), _) => Some(leaving.pick),
                (None, None, Some(grant)) => Some(grant.pick),
                (None, None, None) => app.startup_pick,
            },
            startup_ready: approval.is_some()
                || leaving.is_some()
                || grant.is_some_and(|grant| grant.standing.settled())
                || app.startup_standing.settled(),
            approving: approval.is_some() || grant.is_some(),
            leaving: leaving.is_some(),
            grant,
            question,
            permission,
            permissions: app.permissions_waiting(),
            hide_timers: app.plugin_status.is_some() || question.is_some(),
            shown: match (approval, leaving) {
                (Some(approval), _) => Some(&approval.shown),
                (None, leaving) => leaving.map(|leaving| &leaving.shown),
            },
            approval,
            adornment_ticks: app.adornment_ticks,
            palette: &app.palette,
            cache: Some(&app.rendered),
            dirty: app.dirty,
            touched: &app.touched,
            frozen: app.frozen.as_ref(),
            unseen: app.unseen,
            frozen_high: app.frozen_high,
            opened: &app.open,
            browse: app.browse.as_ref().filter(|_| app.browses()),
            spot: app.cursor.filter(|_| app.browse.is_some()),
            spot_opens: app
                .cursor
                .map(|spot| (app.opens(spot), app.is_open(spot), app.copies(spot))),
            reveal: app.reveal,
            transcript: app.transcript,
            turn_start: app.turn_start,
            clicks: Some(&app.clicks),
        };
        view.listed_keys = app.listed_keys(|| {
            let hints = control_hints(&view).into_iter();
            let named = |hint: Hint| (hint.keys.join("+"), hint.verb.into_owned());
            hints.map(named).collect()
        });
        view
    }
}

/// Where a draw left the transcript.
///
/// The draw is the only place that knows how tall the transcript is, so the row
/// it settled on is handed back: without it a page key would count from a row
/// that is not on the screen, and a reader at the bottom would never start
/// following again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Settled {
    /// The first row the view showed.
    pub(crate) top: usize,
    /// The live bottom row this draw computed, before any follow anchor kept the
    /// view higher. Upward scrolling leaves follow from here so a stale anchor
    /// does not swallow the gesture.
    pub(crate) bottom: usize,
    /// The transcript area's height this draw used.
    pub(crate) window: usize,
    /// Whether the view was at the bottom, and so follows what arrives.
    pub(crate) follow: bool,
    /// How many rows of transcript the view showed, which is a page to the keys
    /// that move by one.
    pub(crate) height: usize,
    /// The newest item the view showed, which is where the cursor starts: a reader who
    /// scrolled back is looking at that one, and what is below it is off the screen.
    pub(crate) newest: Option<Spot>,
    /// The item the cursor is on, which is one that the view shows.
    pub(crate) stood: Option<Stood>,
    /// What the rows of the transcript hold.
    pub(crate) hits: Hits,
    /// Whether the view is close to the first row loaded, with older ones to load.
    pub(crate) near_first: bool,
    /// Whether the view went to what it was to go to on its own.
    pub(crate) reached: bool,
    /// The transcript to keep frozen while the reader is scrolled away.
    pub(crate) frozen: Option<Snapshot>,
    /// Rows that have arrived below the frozen view since it froze.
    pub(crate) unseen: usize,
    /// Highest live row count already counted in `unseen`.
    pub(crate) high: usize,
    /// The cells of the title line and the status line.
    pub(crate) line: u16,
    /// The rows of the terminal.
    pub(crate) screen: u16,
    /// The number of the last row of the transcript, which is the furthest down that the
    /// view can start.
    pub(crate) furthest: usize,
    /// Whether this draw actually showed the force-stop question.
    pub(crate) force_stop_shown: bool,
    /// The first row of the box that took the field's place to be answered, which
    /// is where the wheel starts moving that box rather than the transcript.
    pub(crate) answer_top: Option<u16>,
    /// What came of the selection, when there is one.
    pub(crate) selected: Option<Selected>,
}

impl Settled {
    /// Light up what is selected of the conversation that was drawn.
    fn lights_up(&self, frame: &mut Frame<'_>, palette: &Palette) {
        if let Some(selected) = &self.selected {
            selected::paint(frame.buffer_mut(), &selected.lit, palette);
        }
    }
}

/// What a row of the transcript is of, for a click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hit {
    Item(Spot),
    /// What a reply says. It is of that item, and has nothing to open: only the thought
    /// over it does.
    Words(Spot),
    /// The message at the top that the rows under it answer.
    Message(usize),
    /// The row that counts what has arrived under the view.
    Newest,
    /// The language over a snippet in the reply `block`, which copies it.
    Code {
        block: usize,
        tag: Rgb,
    },
}

impl Hit {
    /// The item that the row is of.
    fn item(self) -> Option<Spot> {
        match self {
            Self::Item(item) | Self::Words(item) => Some(item),
            Self::Message(_) | Self::Newest | Self::Code { .. } => None,
        }
    }
}

/// Where the transcript was drawn, and what each of its rows holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Hits {
    area: Rect,
    rows: Vec<Option<Hit>>,
    codes: Vec<(Rect, Hit)>,
    /// What each row is, none for one that is no row of the transcript.
    anchors: Vec<Option<Anchor>>,
}

impl Hits {
    /// The item that a row of the transcript is of.
    fn item(&self, row: usize) -> Option<Spot> {
        self.rows.get(row).copied().flatten()?.item()
    }

    /// Where `hit` is on the screen.
    pub(crate) fn areas(&self, hit: Hit) -> Vec<Rect> {
        if let Hit::Code { .. } = hit {
            let codes = self.codes.iter().filter(|(_, code)| *code == hit);
            return codes.map(|(area, _)| *area).collect();
        }
        let rows = self.rows.iter().enumerate();
        rows.filter(|(_, at)| **at == Some(hit))
            .map(|(row, _)| Rect {
                y: self.area.y + row as u16,
                height: 1,
                ..self.area
            })
            .collect()
    }

    /// The cells the transcript has.
    pub(crate) fn area(&self) -> Rect {
        self.area
    }

    /// The place in the transcript that is at a cell of the screen, or the nearest one.
    pub(crate) fn place(&self, x: u16, y: u16) -> Option<Place> {
        selected::place(&self.anchors, self.area, (x, y))
    }

    /// What is at a cell of the screen.
    pub(crate) fn at(&self, x: u16, y: u16) -> Option<Hit> {
        let row = y.checked_sub(self.area.y)?;
        let on = |(area, _): &&(Rect, Hit)| area.contains(ratatui::layout::Position { x, y });
        if let Some((_, code)) = self.codes.iter().find(on) {
            return Some(*code);
        }
        let inside = self.area.contains(ratatui::layout::Position { x, y });
        inside.then(|| self.rows.get(row as usize).copied())??
    }
}

impl Default for Settled {
    fn default() -> Self {
        Self {
            top: 0,
            bottom: 0,
            window: 0,
            follow: true,
            height: 0,
            newest: None,
            stood: None,
            hits: Hits::default(),
            near_first: false,
            reached: false,
            frozen: None,
            unseen: 0,
            high: 0,
            line: 0,
            screen: 0,
            furthest: 0,
            force_stop_shown: false,
            answer_top: None,
            selected: None,
        }
    }
}

/// The blank cells between the terminal's edge and everything on it.
const MARGIN: u16 = 1;

/// The columns from which an answer stands beside the conversation.
const BESIDE: u16 = 130;

/// The most rows a command's list takes of the field's place.
const LISTED: usize = 10;

/// The columns of `whole` that the conversation has, its margin among them.
fn column(whole: Rect, most: Option<u16>) -> Rect {
    let width = most.map_or(whole.width, |most| whole.width.min(most));
    Rect {
        x: whole.x + (whole.width - width) / 2,
        width,
        ..whole
    }
}

/// The columns of the conversation and of the answer beside it. On a narrower terminal there
/// is no room beside it, and the answer lies over the conversation.
fn columns(whole: Rect, most: Option<u16>) -> (Rect, Option<Rect>) {
    if whole.width < BESIDE {
        return (column(whole, most), None);
    }
    let answer = (whole.width * 2 / 5).clamp(50, 80);
    let left = whole.width - answer;
    let width = most.map_or(left, |most| left.min(most));
    let band = Rect {
        x: whole.x + (left - width) / 2,
        width,
        ..whole
    };
    let beside = Rect {
        x: band.right(),
        width: answer - MARGIN,
        ..whole
    };
    (band, Some(beside))
}

/// `area` without its margin.
fn inset(area: Rect) -> Rect {
    if area.width <= 2 * MARGIN {
        return area;
    }
    Rect {
        x: area.x + MARGIN,
        width: area.width - 2 * MARGIN,
        ..area
    }
}

pub(crate) fn draw(frame: &mut Frame<'_>, view: &View<'_>) -> Settled {
    let mut settled = draw_all(frame, view);
    if let Some(rows) = &view.listed_keys {
        crate::page_keys::draw(frame, frame.area(), rows, view.palette);
    }
    if let Some(hover) = view.hover {
        hover.paint(frame, &settled.hits, view.palette);
    }
    if let Some(selection) = view.selection {
        settled.selected = settled
            .selected
            .or_else(|| selected::cells(frame.buffer_mut(), selection, view.palette));
    }
    settled
}

fn draw_all(frame: &mut Frame<'_>, view: &View<'_>) -> Settled {
    view.begins();
    let whole = frame.area();
    // A screen has the whole width, and so have the lines around it.
    let screened = view.screened();
    let (band, beside) = match view.aside.is_some() && !screened {
        true => columns(whole, view.max_width),
        false => (column(whole, view.max_width), None),
    };
    let area = inset(band);
    // The page goes down first, so everything after it draws over the theme's
    // background instead of the terminal's. A theme with no page, a terminal
    // with 16 colours and `NO_COLOR` all style it as nothing.
    frame
        .buffer_mut()
        .set_style(whole, view.palette.page_style());
    if let Some(screen) = view.cost {
        screen.sized(inset(whole).width);
    }
    // The status row is drawn before the page is, and teaches its keys.
    if let Some(rows) = browsed(view) {
        rows.at_width(inset(whole).width);
    }
    let worded = send(view).word.is_some();
    let asking = view.startup.is_some();
    let questioning = !asking && view.question.is_some();
    let modal = asking || questioning || view.permission.is_some();
    // The completion list takes its rows before the field asks for any: it stands
    // over the transcript, never over the field the reader is typing into.
    let dock = dock_rows(&view.steering, &view.unsent, &view.queued) as usize;
    let waiting = view.waiting.as_deref().filter(|_| !modal && !screened);
    let activity = if view.cut_off.is_some() { 2 } else { 1 };
    let activity = activity + usize::from(waiting.is_some());
    // What the activity takes beside its one row is no room for the rest either.
    let around = dock + activity - 1;
    let menu = view.menu.clone().filter(|_| !modal).map(|menu| {
        // One row of the field and its edges, and one of the conversation.
        let around = chrome(1, around, 1) + 1;
        menu.within((area.height as usize).saturating_sub(around).max(1))
    });
    let listing = menu.as_ref().map_or(0, |menu| menu.height() + 1);
    // One that came up in the middle of a line stands over the field, where that line goes
    // on; any other takes the field's place.
    let listed = view.picker.filter(|open| !open.typing);
    let over = view.picker.filter(|open| open.typing && !modal);
    let floor = match view.handoff.filter(|_| listing == 0) {
        // A long message leaves room for what is said of it.
        Some(screen) => {
            let said = crate::handoff::header(screen, area.width as usize, view.palette).len();
            said.min(area.height as usize / 3).max(TRANSCRIPT_FLOOR)
        }
        None if listing > 0 => 1,
        None => TRANSCRIPT_FLOOR,
    };
    let listing = over.map_or(listing, |open| open.shown(LISTED).len() + 2);
    // The earlier prompts take the list's rows, and their search the field's.
    let listing = match view.recall {
        Some(recall) => {
            let most = (area.height as usize).saturating_sub(chrome(1, around, 1) + 1);
            recall.height(area.width as usize, most) + 1
        }
        None => listing,
    };
    // A startup, permission, or owner question is the only thing to answer, so it may
    // take the room the transcript would keep: a short terminal still has to show the
    // question and its choices or the answer being typed.
    let most = match modal {
        true => (area.height as usize).saturating_sub(6 + around),
        false => (area.height as usize).saturating_sub(chrome(listing, around, floor)),
    };
    // The field grows upward with what is typed into it and stops before the
    // transcript would be left with nothing to show but its last row. What the
    // field cannot take it scrolls, so the caret's row is always drawn.
    let rows = if asking {
        startup_rows(view, area.width as usize, most)
    } else if let Some(ask) = view.permission {
        permission::rows(view, ask, area.width as usize, most)
    } else if questioning {
        question_rows(view, area.width as usize, most)
    } else if view.recall.is_some() || view.force_stop {
        1
    } else if let Some(open) = listed {
        open.shown(LISTED.min(most)).len()
    } else if let Some(fill) = view.inputs {
        fill.height(area.width as usize).clamp(1, most.max(1))
    } else {
        prompt_rows(view.prompt, area.width as usize, worded, most)
    };
    // The title and status rows are always there, so the transcript gives way
    // first: a surface without its chrome would not say where it is or what the
    // keys do, and an idle screen has nothing to show but its own last rows.
    // Widgets have what is left once the transcript has its rows, and no place on a screen.
    let taken = chrome(listing, around, floor) + rows;
    let lines = match screened {
        true => WidgetLines::within(&[], 0),
        false => WidgetLines::within(view.widgets, (area.height as usize).saturating_sub(taken)),
    };
    let of_widgets = |place| Some(lines.rows(place)).filter(|rows| *rows > 0);
    let of_widgets = |place| of_widgets(place).map(Constraint::Length);
    let heights = [
        of_widgets(WidgetPlace::Top),
        Some(Constraint::Length(1)),
        of_widgets(WidgetPlace::BelowTitle),
        Some(Constraint::Min(if modal { 0 } else { floor as u16 })),
        Some(Constraint::Length(dock as u16)),
        Some(Constraint::Length(activity as u16)),
        of_widgets(WidgetPlace::AboveField),
        Some(Constraint::Length(listing as u16)),
        Some(Constraint::Length((rows + 2) as u16)),
        of_widgets(WidgetPlace::BelowField),
        Some(Constraint::Length(1)),
        Some(Constraint::Length(1)),
        of_widgets(WidgetPlace::Bottom),
    ];
    // A place without a line is left out: on a screen too short for the rest it would have a
    // say in what gives way.
    let layout = Layout::vertical(heights.into_iter().flatten()).split(area);
    let mut areas = layout.iter().copied();
    let [
        top,
        title,
        below_title,
        transcript,
        dock_area,
        activity_area,
        above_field,
        list_area,
        field,
        below_field,
        attention,
        status,
        bottom,
    ] = heights.map(|height| height.and_then(|_| areas.next()).unwrap_or_default());
    for (area, place) in [
        (top, WidgetPlace::Top),
        (below_title, WidgetPlace::BelowTitle),
        (above_field, WidgetPlace::AboveField),
        (below_field, WidgetPlace::BelowField),
        (bottom, WidgetPlace::Bottom),
    ] {
        lines.draw(frame, area, place, view.widget_look(), |area, press| {
            view.press(area, 0, press);
        });
    }

    let wide = |row: Rect| match screened {
        true => Rect {
            y: row.y,
            height: row.height,
            ..inset(whole)
        },
        false => row,
    };
    draw_line(frame, wide(title), view, Which::Title);
    // The marks of the transcript hang in a cell of their own, so the margin at its left is
    // already there. The band of a message goes to both edges.
    let hang = |rect: Rect| Rect {
        x: band.x,
        width: band.width.saturating_sub(band.right() - area.right()),
        ..rect
    };
    let mut settled = draw_transcript(frame, hang(transcript), view);
    settled.answer_top = modal.then_some(field.y);
    // Where the message comes from stands in place of the conversation, which it is about.
    if let Some(screen) = view.handoff.filter(|_| !modal && !screened) {
        view.covers(hang(transcript));
        settled.hits = Hits::default();
        frame.render_widget(Clear, hang(transcript));
        frame
            .buffer_mut()
            .set_style(hang(transcript), view.palette.page_style());
        let above = Rect {
            y: transcript.y,
            height: transcript.height,
            ..inset(hang(transcript))
        };
        let lines = crate::handoff::header(screen, above.width as usize, view.palette);
        frame.render_widget(Paragraph::new(lines), above);
    }
    draw_dock(frame, hang(dock_area), view);
    let mut activity_area = activity_area;
    if let Some(waiting) = waiting
        && activity_area.height > 0
    {
        activity_area.height -= 1;
        let below = Rect {
            y: activity_area.bottom(),
            height: 1,
            ..activity_area
        };
        steps::draw_waiting(frame, hang(below), view, waiting);
    }
    draw_activity(frame, hang(activity_area), view);
    for x in area.right()..band.right() {
        for y in transcript.y..dock_area.bottom() {
            let bg = frame.buffer_mut()[(x - 1, y)].bg;
            frame.buffer_mut()[(x, y)].set_bg(bg);
        }
    }
    // After the margin took the ground beside it, which a selection is none of.
    settled.lights_up(frame, view.palette);
    if let Some(open) = over {
        draw_list(frame, list_area, view, open);
    } else if let Some(open) = &menu {
        draw_menu(frame, list_area, view, open);
    }
    if asking {
        draw_startup(frame, field, view, rows);
    } else if let Some(ask) = view.permission {
        permission::draw(
            frame,
            field,
            view,
            ask,
            rows,
            !view.on_a_screen() && view.browse.is_none(),
        );
    } else if questioning {
        draw_question(
            frame,
            field,
            view,
            rows,
            !view.on_a_screen() && view.browse.is_none(),
        );
    } else if let Some(recall) = view.recall {
        let rows = recall.draw(frame, list_area, view.palette);
        for (row, at) in rows {
            view.press(list_area, row, Press::Row(at));
        }
        let caret = recall.draw_search(frame, field, view.palette);
        frame.set_cursor_position(caret);
    } else if view.force_stop {
        settled.force_stop_shown = draw_force_stop(frame, field, view);
    } else if let Some(open) = listed {
        draw_list(frame, field, view, open);
    } else if let Some(fill) = view.inputs {
        if let Some(caret) = crate::fill::draw(frame, field, fill, view.palette) {
            frame.set_cursor_position(caret);
        }
    } else {
        draw_prompt(
            frame,
            field,
            view,
            rows,
            // Under a list that came up in the middle of a line, that is still where
            // letters go.
            !view.screened() && view.aside.is_none() && view.browse.is_none(),
        );
    }
    if view.browse.is_some() {
        dimmed(frame, field, view.palette);
    }
    // A screen takes the whole band between the title and the status row, field and
    // all: it is a surface of its own and not a box on the transcript.
    let band = Rect {
        height: attention.y.saturating_sub(transcript.y),
        ..wide(transcript)
    };
    if screened {
        view.covers(band);
    }
    if let Some(editor) = view.keybinds
        && let Some(caret) = crate::keybinds::draw(frame, band, editor, view.palette)
    {
        frame.set_cursor_position(caret);
    }
    if let Some(screen) = view.help
        && let Some(caret) = crate::help::draw(frame, band, screen, view.palette)
    {
        frame.set_cursor_position(caret);
    }
    if let Some(screen) = view.models
        && let Some(caret) = crate::models::draw(frame, band, screen, view.palette)
    {
        frame.set_cursor_position(caret);
    }
    if let Some(screen) = view.handing_off_to()
        && let Some(caret) = crate::handoff::draw(frame, band, screen, view.palette)
    {
        frame.set_cursor_position(caret);
    }
    if let Some(form) = view.form
        && let Some(caret) = crate::form::draw(frame, band, form, view.palette)
    {
        frame.set_cursor_position(caret);
    }
    if let Some(screen) = view.agents {
        // The list is a page and reaches as far down as one. A conversation leaves the
        // line of what needs the person free, as the prompt does.
        let under = u16::from(screen.list().is_some()) * attention.height;
        let band = Rect {
            height: band.height + under,
            ..band
        };
        crate::agents::draw(frame, band, screen, view.palette);
    }
    let around = crate::panes::Around {
        running: view.status.busy(),
        asks: view.behind.as_deref(),
    };
    if let Some(screen) = view.diff {
        crate::diff::draw(frame, band, screen, &around, view.palette);
    }
    if let Some(screen) = view.cost {
        crate::cost::draw(frame, band, screen, &around, view.palette);
    }
    if let Some(screen) = view.used {
        crate::usage::draw(frame, band, screen, &around, view.palette);
    }
    if let Some(screen) = view.sessions
        && let Some(caret) = crate::sessions::draw(frame, band, screen, view.palette, view.keys)
    {
        frame.set_cursor_position(caret);
    }
    if let Some(open) = view.aside {
        match beside {
            Some(area) => {
                view.covers(area);
                crate::aside::draw_in(frame, area, open, view.palette);
            }
            None => {
                // Down to the field, over the rows between it and the transcript.
                let band = Rect {
                    height: field.y.saturating_sub(transcript.y),
                    ..transcript
                };
                view.covers(band);
                crate::aside::draw(frame, band, open, view.palette);
            }
        }
    }
    if view.agents.is_none_or(|screen| screen.list().is_none()) {
        draw_attention(frame, wide(attention), view);
    }
    // After the answer, which says as it is drawn whether there is more of it to scroll to.
    draw_line(frame, wide(status), view, Which::Status);
    settled.line = wide(status).width;
    settled.screen = whole.height;
    // A page is the whole band between the title and the status row: it is what is
    // being read, not a box over the conversation, so the field, the dock and the
    // activity row are underneath it and come back as they were.
    if let Some(open) = view.page {
        let band = Rect {
            height: status.y.saturating_sub(transcript.y),
            ..band
        };
        view.covers(band);
        crate::pager::draw(frame, band, open, view.palette);
    }
    if let Some(question) = view.question.filter(|_| questioning)
        && view.permission.is_none()
        && view.browse.is_none()
        && question.is_covering()
    {
        let band = Rect {
            height: status.y.saturating_sub(transcript.y),
            ..band
        };
        view.covers(band);
        if let Some(review) = &question.review
            && let Some(caret) = crate::reviewing::draw(frame, band, review, view.palette)
        {
            frame.set_cursor_position(caret);
        }
        if let Some(reading) = &question.reading {
            crate::browser::reading::draw(
                frame,
                band,
                reading,
                question.standing.settled(),
                view.palette,
            );
        }
    }
    settled
}

/// Draw the list that completes what is typed.
fn draw_menu(frame: &mut Frame<'_>, area: Rect, view: &View<'_>, menu: &crate::menu::Menu) {
    crate::menu::draw(frame, area, menu, view.palette);
    for row in 0..menu.visible().len() {
        view.press(area, row + 1, Press::Row(menu.first + row));
    }
}

/// Draw the list that a command chooses from.
fn draw_list(frame: &mut Frame<'_>, area: Rect, view: &View<'_>, open: &Picker) {
    let rows = crate::picker::draw_in_field(frame, area, open, view.palette);
    for (row, at) in rows.into_iter().enumerate() {
        view.press(area, row + 1, Press::Row(at));
    }
}

/// Draw what is in `area` as something that has no keyboard now.
fn dimmed(frame: &mut Frame<'_>, area: Rect, palette: &Palette) {
    let dim = palette.style(Role::Dim);
    frame.buffer_mut().set_style(area, dim);
}

/// One piece of a chrome row: the spans that are drawn or dropped together.
type Piece = Vec<Span<'static>>;

/// The cells `pieces` take side by side, separated as `draw_row` separates them.
fn pieces_width(pieces: &[Piece], gap: usize) -> usize {
    let cells: usize = pieces
        .iter()
        .map(|piece| piece.iter().map(Span::width).sum::<usize>())
        .sum();
    if pieces.len() > 1 {
        cells + gap * (pieces.len() - 1)
    } else {
        cells
    }
}

/// `pieces` as one, with a ` / ` between them.
fn joined(pieces: &[Piece], palette: &Palette) -> Piece {
    let turns = |span: &Span<'_>| span.content == spinner();
    let mut one = Piece::new();
    // What turns does so for all of it, so it goes to the front.
    let mut turning = Piece::new();
    for (at, piece) in pieces.iter().enumerate() {
        if at > 0 {
            one.push(Span::styled(" / ", palette.style(Role::Faint)));
        }
        let mut piece = &piece[..];
        if at > 0 && piece.len() > 2 && turns(&piece[0]) {
            if turning.is_empty() {
                turning.extend(piece[..2].iter().cloned());
            }
            piece = &piece[2..];
        }
        one.extend(piece.iter().cloned());
    }
    turning.extend(one);
    turning
}

/// One piece on the right side of a chrome row, with whether it gives way before
/// other pieces when the row runs out of room.
struct RightPiece {
    spans: Piece,
    durable: bool,
    /// What a click on it does, with the first cell of it and how many have it.
    press: Option<(usize, usize, Press)>,
}

impl RightPiece {
    fn durable(spans: Piece) -> Self {
        Self {
            spans,
            durable: true,
            press: None,
        }
    }

    fn sheds_first(spans: Piece) -> Self {
        Self {
            spans,
            durable: false,
            press: None,
        }
    }
}

fn right_pieces_width(pieces: &[RightPiece], gap: usize) -> usize {
    let cells: usize = pieces
        .iter()
        .map(|piece| piece.spans.iter().map(Span::width).sum::<usize>())
        .sum();
    if pieces.len() > 1 {
        cells + gap * (pieces.len() - 1)
    } else {
        cells
    }
}

/// A chrome row: `left` against the left edge, `right` against the right one.
///
/// The left side is the row: a title has to say where you are and a status row has
/// to say what answers, so both keep their left and shed their right from the
/// front, giving up the key that matters least before the one that stops a turn.
/// A right piece marked `durable: false` sheds before any other right piece. What
/// is left over is clipped rather than taken away whole: a row that named nothing
/// would read as a surface that knows nothing.
fn draw_row(frame: &mut Frame<'_>, area: Rect, gap: usize, left: Vec<Piece>, right: Vec<Piece>) {
    draw_row_inner(
        frame,
        area,
        gap,
        left,
        right.into_iter().map(RightPiece::durable).collect(),
    );
}

fn draw_row_inner(
    frame: &mut Frame<'_>,
    area: Rect,
    gap: usize,
    mut left: Vec<Piece>,
    mut right: Vec<RightPiece>,
) {
    let room = area.width as usize;
    // The gap between the two sides, which is the width of one separation while
    // both have something in them.
    let between = |left: &[Piece], right: &[RightPiece]| -> usize {
        if left.is_empty() || right.is_empty() {
            0
        } else {
            gap
        }
    };
    let fits = |left: &[Piece], right: &[RightPiece]| -> bool {
        pieces_width(left, gap) + between(left, right) + right_pieces_width(right, gap) <= room
    };
    loop {
        if fits(&left, &right) {
            break;
        }
        // Whole pieces at a time, and the widest-purpose piece last: the keys go
        // from their front, then the detail trailing the left side, and only then
        // is what the row exists to say cut short.
        if let Some(index) = right.iter().position(|piece| !piece.durable) {
            right.remove(index);
        } else if !right.is_empty() {
            right.remove(0);
        } else if left.len() > 1 {
            left.pop();
        } else {
            break;
        }
    }
    if !fits(&left, &right) {
        let room_left =
            room.saturating_sub(right_pieces_width(&right, gap) + between(&left, &right));
        if let Some(last) = left.last_mut().and_then(|piece| piece.last_mut()) {
            last.content = clip(last.content.as_ref(), room_left).into();
        }
    }

    let (l, r) = (pieces_width(&left, gap), right_pieces_width(&right, gap));
    let space = " ".repeat(gap);
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (index, piece) in left.into_iter().enumerate() {
        if index > 0 {
            spans.push(Span::raw(space.clone()));
        }
        spans.extend(piece);
    }
    if r > 0 {
        // The gap the fit loop reserved, then the rest of the row. Padding to the
        // edge rather than to a minimum: a minimum that overflowed pushed the
        // right group's last cells off the row when it very nearly filled it.
        spans.push(Span::raw(" ".repeat(room.saturating_sub(l + r))));
        for (index, piece) in right.into_iter().enumerate() {
            if index > 0 {
                spans.push(Span::raw(space.clone()));
            }
            spans.extend(piece.spans);
        }
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// The mark before the branch name on the title row.
///
/// `⤷` (ARROW DOWN THEN RIGHT) is a line that comes down and turns away, which is
/// the branch drawn rather than implied: the row's other arrow is the field's `→`,
/// and a branch that pointed at the text would read as the same gesture. It is a
/// Narrow character, like everything else the surface draws, so the title row
/// measures the same on a terminal that widens ambiguous characters and one that
/// does not.
pub(crate) const BRANCH: char = '⤷';

/// The glyphs a command block is drawn with.
///
/// `$` starts the command's own row: what was asked for, in the surface's one
/// accent for chrome that is not prose. `↳` (DOWNWARDS ARROW WITH TIP RIGHTWARDS,
/// U+21B3) starts the second row, the command that was actually run — the branch
/// glyph's gesture one weight lighter, a line that came down and turned away, so a
/// command reads as a step below the turn that asked for it. Both are Narrow, so the
/// mark's cell measures one column whichever glyph is in it.
const CALL: char = '$';
const COMMAND: char = '↳';

/// The mark a thought takes: `◌` (DOTTED CIRCLE, U+25CC), drawn dimmed.
///
/// A thought is a block of its own the way a turn and a reply are, so it gets a mark
/// of its own rather than the column's empty cells: `◆` is the person and the
/// spinner or disc is the model's answer, and an outline is the model working towards one.
/// Dimmed, because it is the model's own aside and it sits over its own words.
const THOUGHT: char = '◌';

/// The mark a harness wake takes: `↵` (DOWNWARDS ARROW WITH CORNER LEFTWARDS,
/// U+21B5), the harness returning to the conversation after something it was
/// waiting on settled. Neutral width, so it stays one cell beside the other marks.
const ACTIVATED: char = '↵';

/// The mark of the session's goal: `◎` (BULLSEYE, U+25CE), in the color of how the goal
/// stands.
const GOAL: char = '◎';

/// The mark of another session of the user's: `&` (AMPERSAND, U+0026), in its own pink.
const SESSION: char = '&';
/// The most of a session's title in the row above the prompt, in cells.
const TITLE_SHOWN: usize = 40;

/// The mark the surface takes when it is waiting on the person: `?` (QUESTION
/// MARK, U+003F), ASCII and one cell.
const ASKED: char = '?';

/// The mark a warning or an error takes: `▲` (BLACK UP-POINTING TRIANGLE,
/// U+25B2), in the same cell every other mark takes.
///
/// It is East Asian **Ambiguous**, so on a terminal that widens ambiguous
/// characters it draws two cells and shifts the words one cell right. The words
/// stay wrapped to the body's width, which is what keeps the row inside the
/// surface; only the mark's own row moves.
pub(crate) const FAULT: char = '▲';

/// The mark a warning or error's hint and a feedback message take: `✦` (BLACK
/// FOUR POINTED STAR, U+2726), dim, in the same column as `▲`.
pub(crate) const HINT: char = '✦';

/// The mark a compaction outcome takes: `▰` (BLACK PARALLELOGRAM, U+25B0), dim
/// and unlabelled, in the same column as every other mark.
pub(crate) const COMPACTED: char = '▰';

/// The cell every mark on the surface sits in, and the cells a block's words start
/// after.
///
/// The turn's `◆`, the reply's spinner and disc, a command's `$` and `↳`, the notes'
/// `~`, `?`, `↵` and `▰`, and a warning or failure's `▲` all take the same
/// column, so the transcript has one ragged edge instead of one per block type. A
/// body starts in the cell after the mark, which is what makes a wrapped row and
/// its first row line up.
pub(crate) fn gutter() -> usize {
    match pictures::spinner::shown() {
        true => 3,
        // Three dots of text and the blank after them.
        false => 4,
    }
}

/// The title line or the status line, as config arranges it.
///
/// What Servo adds of itself is what a person would otherwise be lost without: the keys of
/// whatever has the keyboard, when the line does not teach them or a program has all of it,
/// and what a screen says of itself.
fn draw_line(frame: &mut Frame<'_>, area: Rect, view: &View<'_>, which: Which) {
    let palette = view.palette;
    let mut line = crate::readout::fill(which, view.rows, &view.facts, view.printed);
    let mut boxed = false;
    if which == Which::Status {
        // What the line says of the session behind the list would be read as said of the
        // one under the cursor.
        if let Some(screen) = view.sessions {
            let folder = screen.folder();
            let machine = screen.machine().filter(|_| !folder.is_empty());
            let mut said: Vec<Word> = machine
                .map(|it| Word::new(format!("{}:", crate::app::plain(&it.name)), Role::Steer))
                .into_iter()
                .collect();
            said.push(Word::new(folder, Role::Dim));
            line = Filled {
                left: vec![Item::Said(said)],
                right: vec![Item::Hints],
                ..Filled::default()
            };
            if let Some(editing) = view.facts.vim {
                line.left
                    .push(Item::Said(vec![Word::new(editing, Role::Dim)]));
            }
        }
        // While an earlier prompt is looked for, or can be left again, that is what the
        // line says.
        if let Some(said) = view.recall.map(Recall::count).or(view.way_back.clone()) {
            line = Filled {
                left: vec![Item::Said(vec![Word::new(said, Role::Dim)])],
                right: vec![Item::Hints],
                ..Filled::default()
            };
        }
        boxed = view.boxed();
        let taught = Which::BOTH
            .into_iter()
            .filter(|other| *other != which)
            .any(|other| {
                crate::readout::fill(other, view.rows, &view.facts, view.printed).teaches()
            });
        if boxed && !taught && !line.teaches() {
            line.right = vec![Item::Hints];
        }
    }
    let pieces = |items: Vec<Item>| -> Vec<RightPiece> {
        items
            .into_iter()
            .flat_map(|item| match item {
                Item::Hints => hint_pieces(view),
                Item::Said(said) => vec![RightPiece::durable(
                    said.into_iter()
                        .map(|word| {
                            let style = palette.style(word.role);
                            let style = match word.bold {
                                true => style.add_modifier(Modifier::BOLD),
                                false => style,
                            };
                            Span::styled(word.text, style)
                        })
                        .collect(),
                )],
            })
            .collect()
    };
    let (mut left, mut center, right) =
        (pieces(line.left), pieces(line.center), pieces(line.right));
    if which == Which::Status && view.shows_entries() {
        left.extend(entries(view));
    }
    let told = browsed(view).and_then(Browser::told);
    let working = view.page.and_then(Pager::working);
    if let Some(said) = told.or(working).filter(|_| which == Which::Status) {
        let mut told = vec![Span::styled(said.to_owned(), palette.style(Role::Prose))];
        if working.is_some() {
            let turning = spinner();
            told.insert(
                0,
                Span::styled(format!("{turning} "), palette.style(Role::Dim)),
            );
        }
        let around = right_pieces_width(&left, GAP) + right_pieces_width(&center, GAP) + 2 * GAP;
        let wide: usize = told.iter().map(Span::width).sum();
        // It is soon gone again, so what always stands here makes way for it.
        if around + wide > usize::from(area.width) {
            left.clear();
            center.clear();
        }
        left.push(RightPiece::durable(told));
        boxed = false;
    }
    let give = match which {
        Which::Title => Give::LongLeft,
        Which::Status if boxed => Give::LeftBeforeRight,
        Which::Status => Give::RightBeforeLeft,
    };
    for (at, width, press) in draw_groups(frame, area, left, center, right, give) {
        let x = area.x + at as u16;
        let piece = Rect::new(x, area.y, width as u16, 1).intersection(area);
        view.press(piece, 0, press);
    }
}

/// What widgets have beside the model, each a piece that goes before anything else does.
fn entries<'a>(view: &'a View<'_>) -> impl Iterator<Item = RightPiece> + 'a {
    let shown = view.widgets.iter().filter(|it| !it.entry.is_empty());
    shown.map(|widget| {
        let mut piece = RightPiece::sheds_first(Vec::new());
        let mut at = 0;
        for (span, does) in crate::widgets::parts(&widget.entry, view.widget_look()) {
            let wide = span.width();
            if let Some(does) = does.filter(|_| piece.press.is_none()) {
                piece.press = Some((at, wide, Press::Widget(widget.name.clone(), does)));
            }
            at += wide;
            piece.spans.push(span);
        }
        piece
    })
}

/// The cells that a folder and a branch keep while they are cut for the figures beside them.
const PLACE_MIN: usize = 40;

/// What gives way on a row once its center is gone.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Give {
    /// The right, from its first piece, and then the left, from its last.
    RightBeforeLeft,
    /// The left first, for the keys of a box.
    LeftBeforeRight,
    /// The last piece of the left is first cut to [`PLACE_MIN`], and then as
    /// [`Self::RightBeforeLeft`].
    LongLeft,
}

/// The keys that work now, each a piece.
fn hint_pieces(view: &View<'_>) -> Vec<RightPiece> {
    let clicks = view.hover.and_then(|hover| hover.does).map(|does| {
        let hint = Hint {
            keys: vec!["Click".to_owned()],
            verb: does.into(),
        };
        // It goes before any key does.
        RightPiece::sheds_first(hint_piece(view.palette, &hint))
    });
    let browses = browsed(view).is_some();
    let guarded = view.guarded();
    // A question on the page has its own keys.
    let page = view.page.filter(|page| page.question().is_none());
    let page = page.and_then(Pager::browser);
    let keys = control_hints(view);
    let keys = keys.iter().map(|hint| {
        let piece = hint_piece(view.palette, hint);
        // A click writes the new line that the terminal has no key for.
        let breaks = || {
            view.keys
                .first(KeyAction::Newline)
                .filter(|_| hint.keys == [BREAKS])
        };
        let key = Key::drawn_as(&hint.keys).or_else(breaks);
        let key = key.filter(|key| !guarded || !key.is_plain(KeyCode::Enter));
        let named = hint.keys.join("+");
        let key = key.filter(|_| !page.is_some_and(|page| page.takes_key(&named, &hint.verb)));
        let wide = piece.iter().map(Span::width).sum();
        RightPiece {
            durable: !browses || hint.keys.iter().any(|key| Browser::keeps(key)),
            press: key.map(|key| (0, wide, Press::Key(key.event()))),
            ..RightPiece::durable(piece)
        }
    });
    clicks.into_iter().chain(keys).collect()
}

/// Draw three groups of pieces on one row, the center one in the middle of it.
///
/// What does not fit goes whole: what a widget has beside the model from its last piece,
/// then the center from its last, then the right from its
/// first, so that the key that leaves goes last, then the left from its last while one
/// remains, which is cut. `give` says where that differs.
///
/// Returns where the keys are that a click on the row is, each with its width.
fn draw_groups(
    frame: &mut Frame<'_>,
    area: Rect,
    mut left: Vec<RightPiece>,
    mut center: Vec<RightPiece>,
    mut right: Vec<RightPiece>,
    give: Give,
) -> Vec<(usize, usize, Press)> {
    let room = area.width as usize;
    let taken = |group: &[RightPiece]| right_pieces_width(group, GAP);
    let fits = |left: &[RightPiece], center: &[RightPiece], right: &[RightPiece]| {
        let between = |one: bool, gap| if one { gap } else { 0 };
        let spare = match left.last() {
            Some(last) if give == Give::LongLeft && center.is_empty() => {
                right_pieces_width(std::slice::from_ref(last), GAP).saturating_sub(PLACE_MIN)
            }
            _ => 0,
        };
        taken(left) - spare
            + taken(right)
            + between(!left.is_empty() && !right.is_empty(), GAP)
            + taken(center)
            + between(!center.is_empty(), 2 * GAP)
            <= room
    };
    while !fits(&left, &center, &right) {
        if let Some(at) = left.iter().rposition(|piece| !piece.durable) {
            left.remove(at);
        } else if center.pop().is_some() {
        } else if let Some(at) = right.iter().position(|piece| !piece.durable) {
            right.remove(at);
        } else if give == Give::LeftBeforeRight && !left.is_empty() {
            left.pop();
        } else if !right.is_empty() {
            right.remove(0);
        } else if left.len() > 1 {
            left.pop();
        } else {
            break;
        }
    }
    let mut presses = Vec::new();
    let mut line = |mut from: usize, group: Vec<RightPiece>| {
        let mut spans: Piece = Vec::new();
        for (at, piece) in group.into_iter().enumerate() {
            if at > 0 {
                spans.push(Span::raw(" ".repeat(GAP)));
                from += GAP;
            }
            let width: usize = piece.spans.iter().map(Span::width).sum();
            let press = piece.press;
            presses.extend(press.map(|(at, wide, press)| (from + at, wide, press)));
            from += width;
            spans.extend(piece.spans);
        }
        spans
    };
    let (before, middle, after) = (taken(&left), taken(&center), taken(&right));
    let mut spans = line(0, left);
    let left_room = match after {
        0 => room,
        _ => room.saturating_sub(after + GAP),
    };
    if before > left_room {
        spans = cut_spans(spans, left_room);
    }
    let mut at = spans.iter().map(Span::width).sum::<usize>();
    if middle > 0 {
        let most = room - after - middle - GAP;
        let start = ((room - middle) / 2).max(before + GAP).min(most);
        spans.push(Span::raw(" ".repeat(start - at)));
        spans.extend(line(start, center));
        at = start + middle;
    }
    if after > 0 {
        spans.push(Span::raw(" ".repeat(room - after - at)));
        spans.extend(line(room - after, right));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
    presses
}

/// As much of `spans` as `room` cells hold, the last of them an ellipsis.
fn cut_spans(spans: Piece, room: usize) -> Piece {
    let mut left = room;
    let mut kept = Vec::new();
    for mut span in spans {
        let width = span.width();
        if width > left {
            span.content = clip(span.content.as_ref(), left).into();
            kept.push(span);
            break;
        }
        left -= width;
        kept.push(span);
    }
    kept
}

/// A hint as the row draws it: each cap bright, the chord joined with a dim `+`, and
/// the verb behind it dimmer still, so a row of keys reads as keys and not as words.
fn hint_piece(palette: &Palette, hint: &Hint) -> Piece {
    let mut piece: Piece = Vec::new();
    for (index, key) in hint.keys.iter().enumerate() {
        if index > 0 {
            piece.push(Span::styled("+", palette.style(Role::Dim)));
        }
        piece.push(Span::styled(key.clone(), palette.style(Role::Prose)));
    }
    piece.push(Span::raw(" "));
    piece.push(Span::styled(
        hint.verb.to_string(),
        palette.style(Role::Dim),
    ));
    piece
}

/// A key's caps as one word, an arrow key as its arrow.
fn arrow(key: &crate::keymap::Key) -> String {
    match key.caps().join("+").as_str() {
        "Left" => "←".to_owned(),
        "Right" => "→".to_owned(),
        other => other.to_owned(),
    }
}

/// One control the status row teaches: the keys that do it, and what it does.
struct Hint {
    /// Each cap of the chord, joined with `+` when it is drawn.
    keys: Vec<String>,
    /// What it does, one word, in the dim tone behind the caps.
    verb: Cow<'static, str>,
}

/// How the new line is taught that every terminal can send.
const BREAKS: &str = "\\ Enter";

/// The caps that teach `action`, none when it has no key. A new line has one in every
/// terminal: `\` and then `Enter`, where none of its keys can be sent.
fn caps_of(view: &View<'_>, action: KeyAction) -> Option<Vec<String>> {
    let first = view.keys.first(action)?;
    let breaks = matches!(action, KeyAction::Newline | KeyAction::QuestionNewline);
    if !breaks {
        return Some(first.caps());
    }
    let sent = view.keys.teachable(action, view.enhanced_keys);
    Some(sent.map_or_else(|| vec![BREAKS.to_owned()], Key::caps))
}

/// `hint` with the word that the question has for what its key does, if it has one.
fn own_word(hint: Option<Hint>, word: &Option<String>) -> Option<Hint> {
    let mut hint = hint?;
    if let Some(word) = word {
        let word = servo_agent_plugin_sdk::without_escapes(word).into_owned();
        hint.verb = word.into();
    }
    Some(hint)
}

/// The keys that a page teaches itself.
fn page_hints(hints: Vec<(String, String)>) -> Vec<Hint> {
    let hint = |(key, verb): (String, String)| Hint {
        keys: key.split('+').map(str::to_owned).collect(),
        verb: verb.into(),
    };
    hints.into_iter().map(hint).collect()
}

/// The rows to look through that are on screen, on a page or as the `/agents` list.
fn browsed<'a>(view: &View<'a>) -> Option<&'a Browser> {
    let list = view.agents.and_then(crate::agents::Screen::list);
    view.page.or(list).and_then(Pager::browser)
}

/// The keys worth teaching right now, at most four, chosen by what has the
/// keyboard.
///
/// The row teaches what the next keypress can do, so it answers to the focus: a
/// list standing open over the field is moved through with the arrows and taken
/// with `Tab` — or, when it has nothing to offer and the arrows walk history
/// instead, closed with `Esc` alone — a picker holds the whole surface and is
/// moved through with `j`/`k` and closed with `Esc`, a floated answer is closed with
/// `Esc` and has its scroll keys on its own top edge, a page does the same and says
/// whether `Esc` closes it or only leaves the row it opened, a startup question takes the
/// arrows to choose and `Enter`/`Esc` to confirm or decline, and the field, the focus
/// nearly all of the time, takes `Shift+Enter` for a new line and `Ctrl+O` for a
/// command's output. `Ctrl+Enter` joins them only while a turn is running, because
/// that is the one time it changes what the next line does, and it names the one
/// thing `Enter` does not. A verb starts with a capital, like every other word the
/// surface writes about itself.
///
/// The keys are the ones the keymap holds, so a person who moved one is taught
/// where it went, and a hint whose action has no key is left out rather than
/// teaching a key that does nothing.
///
/// Order is read left to right and shed from the front, so each list ends on the
/// key that leaves: `Esc` out of a list, and the field's own last word.
fn control_hints(view: &View<'_>) -> Vec<Hint> {
    let keys = view.keys;
    // These two screens have keys of their own, which are not bindings.
    let piece = |keys: &[&str], verb: &'static str| Hint {
        keys: crate::keymap::caps(keys),
        verb: verb.into(),
    };
    if let Some(screen) = view.help {
        use crate::help::Mode;
        let opens = |reads| match reads {
            true => "Open",
            false => "Write in prompt",
        };
        let moves = || Some(piece(&["\u{2191}\u{2193}"], "Move"));
        let search = || Some(piece(&["/"], "Search"));
        return match screen.mode() {
            Mode::Topics { opens } => [
                moves(),
                opens.then(|| piece(&["Enter"], "Open")),
                search(),
                Some(piece(&["Esc"], "Close")),
            ],
            Mode::Items { reads, any } => [
                any.then(moves).flatten(),
                any.then(|| piece(&["Enter"], opens(reads))),
                search(),
                Some(piece(&["Esc"], "All topics")),
            ],
            Mode::Search { reads, any } => [
                any.then(moves).flatten(),
                any.then(|| piece(&["Enter"], opens(reads))),
                Some(piece(&["Esc"], "Clear")),
                None,
            ],
            Mode::Reading => [
                Some(piece(&["Enter"], opens(false))),
                search(),
                Some(piece(&["Esc"], "Back")),
                None,
            ],
        }
        .into_iter()
        .flatten()
        .collect();
    }
    if let Some(editor) = view.keybinds {
        return match editor.mode() {
            crate::keybinds::Mode::Browse => vec![
                piece(&["Enter"], "Rebind"),
                piece(&["Ctrl", "R"], "Reset"),
                piece(&["Esc"], if editor.searching() { "Back" } else { "Close" }),
            ],
            crate::keybinds::Mode::Capture(_) => vec![piece(&["Esc"], "Cancel")],
            crate::keybinds::Mode::Confirm { .. } => {
                vec![piece(&["Enter"], "Move"), piece(&["Esc"], "Keep")]
            }
        };
    }
    if let Some(form) = view.form {
        let hints = form.hints().into_iter().map(|(keys, verb)| Hint {
            keys: crate::keymap::caps(keys),
            verb,
        });
        return hints.collect();
    }
    let screen = view.models.map(crate::models::Models::hints);
    let inputs = || view.inputs.map(crate::fill::Fill::hints);
    let handoff = || view.handoff.map(crate::handoff::Screen::hints);
    if let Some(hints) = screen.or_else(inputs).or_else(handoff) {
        let hints = hints.into_iter().map(|(keys, verb)| Hint {
            keys: crate::keymap::caps(keys),
            verb: verb.into(),
        });
        return hints.collect();
    }
    let hint = |action: KeyAction, verb: &'static str| {
        caps_of(view, action).map(|keys| Hint {
            keys,
            verb: verb.into(),
        })
    };
    if view.startup.is_some() {
        let approval = (
            KeyAction::ApprovalPrevious,
            KeyAction::ApprovalNext,
            KeyAction::ApprovalChoose,
        );
        let ((previous, next, choose), leave, refuse) = if view.approving {
            (approval, KeyAction::ApprovalDeny, "Decline")
        } else if view.leaving {
            (
                (
                    KeyAction::PickerPrevious,
                    KeyAction::PickerNext,
                    KeyAction::PickerChoose,
                ),
                KeyAction::PickerCancel,
                "Cancel",
            )
        } else {
            (approval, KeyAction::PickerCancel, "Decline")
        };
        return [
            moving(keys, previous, next),
            // With no choice marked there is nothing for the key to take.
            hint(choose, "Choose").filter(|_| view.startup_pick.is_some()),
            hint(leave, refuse),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    if let Some(ask) = view.permission {
        return permission::hints(view, ask);
    }
    if let Some(question) = view.question
        && view.startup.is_none()
    {
        if let Some(review) = &question.review {
            let named = |of| match of {
                crate::reviewing::Keys::Fixed(name) => name.split('+').map(str::to_owned).collect(),
                crate::reviewing::Keys::Of(action, _) => caps_of(view, action).unwrap_or_default(),
            };
            let hints = review.hints().into_iter().map(|(keys, verb)| Hint {
                keys: named(keys),
                verb: verb.into(),
            });
            return hints.filter(|hint| !hint.keys.is_empty()).collect();
        }
        if question.reading.is_some() {
            let moves = ReadFirst::KEYS.map(|(keys, verb)| Hint {
                keys: vec![keys.to_owned()],
                verb: verb.into(),
            });
            let answers = [
                hint(KeyAction::QuestionSubmit, "Answer"),
                hint(KeyAction::QuestionDecline, "Decline"),
            ];
            return moves
                .into_iter()
                .chain(answers.into_iter().flatten())
                .collect();
        }
        if question.several.is_some() || question.later {
            return steps::hints(view, question);
        }
        let look = &question.look;
        let submit = |usual| own_word(hint(KeyAction::QuestionSubmit, usual), &look.submit);
        let decline = own_word(hint(KeyAction::QuestionDecline, "Decline"), &look.decline);
        if question.is_choice() {
            if question.context_focused {
                return [
                    hint(KeyAction::QuestionSubmit, "Submit"),
                    hint(KeyAction::QuestionNewline, "Newline"),
                    Some(Hint {
                        keys: vec!["Tab".to_owned()],
                        verb: "Choices".into(),
                    }),
                    decline,
                ]
                .into_iter()
                .flatten()
                .collect();
            }
            let move_hint = Some(Hint {
                keys: vec!["↑↓".to_owned()],
                verb: "Move".into(),
            });
            let context = (!question.look.only_choices).then(|| Hint {
                keys: vec!["Tab".to_owned()],
                verb: "Context".into(),
            });
            if question.multiple {
                let toggle = Hint {
                    keys: vec!["Space".to_owned()],
                    verb: "Toggle".into(),
                };
                return [move_hint, Some(toggle), submit("Submit"), context, decline]
                    .into_iter()
                    .flatten()
                    .collect();
            }
            return [move_hint, submit("Choose"), context, decline]
                .into_iter()
                .flatten()
                .collect();
        }
        return [
            submit("Submit"),
            hint(KeyAction::QuestionNewline, "Newline").filter(|_| !question.look.one_line),
            decline,
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    let both = |one: KeyAction, other: KeyAction, verb: &'static str| {
        let (one, other) = (keys.first(one)?, keys.first(other)?);
        // `[ ]` and `← →` are one hint for two keys, so they are not joined as a chord.
        Some(Hint {
            keys: vec![format!("{} {}", arrow(&one), arrow(&other))],
            verb: verb.into(),
        })
    };
    if let Some(screen) = view.diff {
        use crate::diff::Mode;
        let typed = |cap: &str, verb: &'static str| {
            Some(Hint {
                keys: vec![cap.to_owned()],
                verb: verb.into(),
            })
        };
        let unsent = screen.unsent();
        let send = hint(KeyAction::DiffSend, "")
            .filter(|_| unsent > 0)
            .map(|hint| Hint {
                verb: format!("Send {unsent}").into(),
                ..hint
            });
        return match screen.mode() {
            Mode::Finding => vec![typed("Enter", "Keep"), typed("Esc", "Clear")],
            Mode::Writing => vec![typed("Enter", "Save"), typed("Esc", "Cancel")],
            Mode::List {
                on,
                tabs,
                caused,
                leave,
            } => vec![
                on.and_then(|verb| hint(KeyAction::DiffOpen, verb)),
                hint(KeyAction::DiffNextView, "View").filter(|_| tabs),
                hint(KeyAction::DiffFind, "Find").filter(|_| on.is_some()),
                hint(KeyAction::DiffInspect, "Why it changed").filter(|_| caused),
                send,
                hint(KeyAction::DiffClose, leave),
            ],
            Mode::Open {
                changes,
                selecting,
                commented,
            } => vec![
                both(
                    KeyAction::DiffPreviousChange,
                    KeyAction::DiffNextChange,
                    "Change",
                )
                .filter(|_| changes),
                both(KeyAction::DiffPreviousFile, KeyAction::DiffNextFile, "File"),
                hint(KeyAction::DiffEdit, "Editor"),
                hint(
                    KeyAction::DiffSelect,
                    match selecting {
                        true => "End selection",
                        false => "Select",
                    },
                )
                .filter(|_| changes),
                hint(
                    KeyAction::DiffComment,
                    match commented {
                        true => "Edit comment",
                        false => "Comment",
                    },
                )
                .filter(|_| changes),
                send,
                hint(KeyAction::DiffClose, "Back to files").filter(|_| !selecting),
            ],
        }
        .into_iter()
        .flatten()
        .collect();
    }
    if let Some(screen) = view.cost {
        let mode = screen.mode();
        let leave = if mode.open { "Back to list" } else { "Close" };
        return [
            mode.on.and_then(|verb| hint(KeyAction::CostOpen, verb)),
            hint(KeyAction::CostNextView, "View").filter(|_| !mode.open),
            hint(KeyAction::CostClose, leave),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    if let Some(screen) = view.used {
        let mode = screen.mode();
        return [
            mode.on.and_then(|verb| hint(KeyAction::UsageOpen, verb)),
            both(KeyAction::UsageShorter, KeyAction::UsageLonger, "Period")
                .filter(|_| mode.periods),
            hint(KeyAction::UsageNextScope, "Scope").filter(|_| mode.scopes),
            hint(KeyAction::UsageClose, mode.leave),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    if let Some(browse) = view.browse {
        return browse_hints(view, browse);
    }
    if let Some(screen) = view.agents {
        if let Some(app) = screen.open_app().filter(|app| app.browses()) {
            return control_hints(&View::from(app));
        }
        if let Some(hints) = screen.list().and_then(Pager::hints) {
            return page_hints(hints);
        }
        return [
            hint(KeyAction::Browse, "Browse"),
            hint(KeyAction::Submit, "Send"),
            hint(KeyAction::Cancel, "Back"),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    if let Some(screen) = view.sessions {
        use crate::sessions::{Hit, Mode};
        return match screen.mode() {
            Mode::List { any } => vec![
                hint(KeyAction::SessionsNew, "New"),
                hint(KeyAction::SessionsPreview, "Preview").filter(|_| any),
                hint(KeyAction::SessionsOpen, "Open").filter(|_| any),
                hint(KeyAction::SessionsDelete, "Delete").filter(|_| screen.can_delete()),
                hint(KeyAction::SessionsMore, "More"),
            ],
            Mode::Search(hit) => vec![
                hint(
                    KeyAction::SessionsOpen,
                    match hit {
                        Hit::Said => "Open at match",
                        _ => "Open",
                    },
                )
                .filter(|_| hit != Hit::Nothing),
                hint(KeyAction::SessionsPreview, "Preview").filter(|_| hit != Hit::Nothing),
                hint(KeyAction::SessionsScope, screen.other_scope()),
                hint(KeyAction::SessionsMore, "More"),
                hint(KeyAction::SessionsClose, "Clear"),
            ],
            Mode::Confirm => vec![
                hint(KeyAction::SessionsOpen, "Stop"),
                hint(KeyAction::SessionsClose, "Keep"),
            ],
            Mode::Delete => vec![
                hint(KeyAction::SessionsOpen, "Delete"),
                hint(KeyAction::SessionsClose, "Keep"),
            ],
            Mode::Reading => vec![hint(KeyAction::SessionsClose, "Back")],
            Mode::Preview(foot) => preview_hints(keys, screen, foot),
            // The box says which keys it answers to.
            Mode::More => Vec::new(),
            Mode::Rename => vec![
                hint(KeyAction::SessionsOpen, "Save"),
                hint(KeyAction::SessionsClose, "Back"),
            ],
            Mode::Task => vec![
                hint(KeyAction::Submit, "Start"),
                keys.teachable(KeyAction::SubmitAlternate, view.enhanced_keys)
                    .map(|key| Hint {
                        keys: key.caps(),
                        verb: "Start and open".into(),
                    }),
                hint(KeyAction::SessionsScope, "Folder"),
                hint(KeyAction::SessionsClose, "Back"),
            ],
            Mode::Folder => vec![
                hint(KeyAction::SessionsOpen, "Choose"),
                hint(KeyAction::SessionsClose, "Back"),
            ],
            Mode::Starting => vec![hint(KeyAction::SessionsClose, "Back")],
            Mode::Opening { left } => vec![hint(KeyAction::SessionsClose, "Back").filter(|_| left)],
        }
        .into_iter()
        .flatten()
        .collect();
    }
    if view.force_stop {
        return [
            hint(KeyAction::ForceStopConfirm, "Force-stop"),
            hint(KeyAction::ForceStopCancel, "Cancel"),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    if let Some(hints) = view.page.and_then(Pager::hints) {
        return page_hints(hints);
    }
    if let Some(page) = view.page {
        let esc = Hint {
            keys: vec!["Esc".to_owned()],
            verb: if page.mode() == Mode::Detail {
                "Back".into()
            } else {
                "Close".into()
            },
        };
        return match page.mode() {
            Mode::List => vec![
                Hint {
                    keys: vec!["↑↓".to_owned()],
                    verb: "Move".into(),
                },
                Hint {
                    keys: vec!["Enter".to_owned()],
                    verb: "Open".into(),
                },
                esc,
            ],
            Mode::Browse => Vec::new(),
            Mode::Read | Mode::Detail => vec![
                Hint {
                    keys: vec!["↑↓".to_owned()],
                    verb: "Scroll".into(),
                },
                Hint {
                    keys: vec!["PgUp/PgDn".to_owned()],
                    verb: "Page".into(),
                },
                esc,
            ],
        };
    }
    if view.dictating && view.aside.is_none() {
        return [
            hint(KeyAction::Dictate, "Stop"),
            hint(KeyAction::Cancel, "Discard"),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    // Only what the next key does: the field's keys are not that while an answer is up.
    if let Some(open) = view.aside {
        let state = match &open.state {
            crate::aside::State::Pending => vec![hint(KeyAction::AsideStop, "Stop")],
            crate::aside::State::Answered(_) => vec![
                crate::picker::moving(keys, KeyAction::AsideScrollUp, KeyAction::AsideScrollDown)
                    .filter(|_| open.overflows())
                    .map(|cap| Hint {
                        keys: vec![cap],
                        verb: "Scroll".into(),
                    }),
                hint(KeyAction::AsideCopy, "Copy"),
                hint(KeyAction::AsideInsert, "Put in prompt"),
            ],
            crate::aside::State::Failed { .. } => vec![
                open.retries()
                    .and_then(|_| hint(KeyAction::AsideRetry, "Ask again")),
            ],
        };
        let close = keys.closing().map(|key| Hint {
            keys: key.caps(),
            verb: "Close".into(),
        });
        return state.into_iter().chain([close]).flatten().collect();
    }
    if let Some(open) = view.picker {
        let [previous, next, choose] = picker::keys_of(open.typing);
        return [
            moving(keys, previous, next),
            hint(choose, "Choose"),
            hint(KeyAction::PickerCancel, "Close"),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    if let Some(recall) = view.recall {
        let any = recall.any();
        return [
            hint(KeyAction::SearchPrompts, "Older").filter(|_| any),
            hint(KeyAction::Submit, "Put in prompt").filter(|_| any),
            hint(KeyAction::Cancel, "Close"),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    if let Some(menu) = &view.menu {
        // A list with nothing to offer draws the box that says so, and the arrows
        // walk the line's history rather than rows that are not there: the only
        // key it can teach is the one that closes it.
        if menu.rows.is_empty() {
            return hint(KeyAction::CompletionClose, "Close")
                .into_iter()
                .collect();
        }
        return [
            moving(
                keys,
                KeyAction::CompletionPrevious,
                KeyAction::CompletionNext,
            ),
            hint(
                KeyAction::Complete,
                match menu.finishes() {
                    true => "Run",
                    false
                        if menu
                            .picked()
                            .is_some_and(|row| row.kind == crate::menu::Kind::Word) =>
                    {
                        "Replace"
                    }
                    false if menu.word().is_some() => "Add",
                    false => "Select",
                },
            ),
            hint(KeyAction::CompletionClose, "Close"),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    if let Some(open) = view.open {
        let (does, leaves) = match open.emptied {
            true => ("Drop", "Keep"),
            false if view.status.busy() => ("Queue", "Cancel"),
            false if view.shell => ("Run", "Cancel"),
            false => ("Send", "Cancel"),
        };
        return [
            hint(KeyAction::Newline, "Newline"),
            hint(KeyAction::Submit, does),
            hint(KeyAction::Cancel, leaves),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    // While such a command runs the key does something else than it does at any other
    // time. The rest of the field's keys do what they always do, and are not taught.
    if view.cancellable {
        return hint(KeyAction::Cancel, "Cancel").into_iter().collect();
    }
    // A line that opens with `!` is a command the next `Enter` runs rather than a
    // turn it sends, which is not what the key does anywhere else.
    if view.shell && !view.status.busy() {
        return [
            hint(KeyAction::Submit, "Run"),
            hint(KeyAction::Newline, "Newline"),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    let opens = view.opens.and_then(|end| match end {
        End::First => hint(KeyAction::EditFirstQueued, "Edit"),
        End::Last => hint(KeyAction::EditLastQueued, "Edit"),
    });
    let mut hints: Vec<Hint> = [
        // It gives its place up to the key for a message that waits: the row has four.
        hint(KeyAction::Newline, "Newline").filter(|_| opens.is_none()),
        hint(KeyAction::Spelling, "Spelling").filter(|_| {
            let mut doubts = view.doubts.iter();
            doubts.any(|(_, doubt)| *doubt == crate::proof::Doubt::Misspelled)
        }),
        hint(KeyAction::Browse, "Browse"),
    ]
    .into_iter()
    .flatten()
    .collect();
    if view.status.busy()
        && let Some(key) = keys.teachable(KeyAction::SubmitAlternate, view.enhanced_keys)
    {
        // The alternate submit teaches what it does that `Enter` does not.
        hints.push(Hint {
            keys: key.caps(),
            verb: match view.submit_while_running.inverse() {
                SubmitWhileRunning::Steer => "Steer".into(),
                SubmitWhileRunning::Queue => "Queue".into(),
                _ => "Submit".into(),
            },
        });
    }
    hints.extend(opens);
    if view.agents_held {
        hints.extend(hint(KeyAction::AnswerAgent, "Answer"));
    }
    hints
}

/// The keys while the cursor is in the transcript.
fn browse_hints(view: &View<'_>, browse: &Browse) -> Vec<Hint> {
    let hint = |action: KeyAction, verb: &'static str| {
        view.keys.first(action).map(|key| Hint {
            keys: key.caps(),
            verb: verb.into(),
        })
    };
    // While words are written its keys are not bindings.
    let piece = |key: &str, verb: &'static str| {
        Some(Hint {
            keys: vec![key.to_owned()],
            verb: verb.into(),
        })
    };
    let (opens, open, copies) = view.spot_opens.unwrap_or_default();
    let does = match (opens, copies) {
        (true, _) if open => hint(KeyAction::BrowseToggle, "Close"),
        (true, _) => hint(KeyAction::BrowseToggle, "Open"),
        (false, true) => hint(KeyAction::BrowseCopy, "Copy"),
        (false, false) => None,
    };
    let hints = match &browse.find {
        Some(find) if find.typing => [
            piece("Enter", "Done").filter(|_| find.count().is_some()),
            piece("Esc", "Cancel"),
            None,
            None,
        ],
        Some(_) => [
            does,
            hint(KeyAction::BrowseNextMatch, "Next"),
            hint(KeyAction::BrowsePreviousMatch, "Previous"),
            hint(KeyAction::BrowseBack, "End search"),
        ],
        None => [
            does,
            hint(KeyAction::BrowsePreviousMessage, "Messages"),
            hint(KeyAction::BrowseFind, "Find"),
            hint(KeyAction::BrowseBack, "Back"),
        ],
    };
    hints.into_iter().flatten().collect()
}

/// What a search in the transcript has found.
fn browse_row(view: &View<'_>, browse: &Browse) -> Vec<Piece> {
    let palette = view.palette;
    let dim = palette.style(Role::Dim);
    let Some(find) = &browse.find else {
        return Vec::new();
    };
    let (before, after) = find.text.text().split_at(find.text.cursor());
    let caret = if find.typing { "▏" } else { "" };
    let mut row = vec![vec![Span::styled(
        format!("/ {}{caret}{}", plain(before), plain(after)),
        palette.style(Role::Prose),
    )]];
    let said = match find.count() {
        // The oldest ones may still be on their way.
        Some((at, all)) if view.above != Above::Nothing => format!("{at} of {all} so far"),
        Some((at, all)) => format!("{at} of {all}"),
        None if find.words.is_empty() => return row,
        None if view.above == Above::Failed => {
            "Nothing found. Older messages could not be loaded".to_owned()
        }
        None if view.above != Above::Nothing => "Looking through older messages".to_owned(),
        None => "Nothing found".to_owned(),
    };
    row.push(vec![Span::styled(said, dim)]);
    row
}

/// The keys of a preview. A question is answered as in its session, but for the key that
/// refuses it there, which goes back here.
fn preview_hints(
    keys: &Keymap,
    screen: &crate::sessions::Screen,
    foot: crate::sessions::Foot,
) -> Vec<Option<Hint>> {
    use crate::sessions::Foot;
    let hint = |action: KeyAction, verb: &'static str| {
        keys.first(action).map(|key| Hint {
            keys: key.caps(),
            verb: verb.into(),
        })
    };
    let back = hint(KeyAction::SessionsClose, "Back");
    if let Some(app) = screen.preview().filter(|app| app.browses()) {
        return control_hints(&View::from(app))
            .into_iter()
            .map(Some)
            .collect();
    }
    match foot {
        Foot::Message { empty, held } => vec![
            hint(KeyAction::AnswerAgent, "Question").filter(|_| held),
            hint(KeyAction::Submit, if empty { "Open" } else { "Send" }),
            back,
        ],
        Foot::TooLong => vec![hint(KeyAction::ApprovalChoose, "Open"), back],
        Foot::Files | Foot::Question => {
            let own = screen.preview().map(View::from);
            let own = own.iter().flat_map(control_hints);
            own.filter(|hint| !["No", "Deny", "Decline"].contains(&hint.verb.as_ref()))
                .map(Some)
                .chain([back])
                .collect()
        }
    }
}

/// The hint for moving a pick up and down, from the keys that do it.
///
/// Where the arrows are the keys it is the one cap `↑↓`. Otherwise it names the
/// down key and then the up key, preferring `letters` — the keys a picker is read
/// with by a hand that stays on the home row, which is why its row has always read
/// `j+k` — and the other kind when the preferred one is not bound.
fn moving(keys: &Keymap, previous: KeyAction, next: KeyAction) -> Option<Hint> {
    // Both ends are named by the same kind of key, so a partly moved pair does not
    // draw as `Down+k`: the preferred kind when both have one, the other kind when
    // both have that, and the first key of each otherwise.
    let of_kind = |action: KeyAction, typing: bool| {
        keys.keys(action)
            .iter()
            .copied()
            .find(|key| key.is_typing() == typing)
    };
    let first = |action: KeyAction| keys.first(action);
    let pair = [false, true]
        .into_iter()
        .find_map(|typing| Some((of_kind(previous, typing)?, of_kind(next, typing)?)))
        .or_else(|| Some((first(previous)?, first(next)?)));
    let caps = match pair {
        Some((previous, next))
            if previous.is_plain(KeyCode::Up) && next.is_plain(KeyCode::Down) =>
        {
            vec!["\u{2191}\u{2193}".to_owned()]
        }
        Some((previous, next)) => {
            let (down, up) = (next.caps(), previous.caps());
            match (down.as_slice(), up.as_slice()) {
                ([down], [up]) if !next.is_chord() && !previous.is_chord() => {
                    vec![down.clone(), up.clone()]
                }
                _ => vec![format!("{}/{}", down.join("+"), up.join("+"))],
            }
        }
        // Only one end has a key: it is the one to teach.
        None => first(previous).or_else(|| first(next))?.caps(),
    };
    Some(Hint {
        keys: caps,
        verb: "Move".into(),
    })
}

/// Which rows the view shows, and whether they are live or frozen ones.
struct Placement<'a> {
    /// The first row of the window that ends where the live transcript does.
    live_bottom: Pos,
    top: Pos,
    follow: bool,
    /// The snapshot the rows come from, when the view holds a frozen one.
    kept: Option<&'a Snapshot>,
    /// Whether this draw is the one the reader scrolled away on.
    freeze: bool,
    unseen: usize,
    high: usize,
    lift: Lift,
}

/// What the last draw left behind for this one to place itself by.
#[derive(Clone, Copy)]
struct Last {
    /// The number of the row it settled on.
    top: usize,
    anchor: Option<Anchor>,
    /// Whether the rows have since been laid out afresh, at a new width, palette,
    /// or verbosity, so that row numbers from before mean nothing.
    rebuilt: bool,
    /// Whether that was a new width or verbosity, which moves rows too.
    reflowed: bool,
    /// Whether the terminal has another height since.
    resized: bool,
    /// Whether the reader stood where the whole end was in view, without having gone there.
    beyond: bool,
    lift: Lift,
}

/// How far the field, the dock, and what opens over them have grown into the transcript.
///
/// The rows they pushed up come back down as they shrink again, and no others do: a view
/// that stands higher than its newest row stays where it is.
#[derive(Clone, Copy, Debug, Default)]
struct Lift {
    /// How many rows shorter the window is than it was at its tallest.
    taken: usize,
    /// How many rows the transcript rose for it.
    rose: usize,
}

impl Lift {
    /// How many rows come back down as the window goes from `before` to `now` rows.
    fn lower(&mut self, before: usize, now: usize) -> usize {
        let grown = now.saturating_sub(before);
        let known = grown.min(self.taken);
        let back = known.min(self.rose);
        self.taken -= known;
        self.rose -= back;
        back + (grown - known)
    }
}

/// Settle the first row: following, anchored on a frozen row, or on a live one.
fn place<'a>(
    view: &View<'a>,
    rendered: &mut Rendered,
    layout: &[Unit],
    height: usize,
    live_arrived: usize,
    last: Last,
) -> Placement<'a> {
    let mut lift = last.lift;
    let taken = view.window.saturating_sub(height);
    let mut lowers = 0;
    if last.resized || view.window == 0 {
        lift = Lift::default();
    } else {
        lowers = lift.lower(view.window, height);
        lift.taken += taken;
        if !view.follow {
            lift.rose += taken;
        }
    }
    let width = rendered.width();
    // While the cursor is in the transcript, or the mouse selects there, nothing moves
    // under it.
    let holds = view.spot.is_some() || view.selection.is_some_and(Selection::holds);
    let mut live = Sheet {
        rendered,
        blocks: view.blocks,
        layout,
        kept: None,
        marked: view.above != Above::Nothing,
    };
    let mut freeze = false;
    let mut unseen = 0usize;
    let mut high = 0usize;
    let frozen = view
        .frozen
        .filter(|snapshot| !view.follow && snapshot.width == width);
    // Each way finds where the reader is before it lays out the bottom, which
    // would renumber the rows.
    let (live_bottom, top, follow, kept) = if let Some(snapshot) = frozen {
        let live_bottom = live.bottom(height);
        let mut sheet = Sheet {
            kept: Some(snapshot),
            ..live
        };
        let at = sheet.scrolled(view.scroll, last.top, last.anchor, true);
        let bottom = sheet.bottom(height);
        // The field that gave rows back did not scroll to the end: the person did not
        // move, so they stay on the rows they were reading.
        let stays =
            !last.resized && view.scroll == last.top && (last.beyond || height > view.window);
        if stays && at >= bottom {
            let seen = view.frozen_high.max(snapshot.arrived);
            high = seen.max(live_arrived);
            unseen = view
                .unseen
                .saturating_add(live_arrived.saturating_sub(seen));
            (live_bottom, at, false, Some(snapshot))
        } else if holds || at.min(bottom) < bottom {
            let seen = view.frozen_high.max(snapshot.arrived);
            high = seen.max(live_arrived);
            unseen = view
                .unseen
                .saturating_add(live_arrived.saturating_sub(seen));
            (live_bottom, at.min(bottom), false, Some(snapshot))
        } else {
            // Reaching the end of the frozen transcript resumes following the
            // live one in the same frame rather than a frame later.
            (live_bottom, live_bottom, true, None)
        }
    } else if let Some(aimed) = view.aimed.filter(|aimed| aimed.go) {
        let at = live.around(aimed.block, aimed.words, height / 3);
        let live_bottom = live.bottom(height);
        freeze = holds || at < live_bottom;
        high = live_arrived;
        (live_bottom, at.min(live_bottom), !freeze, None)
    } else if view.follow {
        // Following keeps the highest row the transcript has reached, so a live
        // block that grows and then folds leaves the rows above it where they
        // rose, without letting the anchor land past the last real row. A new
        // width or verbosity has reached no row yet.
        let held = match last
            .anchor
            .filter(|_| last.rebuilt)
            .and_then(|anchor| live.resolve(anchor))
        {
            // A follow begun afresh holds no row, and finding the first one
            // would lay it out.
            _ if last.reflowed || (!last.rebuilt && view.scroll == 0) => Pos { unit: 0, row: 0 },
            Some(at) => at,
            None => live.at_row(view.scroll),
        };
        let live_bottom = live.bottom(height);
        let held = held.min(live.back(live.end(), 1));
        // Another height of the terminal rebases it, because the old height's row no
        // longer sits at the bottom. The field and the dock change the window too, as a
        // message is written and sent, and take back only the rows that they pushed up. A
        // person who made room under the end keeps all of it.
        let top = if last.resized && !view.past_end {
            live_bottom
        } else {
            let lowers = if view.past_end { 0 } else { lowers };
            live_bottom.max(live.back(held, lowers))
        };
        if let Some(rose) = (0..taken).find(|&rows| live.back(top, rows) <= held) {
            lift.rose += rose;
        } else {
            lift.rose += taken;
        }
        (live_bottom, top, true, None)
    } else {
        let mut at = live.scrolled(view.scroll, last.top, last.anchor, last.rebuilt);
        if let Some((spot, reveal)) = view.reveal {
            at = live.showing(spot, reveal, at, height.saturating_sub(1));
        }
        let live_bottom = live.bottom(height);
        if holds || at < live_bottom {
            freeze = true;
            high = live_arrived;
            unseen = view.unseen;
            (live_bottom, at.min(live_bottom), false, None)
        } else {
            (live_bottom, live_bottom, true, None)
        }
    };
    Placement {
        live_bottom,
        top,
        follow,
        kept,
        freeze,
        unseen,
        high,
        lift,
    }
}

/// The part of the transcript a draw fills its rows from.
struct Window<'a> {
    view: &'a View<'a>,
    top: Pos,
    /// How many rows of transcript there is room for.
    content: usize,
}

/// Add the rows from `top` that fit to `visible`, colouring the units that hold
/// them. The answer is what each row is of.
fn window_rows(
    visible: &mut Vec<Line<'static>>,
    sheet: &mut Sheet<'_>,
    window: &Window<'_>,
) -> (Vec<Option<Hit>>, Vec<Option<Anchor>>) {
    let &Window { view, top, content } = window;
    let mut rows = Vec::with_capacity(content);
    let mut anchors = Vec::with_capacity(content);
    // While something is looked for it is marked wherever it is.
    let finds = view.browse.is_some_and(|browse| browse.find.is_some());
    let (mut index, mut skip, mut used) = (top.unit, top.row, 0);
    while index < sheet.len() && used < content {
        // Only the units the window holds are coloured, which is what keeps the
        // cost of a draw to the rows it shows.
        let block = sheet.shown(index);
        let from = skip.min(block.len());
        let to = block.len().min(skip + content - used);
        let shown = visible.len();
        visible.extend(block[from..to].iter().cloned());
        rows.extend((from..to).map(|row| block.hit(row)));
        anchors.extend((from..to).map(|row| sheet.anchor(Pos { unit: index, row })));
        if let Some(aimed) = view.aimed
            && (finds
                || (sheet.start(index).is_some_and(|start| start <= aimed.block)
                    && sheet.start(index + 1).is_none_or(|next| aimed.block < next)))
        {
            let mut style = view.palette.match_style();
            let reached = sheet.start(index).is_some_and(|start| start <= aimed.block)
                && sheet.start(index + 1).is_none_or(|next| aimed.block < next);
            if let (Some(flash), Some(page), Some(Color::Rgb(r, g, b))) =
                (view.flash, view.fades, style.fg)
                && flash.lit == Lit::Match
                && reached
            {
                style = style.bg(flash.over(Color::Reset, page, (r, g, b)));
            }
            for line in &mut visible[shown..] {
                let spans = std::mem::take(&mut line.spans);
                line.spans = aimed.words.marked(spans, style);
            }
        }
        used += to - from;
        skip = 0;
        index += 1;
    }
    if index == sheet.len() && used < content {
        visible.push(Line::default());
    }
    (rows, anchors)
}

/// The reply that is being written, or was last, with how many rows its words take.
/// None when it is above `top`.
fn words_written(
    sheet: &mut Sheet<'_>,
    view: &View<'_>,
    top: Pos,
) -> Option<(fade::Written, usize)> {
    let block = view
        .blocks
        .rposition(|block| matches!(block, Block::Reply { .. }))?;
    let unit = unit_of(sheet, block).filter(|&unit| unit >= top.unit)?;
    let words = match view.blocks.get(block) {
        Some(Block::Reply { text, .. }) => !text.trim().is_empty(),
        _ => false,
    };
    let mut rows = 0;
    let mut letters = 0;
    if words {
        let laid = sheet.shown(unit);
        let from = laid.iter().position(turning).unwrap_or(0);
        rows = laid.len() - from;
        letters = laid[from..].iter().map(fade::letters).sum();
    }
    Some((fade::Written { block, letters }, rows))
}

/// The unit that `block` is in.
fn unit_of(sheet: &Sheet<'_>, block: usize) -> Option<usize> {
    let at = sheet.layout.partition_point(|unit| unit.end() <= block);
    (at < sheet.layout.len()).then_some(at)
}

/// How many rows there are from `top` to the end of `block`, or none when it is above.
/// Counting stops past `most`, since no unit under a window is laid out for it.
fn rows_to(sheet: &mut Sheet<'_>, top: Pos, block: usize, most: usize) -> Option<usize> {
    let last = unit_of(sheet, block).filter(|&last| last >= top.unit)?;
    let mut rows = 0;
    for unit in top.unit..=last {
        rows += sheet.shown(unit).len();
        if rows > most + top.row {
            break;
        }
    }
    rows.checked_sub(top.row)
}

fn draw_transcript(frame: &mut Frame<'_>, area: Rect, view: &View<'_>) -> Settled {
    // The full row, because a turn's band has to reach both edges to read as a
    // block; the two-cell hang a prompt is drawn under lives inside its own rows.
    let width = area.width.max(1) as usize;
    let height = area.height as usize;
    // Built again from the first unit that changed: an idle screen redraws on
    // every tick, and parsing and highlighting every reply in the log to show
    // rows that are already known is what a long session cannot afford.
    let scratch;
    let cache = match view.cache {
        Some(cache) => cache,
        None => {
            scratch = RefCell::new(Rendered::default());
            &scratch
        }
    };
    let mut rendered = cache.borrow_mut();
    let mut ink = Ink::new(view.palette);
    ink.chrome.tags_code = true;
    ink.pictures = view
        .pictures
        .and_then(|cell| pictures::Room::new(cell, frame.area().height));
    ink.fades = view.fades;
    ink.holds = view.holds;
    let live_limit = (frame.area().height as usize / 2).max(THOUGHT_ROWS);
    let layout = units(view.blocks, view.transcript);
    let busy = view.status.busy();
    let settings = Settings {
        width,
        ink,
        commands: view.commands,
        live: live_limit,
        open: Arc::clone(view.opened),
        transcript: view.transcript,
        busy,
        turn_start: view.turn_start,
        hide_timers: view.hide_timers,
        thinking: view.thinking,
        since: view
            .since
            .and_then(|since| since.standing(view.blocks, &layout, view.opened)),
    };
    // Read before the frame, which drops them with the rows when it starts over.
    // The anchor names a message and a row in it, so it outlives a new width or
    // verbosity.
    let last = Last {
        top: rendered.top,
        anchor: rendered.anchor,
        // A cache that has drawn nothing has had nothing rebuilt.
        rebuilt: rendered.width() != 0 && rendered.stale(&settings),
        reflowed: rendered.reflows(&settings),
        resized: rendered.screen != 0 && rendered.screen != frame.area().height,
        beyond: rendered.beyond,
        lift: rendered.lift,
    };
    let changed = Changed {
        from: view.dirty,
        touched: view.touched,
    };
    let counting = view.frozen.is_some();
    // The rows start over at a new width, and the words that are shown do not.
    let mut fade = std::mem::take(&mut rendered.fade);
    let live_arrived = rendered.frame(view.blocks, &layout, settings, changed, counting);
    let Placement {
        live_bottom,
        top,
        follow,
        kept,
        freeze,
        unseen,
        high,
        lift,
    } = place(view, &mut rendered, &layout, height, live_arrived, last);
    let mut sheet = Sheet {
        rendered: &mut rendered,
        blocks: view.blocks,
        layout: &layout,
        kept,
        marked: view.above != Above::Nothing,
    };
    let beyond = !follow && top >= sheet.bottom(height);
    // Rows above the one the view starts at are still there, and a transcript
    // that began mid-sentence would read as one that lost its beginning rather
    // than one scrolled away from it.
    let at_first = !sheet.has_above(top);
    let marker = !at_first || view.above != Above::Nothing;
    let content = if marker {
        height.saturating_sub(1)
    } else {
        height
    };
    let mut visible: Vec<Line<'static>> = Vec::with_capacity(height + 1);
    let mut message = None;
    if marker {
        let row = match at_first {
            true => None,
            false => pinned(&mut sheet, view, top, width, ink),
        };
        message = row.as_ref().map(|(_, block)| Hit::Message(*block));
        visible.push(row.map_or_else(|| marker_row(view, at_first, width), |(row, _)| row));
    }
    let window = Window { view, top, content };
    let (mut rows, mut anchors) = window_rows(&mut visible, &mut sheet, &window);
    if kept.is_some() && !busy {
        // They are from when the turn ran, and nothing would ever settle their marks.
        visible.iter_mut().for_each(pictures::spinner::still);
    }
    let spots: Vec<_> = rows.iter().map(|hit| hit.and_then(Hit::item)).collect();
    let stood = view.spot.and_then(|at| stood(&mut sheet, top, at, &spots));
    if marker {
        // The heading of what is read stays over it, in the place of the message.
        if let Some((_, Some((heading, hit)))) = &stood
            && let Some(row) = visible.first_mut()
        {
            *row = heading.clone();
            message = *hit;
        }
        rows.insert(0, message);
        anchors.insert(0, None);
    }
    if unseen > 0
        && let Some(row) = height.checked_sub(1)
    {
        rows.resize(height, None);
        rows[row] = Some(Hit::Newest);
    }
    let codes = codes_in(&mut visible, area, &rows);
    let hits = Hits {
        area,
        rows,
        codes,
        anchors,
    };
    let selected = view
        .selection
        .and_then(|selection| selected::rows(&mut sheet, selection, &hits, &visible));
    let now = Instant::now();
    let written = view
        .fades
        .filter(|_| kept.is_none() && (busy || fade.goes_on()))
        .and_then(|_| words_written(&mut sheet, view, top));
    fade.follow(written.map(|(written, _)| written), view.blocks.end(), now);
    // Where the rows with its words are, when the last of them is in the window.
    let fading = written
        .filter(|_| fade.goes_on())
        .and_then(|(written, rows)| {
            let end = rows_to(&mut sheet, top, written.block, height)? + usize::from(marker);
            (end <= height).then(|| (end.saturating_sub(rows).max(usize::from(marker)), end))
        });
    let captured = sheet.anchor(top);
    let near_first = view.above != Above::Nothing && !sheet.reaches(top, height * SCREENS_AHEAD);
    if follow && !freeze {
        sheet.rendered.let_go(view.blocks, top.unit);
    }
    // Numbered last, when everything this draw lays out has been, and what it lets go of.
    let top_row = sheet.row_of(top);
    sheet.kept = None;
    let bottom_row = sheet.row_of(live_bottom);
    let last_row = sheet.back(sheet.end(), 1);
    let furthest = sheet.row_of(last_row).max(bottom_row);
    let freeze = freeze
        .then(|| rendered.freeze(view.blocks, width, live_arrived))
        .flatten();
    rendered.anchor = captured;
    rendered.top = top_row;
    rendered.lift = lift;
    let page = view.fades;
    rendered.screen = frame.area().height;
    rendered.beyond = beyond;
    drop(rendered);
    frame.render_widget(Paragraph::new(visible), area);
    if let (Some((from, to)), Some(page)) = (fading, page) {
        let words = Rect {
            x: area.x + (gutter() as u16).min(area.width),
            y: area.y + from as u16,
            width: area.width.saturating_sub(gutter() as u16),
            height: (to - from) as u16,
        };
        fade.paint(frame.buffer_mut(), words, page, now);
    }
    cache.borrow_mut().fade = fade;
    if let Some((stood, _)) = &stood {
        draw_cursor(frame, area, view.palette, |row| {
            hits.item(row) == Some(stood.item)
        });
    }
    if let (Some(flash), Some(page), Some(Color::Rgb(r, g, b))) =
        (view.flash, view.fades, view.palette.style(Role::Accent).fg)
    {
        let buffer = frame.buffer_mut();
        match flash.lit {
            Lit::Item(item) => flash.paint(buffer, area, page, (r, g, b), |row| {
                hits.item(row) == Some(item)
            }),
            Lit::Code { block, tag } => {
                for label in hits.areas(Hit::Code { block, tag }) {
                    let rows = code_rows(buffer, label, area);
                    flash.paint(buffer, area, page, (r, g, b), |row| rows.contains(&row));
                }
            }
            Lit::Match => {}
        }
    }
    if let Some(ticks) = view.logo
        && view.blocks.is_empty()
    {
        crate::logo::draw(frame, area, ticks, view.palette);
    }
    if let Some(tip) = view.tip
        && view.blocks.is_empty()
        && height > 0
    {
        crate::tips::draw(frame, area, tip, view.palette, view.keys);
    }
    if unseen > 0 && height > 0 {
        draw_unseen(frame, area, unseen, view.palette, view.keys);
    }
    Settled {
        top: top_row,
        bottom: bottom_row,
        window: height,
        follow,
        // The rows the transcript gave up to the marker are not a page: paging by
        // them would step past a row the reader never saw.
        height: content,
        newest: spots.iter().rev().find_map(|spot| *spot),
        stood: stood.map(|(stood, _)| stood),
        hits,
        near_first,
        reached: view.aimed.is_some_and(|aimed| aimed.go),
        frozen: freeze,
        unseen,
        high,
        line: 0,
        screen: 0,
        furthest,
        force_stop_shown: false,
        answer_top: None,
        selected,
    }
}

/// The first row of an item, and what that row is of.
type Heading = (Line<'static>, Option<Hit>);

/// The item the cursor is on, of those in the window, and its first row, with what that is
/// of, when it is above the window.
///
/// One that is out of view gives the cursor to the nearest one in it, so that a person who
/// scrolled goes on from where they are.
fn stood(
    sheet: &mut Sheet<'_>,
    top: Pos,
    at: Spot,
    spots: &[Option<Spot>],
) -> Option<(Stood, Option<Heading>)> {
    let shown = || spots.iter().flatten().copied();
    let item = shown()
        .find(|spot| *spot == at)
        .or_else(|| shown().rfind(|spot| spot.block() <= at.block()))
        .or_else(|| shown().next())?;
    let seen = spots.iter().filter(|spot| **spot == Some(item)).count();
    let (from, to) = sheet.place_of(item)?;
    let height = to.row - from.row;
    let above = match from.unit == top.unit {
        true => top.row.saturating_sub(from.row),
        false => 0,
    };
    let heading = (above > 0)
        .then(|| {
            let laid = sheet.shown(from.unit);
            Some((laid.get(from.row)?.clone(), laid.hit(from.row)))
        })
        .flatten();
    let below = height.saturating_sub(seen + above);
    Some((Stood { item, above, below }, heading))
}

/// Take the marks off the labels of the snippets in `visible`, and say where each is.
fn codes_in(visible: &mut [Line<'static>], area: Rect, rows: &[Option<Hit>]) -> Vec<(Rect, Hit)> {
    let mut codes = Vec::new();
    for (row, line) in visible.iter_mut().enumerate() {
        let mut x = 0;
        for span in &mut line.spans {
            let width = span.width();
            if let Some(tag) = crate::markdown::take_tag(span)
                && let Some(Spot::Block(block)) =
                    rows.get(row).copied().flatten().and_then(Hit::item)
            {
                // With the space on each side of it, which is little to aim at without.
                let label = Rect {
                    x: area.x + (x as u16).saturating_sub(1),
                    y: area.y + row as u16,
                    width: width as u16 + 2,
                    height: 1,
                };
                let hit = Hit::Code { block, tag };
                codes.push((label.intersection(area), hit));
            }
            x += width;
        }
    }
    codes
}

/// The rows of the snippet whose label is at `label`, down to the end of its frame.
fn code_rows(buffer: &Buffer, label: Rect, area: Rect) -> std::ops::RangeInclusive<usize> {
    let top = (label.y - area.y) as usize;
    let ends = |y: &u16| (area.x..area.right()).any(|x| buffer[(x, *y)].symbol() == "╰");
    let last = (label.y..area.bottom()).find(ends);
    top..=(last.unwrap_or(area.bottom() - 1) - area.y) as usize
}

/// The line that marks what the cursor is on, `▎` (LEFT ONE QUARTER BLOCK, U+258E).
const CURSOR: &str = "▎";

/// Put the cursor over the rows that `is_on` says are its own: a line at their left, and the
/// band of a message under them from edge to edge. What has a ground of its own keeps it.
fn draw_cursor(
    frame: &mut Frame<'_>,
    area: Rect,
    palette: &Palette,
    is_on: impl Fn(usize) -> bool,
) {
    let band = Ink::new(palette).band;
    let page = palette.page_style().bg.unwrap_or(Color::Reset);
    let accent = palette.style(Role::Accent);
    let buffer = frame.buffer_mut();
    for y in (area.y..area.bottom()).filter(|y| is_on((y - area.y) as usize)) {
        for x in area.x..area.right() {
            let cell = &mut buffer[(x, y)];
            if cell.bg == page || cell.bg == Color::Reset {
                cell.set_style(band);
            }
        }
        buffer[(area.x, y)].set_symbol(CURSOR).set_style(accent);
    }
}

/// How many units under a message are laid out to say how many rows up it is.
const COUNTED: usize = 400;

/// The message that the rows at `top` answer, for a reader who has scrolled past it, and
/// how far up it is.
fn pinned(
    sheet: &mut Sheet<'_>,
    view: &View<'_>,
    top: Pos,
    width: usize,
    ink: Ink,
) -> Option<(Line<'static>, usize)> {
    let (unit, block, text) = (0..=top.unit).rev().find_map(|unit| {
        let start = sheet.start(unit)?;
        match view.blocks.get(start)? {
            Block::User {
                text, ran: true, ..
            } => Some((unit, start, text)),
            _ => None,
        }
    })?;
    // What it takes under the gap above it.
    let first = Pos { unit, row: 0 };
    let blank = gap(&sheet.shown(unit));
    let count = if top.unit - unit > COUNTED || !sheet.counts(first, top) {
        "↑".to_owned()
    } else {
        let up = sheet
            .rows_between(first, top)
            .checked_sub(blank)
            .filter(|up| *up > 0)?;
        format!("↑ {up} row{}", if up == 1 { "" } else { "s" })
    };
    let room = width.saturating_sub(gutter() + cells(&count) + GAP);
    let words = one_line(text, room);
    let space = width.saturating_sub(gutter() + cells(&words) + cells(&count));
    let line = Line::from(vec![
        Span::raw(" "),
        Span::styled("◆", ink.mark),
        Span::raw(" ".repeat(gutter() - 2)),
        Span::styled(words, ink.prose),
        Span::raw(" ".repeat(space)),
        Span::styled(count, ink.dim),
    ]);
    Some((line.style(ink.band), block))
}

/// How many screens of rows are loaded above the view before the person gets there.
const SCREENS_AHEAD: usize = 3;

/// The row that says there is more above the view. When that is not loaded, it says so to
/// a person who has come to the first row there is.
fn marker_row(view: &View<'_>, at_first: bool, width: usize) -> Line<'static> {
    let (said, role) = match view.above {
        Above::Failed if at_first => (
            " Older messages could not be loaded. Scroll up to try again.",
            Role::Warn,
        ),
        Above::ToFirst => (" Loading older messages", Role::Dim),
        Above::Older if at_first => (" Loading older messages", Role::Dim),
        _ => ("", Role::Dim),
    };
    Line::from(vec![
        Span::styled(" ⋯", view.palette.style(Role::Dim)),
        Span::styled(
            clip(said, width.saturating_sub(3)).to_owned(),
            view.palette.style(role),
        ),
    ])
}

/// A row that says how much has arrived below a frozen view, over the last row of
/// the transcript without moving any of its rows.
fn draw_unseen(frame: &mut Frame<'_>, area: Rect, unseen: usize, palette: &Palette, keys: &Keymap) {
    let width = area.width as usize;
    if width == 0 || area.height == 0 {
        return;
    }
    let rows = format!("{unseen} new row{}", if unseen == 1 { "" } else { "s" });
    // The key that follows is a person's to move, so the row names the one it has
    // and says nothing of following when it has none.
    let full = keys
        .first(KeyAction::Follow)
        .map(|key| format!("{rows}, {} to follow", key.caps().join("+")));
    let body = match full {
        Some(full) if 2 + cells(&full) <= width => full,
        _ => rows,
    };
    let room = width.saturating_sub(2);
    // Written over a row of the transcript, so it takes none of that row's link.
    let unlinked = |style: Style| style.underline_color(Color::Reset);
    let line = Line::from(vec![
        Span::styled(" ", unlinked(Style::new())),
        Span::styled("↓", unlinked(palette.style(Role::Accent))),
        Span::styled(" ", unlinked(Style::new())),
        Span::styled(
            clip(&body, room).to_owned(),
            unlinked(palette.style(Role::Dim)),
        ),
    ]);
    let row = Rect {
        x: area.x,
        y: area.y + area.height - 1,
        width: area.width,
        height: 1,
    };
    frame.render_widget(Clear, row);
    frame.buffer_mut().set_style(row, palette.page_style());
    frame.render_widget(Paragraph::new(line), row);
}

/// Prompt adornments for one slot, ordered by `order` with registration order
/// breaking ties, rendered with the semantic styles of the palette.
fn adornment_env<'a>(view: &View<'a>) -> PromptAdornmentEnv<'a> {
    PromptAdornmentEnv::new(view.cwd, view.model)
        .with_effort(view.effort)
        .with_busy(view.status.busy())
        .with_turn_ms(view.turn_ms)
        .with_background_jobs(view.background_jobs)
        .with_agents(view.live_agents)
        .with_workflow(view.workflow)
        .with_tick(view.adornment_ticks)
}

fn prompt_adornment_pieces(view: &View<'_>, slot: PromptAdornmentSlot) -> Vec<Piece> {
    adornment_pieces_within(view, slot, usize::MAX)
}

/// [`prompt_adornment_pieces`] that together take `room` cells at most, if leaving out the
/// last of the things that an adornment lists can do that. What is left out is counted.
fn adornment_pieces_within(view: &View<'_>, slot: PromptAdornmentSlot, room: usize) -> Vec<Piece> {
    let env = adornment_env(view);
    let mut ordered: Vec<(usize, &Arc<dyn PromptAdornment>)> = view
        .adornments
        .iter()
        .enumerate()
        .filter(|(_, adornment)| adornment.slot() == slot)
        .collect();
    ordered.sort_by_key(|(index, adornment)| (adornment.order(), *index));
    ordered
        .into_iter()
        .filter_map(|(_, adornment)| adornment.render(&env))
        .filter(|spans| !spans.is_empty())
        .map(|spans| {
            let drawn = spans.into_iter().map(|span| {
                let text = match span.turning {
                    true => spinner().to_owned(),
                    false => {
                        let shown = |ch: char| if ch.is_control() { ' ' } else { ch };
                        span.text.chars().map(shown).collect()
                    }
                };
                let role = if span.turning { Role::Dim } else { span.role };
                let style = view.palette.style(role);
                // A link would hide the mark from what draws the dots.
                let link = span.link.as_deref().filter(|_| !span.turning);
                let style = match link.and_then(crate::links::tag) {
                    Some(link) => style
                        .add_modifier(Modifier::UNDERLINED)
                        .underline_color(link),
                    None => style,
                };
                (span.item, Span::styled(text, style))
            });
            fewer_items(drawn.collect(), room, view.palette.style(Role::Dim))
        })
        .filter(|spans| !spans.is_empty())
        .collect()
}

/// `spans`, each with whether it begins an item, without the last items that do not fit in
/// `room` cells and with how many those are. The first item always stays.
fn fewer_items(spans: Vec<(bool, Span<'static>)>, room: usize, more: Style) -> Piece {
    let starts: Vec<usize> = (0..spans.len()).filter(|at| spans[*at].0).collect();
    let mut spans: Piece = spans.into_iter().map(|(_, span)| span).collect();
    let width = |spans: &[Span<'_>]| spans.iter().map(Span::width).sum::<usize>();
    if width(&spans) > room {
        for (left_out, start) in starts.iter().skip(1).rev().enumerate() {
            spans.truncate(*start);
            let said = format!(" +{}", left_out + 1);
            if width(&spans) + cells(&said) <= room || *start == starts[1] {
                spans.push(Span::styled(said, more));
                break;
            }
        }
    }
    spans.retain(|span| !span.content.is_empty());
    spans
}

/// What the surface is doing, in the sticky row directly above the prompt.
///
/// A mark that only turned on a running command left a model that was thinking, or
/// streaming an answer the reader had scrolled away from, doing it invisibly. This
/// is that work said out loud, and it wears the mark a running command wears so the
/// whole surface turns one object rather than two. `Retrying` is the one word that
/// changes tone: an attempt that failed is a warning, not a status.
///
/// The clock on the right end is the turn's own: it counts from the request, not
/// from the word beside it, so it does not restart every time the model stops
/// thinking and starts running something. That is the number a person is waiting
/// on — how long this has been going on — and the per-command and per-thought
/// clocks over the transcript are the ones that say what the time went to. Prompt
/// adornments sit before it, and the clock gives way first when the row runs out
/// of room. The reason for a retry gives way before any of them: it is cut to the
/// room the rest leaves, and left out when that is too little to say anything.
///
/// Under the startup question it says that what was typed is kept, since the question
/// stands where the prompt would show it.
fn draw_activity(frame: &mut Frame<'_>, area: Rect, view: &View<'_>) {
    let area = inset(area);
    if let Some([lost, next]) = &view.cut_off {
        let lines = vec![
            Line::from(vec![
                Span::styled(" ▲ ", view.palette.style(Role::Warn)),
                Span::styled(lost.clone(), view.palette.style(Role::Prose)),
            ]),
            Line::from(vec![
                Span::raw("   "),
                Span::styled(next.clone(), view.palette.style(Role::Dim)),
            ]),
        ];
        return frame.render_widget(Paragraph::new(lines), area);
    }
    if let Some(screen) = view.handoff
        && view.startup.is_none()
        && view.permission.is_none()
        && view.question.is_none()
    {
        let line = Line::from(crate::handoff::line_above(screen, view.palette));
        return frame.render_widget(Paragraph::new(line), area);
    }
    let covered = view.startup.is_some() && !view.approving && !view.leaving;
    let kept = covered && !view.prompt.trim().is_empty();
    let plugin = view.plugin_status;
    let waiting = if plugin.is_some() {
        None
    } else if view.permission.is_some() {
        Some("Waiting for you to allow a command")
    } else if view.reviewing && view.question.is_none() {
        Some("Reviewing the command")
    } else {
        view.question.map(|_| "Waiting for your answer")
    };
    // A list or a page on screen is waiting on the person, so the command behind
    // it is not something to report as busy.
    let surface = view
        .activity
        .filter(|_| view.picker.is_none() && view.page.is_none() && !view.on_a_screen());
    let reason = view
        .status
        .reason()
        .filter(|_| plugin.is_none() && waiting.is_none() && surface.is_none());
    let activity = surface
        .map(str::to_owned)
        .or_else(|| view.status.activity());
    let is_busy = plugin.is_some() || waiting.is_some() || activity.is_some();
    let programs = (!is_busy && !view.on_a_screen())
        .then(|| waits_for_programs(view))
        .flatten();
    let others = match view.on_a_screen() {
        true => Vec::new(),
        false => waits_around(view, is_busy),
    };
    let above_left = prompt_adornment_pieces(view, PromptAdornmentSlot::AboveLeft);
    let above_right = prompt_adornment_pieces(view, PromptAdornmentSlot::AboveRight);
    if !kept
        && plugin.is_none()
        && waiting.is_none()
        && activity.is_none()
        && programs.is_none()
        && others.is_empty()
        && above_left.is_empty()
        && above_right.is_empty()
        && (view.turn_ms.is_none() || view.hide_timers)
    {
        return;
    }
    let palette = view.palette;
    let mut left = Vec::new();
    if kept {
        left.push(vec![
            Span::raw(" "),
            Span::styled("Your message is kept", palette.style(Role::Dim)),
        ]);
    }
    if plugin.is_some() || waiting.is_some() || activity.is_some() {
        let word = if let Some(label) = plugin.or(waiting) {
            label.to_owned()
        } else {
            activity.unwrap_or_default()
        };
        let tone = if plugin.is_some() || waiting.is_some() {
            Role::Dim
        } else {
            match view.status {
                Status::Retrying(_) => Role::Warn,
                Status::Stopping => Role::Dim,
                _ => Role::Dim,
            }
        };
        // One cell in, the column the block marks hang in, so the row reads as part of
        // the transcript rather than as a second status line under it.
        let mut doing = lead(spinner(), palette.style(Role::Dim));
        doing.push(Span::styled(word, palette.style(tone)));
        left.push(doing);
    }
    left.extend(programs);
    left.extend(others);
    left.extend(above_left);
    // What goes on beside the turn reads as one thing where there is room for all of it. Where
    // there is not, each part can give way by itself.
    let clock = view.turn_ms.filter(|_| !view.hide_timers);
    let clock = clock.map_or(0, |turn| GAP + cells(&elapsed(turn)));
    let one = joined(&above_right, palette);
    let above_right = match above_right.len() > 1
        && pieces_width(&left, GAP) + GAP + pieces_width(std::slice::from_ref(&one), GAP) + clock
            <= area.width as usize
    {
        true => vec![one],
        false => above_right,
    };
    let mut right: Vec<RightPiece> = above_right.into_iter().map(RightPiece::durable).collect();
    if let Some(turn) = view.turn_ms
        && !view.hide_timers
    {
        right.push(RightPiece::sheds_first(vec![Span::styled(
            elapsed(turn),
            palette.style(Role::Dim),
        )]));
    }
    if let Some(reason) = reason {
        let taken = pieces_width(&left, GAP) + GAP + right_pieces_width(&right, GAP);
        let room = (area.width as usize).saturating_sub(taken);
        if room >= REASON_MIN
            && let Some(doing) = left.first_mut()
        {
            let said = clip(&format!(": {reason}"), room);
            doing.push(Span::styled(said, palette.style(Role::Warn)));
        }
    }
    draw_row_inner(frame, area, GAP, left, right);
}

/// Which sessions this one waits for, which a turn that runs says better than this, and which
/// wait for it.
fn waits_around(view: &View<'_>, is_busy: bool) -> Vec<Piece> {
    let palette = view.palette;
    let dim = palette.style(Role::Dim);
    let piece = |said: String| {
        vec![
            Span::raw(" "),
            Span::styled(SESSION.to_string(), palette.style(Role::Session)),
            Span::styled(format!(" {said}"), dim),
        ]
    };
    let listed = |titles: Vec<String>| match titles.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [first, more @ ..] => format!("{first} and {} more", more.len()),
    };
    let short = |title: &String| clip(&one_line(title, usize::MAX), TITLE_SHOWN);
    let mut pieces = Vec::new();
    let on = &view.waits.on;
    if !is_busy && !on.is_empty() {
        // The one that needs the person is what there is to do something about.
        let needs = on.iter().find(|(_, needs_you)| *needs_you);
        let titles = match needs {
            Some((title, _)) => vec![short(title)],
            None => on.iter().map(|(title, _)| short(title)).collect(),
        };
        let mut waits = piece(format!("Waiting for {}", listed(titles)));
        if needs.is_some() {
            waits.push(Span::styled(", ", dim));
            waits.push(Span::styled("which needs you", palette.style(Role::Warn)));
            // Below the field stands the same key when no terminal shows that session.
            if view.sessions_waiting == 0
                && let Some(key) = view.keys.first(KeyAction::Sessions)
            {
                let key = Span::styled(key.caps().join("+"), palette.style(Role::Prose));
                waits.extend([Span::raw("  "), key, Span::styled(" Sessions", dim)]);
            }
        }
        pieces.push(waits);
    }
    let by = &view.waits.by;
    if !by.is_empty() {
        let verb = if by.len() == 1 { "waits" } else { "wait" };
        let titles = listed(by.iter().map(short).collect());
        pieces.push(piece(format!("{titles} {verb} for this")));
    }
    pieces
}

/// Which agents an idle session waits for, when another program is one of them. Nothing else on
/// the screen says that somebody's plan is at work.
fn waits_for_programs(view: &View<'_>) -> Option<Piece> {
    let palette = view.palette;
    let mut names: Vec<&str> = Vec::new();
    for name in &view.working {
        if !names.contains(name) {
            names.push(name);
        }
    }
    names
        .iter()
        .find(|name| Role::of_agent(name) != Role::Agent)?;
    let dim = palette.style(Role::Dim);
    let mut piece = lead(spinner(), dim);
    piece.push(Span::styled("Waiting for ", dim));
    for (at, name) in names.iter().enumerate() {
        let joint = match at {
            0 => "",
            _ if at + 1 == names.len() => " and ",
            _ => ", ",
        };
        piece.push(Span::styled(joint, dim));
        let name = format!("@{}", one_line(name, usize::MAX));
        let role = Role::of_agent(&name[1..]);
        piece.push(Span::styled(name, palette.style(role)));
    }
    Some(piece)
}

/// The row under the field: what waits for the person, what stays to be said about this
/// start of the surface, and the prompt adornments, which a screen hides.
fn draw_attention(frame: &mut Frame<'_>, area: Rect, view: &View<'_>) {
    let screen = view.own_screen();
    let adorned = |slot| match screen {
        true => Vec::new(),
        false => prompt_adornment_pieces(view, slot),
    };
    // It stays under a screen too: it is about the whole time the surface is open.
    let palette = view.palette;
    let passes = |piece: Piece| -> Option<Piece> {
        let said: String = piece.iter().map(|span| span.content.as_ref()).collect();
        let strength = view.passing.strength(&said);
        let fainter = |mut span: Span<'static>| {
            span.style = fainter(span.style, view.fades, strength);
            span
        };
        (strength > 0.0).then(|| piece.into_iter().map(fainter).collect())
    };
    let notice = view.notice.and_then(|notice| {
        let style = palette.style(Role::Warn);
        passes(vec![Span::styled(notice.to_owned(), style)])
    });
    let waits = |said: String, action, verb: &str| -> Piece {
        let mut piece = vec![Span::styled(said, palette.style(Role::Warn))];
        if let Some(key) = view.keys.first(action) {
            piece.push(Span::raw("  "));
            piece.push(Span::styled(
                key.caps().join("+"),
                palette.style(Role::Prose),
            ));
            piece.push(Span::styled(format!(" {verb}"), palette.style(Role::Dim)));
        }
        piece
    };
    let mut left: Vec<Piece> = Vec::new();
    if let Some(browse) = view.browse {
        left.extend(browse_row(view, browse));
    }
    let mut asks = Vec::new();
    if view.agents_asking > 0 {
        asks.push((left.len(), KeyAction::AnswerAgent));
    }
    let what = if view.agents_ask_more {
        "you"
    } else {
        "permission"
    };
    match view.agents_asking {
        0 => {}
        1 => left.push(waits(
            format!("1 agent needs {what}"),
            KeyAction::AnswerAgent,
            "Answer",
        )),
        many => left.push(waits(
            format!("{many} agents need {what}"),
            KeyAction::AnswerAgent,
            "Answer",
        )),
    }
    let waiting = view.adornments.iter().find_map(|one| one.waits());
    if let Some(waiting) = waiting.filter(|_| view.question.is_none()) {
        // The key is for the agents first.
        if view.agents_asking == 0 {
            asks.push((left.len(), KeyAction::AnswerAgent));
        }
        left.push(match view.agents_asking {
            0 => waits(waiting.says, KeyAction::AnswerAgent, &waiting.verb),
            _ => vec![Span::styled(waiting.says, palette.style(Role::Warn))],
        });
    }
    if view.sessions_waiting > 0 {
        asks.push((left.len(), KeyAction::Sessions));
    }
    match view.sessions_waiting {
        0 => {}
        1 => left.push(waits(
            "1 session needs you".to_owned(),
            KeyAction::Sessions,
            "Sessions",
        )),
        many => left.push(waits(
            format!("{many} sessions need you"),
            KeyAction::Sessions,
            "Sessions",
        )),
    }
    if view.reviewer_silent {
        let said = "The permission reviewer is not answering";
        left.push(vec![Span::styled(said, palette.style(Role::Warn))]);
    }
    if let Some((said, role)) = &view.aside_word {
        left.extend(passes(vec![Span::styled(
            said.clone(),
            palette.style(*role),
        )]));
    }
    if let Some(said) = view.on_backup.clone() {
        left.extend(passes(vec![Span::styled(said, palette.style(Role::Dim))]));
    }
    left.extend(notice);
    if !view.news.is_empty() {
        let piece = |cell: &BrowserCell| Span::styled(cell.text.clone(), palette.style(cell.tone));
        left.extend(passes(view.news.iter().map(piece).collect()));
    }
    left.extend(adorned(PromptAdornmentSlot::BelowLeft));
    let gap = if left.is_empty() { 0 } else { GAP };
    let room = (area.width as usize).saturating_sub(pieces_width(&left, GAP) + gap);
    let right = adornment_pieces_within(view, PromptAdornmentSlot::BelowRight, room);
    if left.is_empty() && right.is_empty() {
        return;
    }
    let ahead = |at: usize| match at {
        0 => 0,
        _ => pieces_width(&left[..at], GAP) + GAP,
    };
    for (at, action) in asks {
        let (from, width) = (ahead(at), pieces_width(&left[at..=at], GAP));
        // One that is cut does not name its key any more.
        if from + width <= usize::from(area.width)
            && let Some(key) = view.keys.first(action)
        {
            let piece = Rect::new(area.x + from as u16, area.y, width as u16, 1);
            view.press(piece, 0, Press::Key(key.event()));
        }
    }
    draw_row(frame, area, GAP, left, right);
}

/// Draw the question whether to force-stop the background jobs still running an idle
/// session, in the field's place. Its keys are on the status line. Returns whether the
/// question and the key that confirms it were actually shown.
fn draw_force_stop(frame: &mut Frame<'_>, area: Rect, view: &View<'_>) -> bool {
    let palette = view.palette;
    let width = area.width as usize;
    let title = "Stop background jobs?";
    let count = view.background_jobs;
    let body = format!(
        "{count} background job{} still running",
        if count == 1 { "" } else { "s" }
    );
    let dim = palette.style(Role::Dim);
    let drawn = vec![
        list::titled_edge('╭', '╮', width, title, dim),
        list::row(
            width,
            vec![Span::styled(
                list::fit(&body, width.saturating_sub(4)),
                palette.style(Role::Prose),
            )],
            Vec::new(),
            false,
            palette,
        ),
        picker::bottom(width, None, palette),
    ];
    frame.render_widget(Paragraph::new(drawn), area);
    // The last key to go from a row too narrow for both is the one that cancels.
    let keys = right_pieces_width(&hint_pieces(view), GAP);
    area.height >= 3 && cells(title) + 5 <= width && keys <= width
}

/// The transcript as it was last drawn, block by block.
///
/// Kept by the surface rather than by the view, so a frame that changes nothing
/// reuses every line of it, and a frame that changes one block — the reply being
/// streamed, which is the only block that changes while a turn runs — builds that
/// block again and keeps the rest.
/// A row on the transcript kept by the unit it belongs to, so rows that move
/// above it do not change what the reader is looking at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Anchor {
    /// The transcript block the unit starts at.
    block: usize,
    /// The row within that unit.
    row: usize,
}

/// The row that a view started at, to go back to.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mark(Option<Anchor>);

/// The tones a transcript block is drawn in.
///
/// A block is cheap to build but not free — a reply is parsed and highlighted —
/// so the cache is keyed on what would change every line of one, and the tones
/// are set once when the surface opens.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Ink {
    /// The roles a reply's own chrome is drawn in.
    chrome: crate::markdown::Chrome,
    band: Style,
    mark: Style,
    prose: Style,
    dim: Style,
    steer: Style,
    accent: Style,
    agent: Style,
    /// Claude Code and Codex.
    programs: [Style; 2],
    workflow: Style,
    /// Another session.
    session: Style,
    /// What GitHub draws as open, as merged, and as closed.
    github: [Style; 3],
    alert: Style,
    warn: Style,
    /// Whether the frame has no colour, which a command's own colours answer to.
    plain: bool,
    /// The page painted under the frame, which a command's own colours also
    /// answer to.
    page: Option<Rgb>,
    /// What the pictures of a message may take, in a terminal that shows them.
    pictures: Option<pictures::Room>,
    /// What text fades in from, when it does.
    fades: Option<Rgb>,
    /// Whether a line of a thought stays long enough to be read.
    holds: bool,
}

impl Ink {
    /// Every role a transcript block draws with, resolved once for the frame.
    fn new(palette: &Palette) -> Self {
        Self {
            chrome: crate::markdown::Chrome::new(palette),
            band: palette.style(Role::Band),
            mark: palette.style(Role::User),
            prose: palette.style(Role::Prose),
            dim: palette.style(Role::Dim),
            steer: palette.style(Role::Steer),
            accent: palette.style(Role::Accent),
            agent: palette.style(Role::Agent),
            programs: [Role::ClaudeCode, Role::Codex].map(|role| palette.style(role)),
            workflow: palette.style(Role::Workflow),
            session: palette.style(Role::Session),
            github: [Role::GithubOpen, Role::GithubMerged, Role::GithubClosed]
                .map(|role| palette.style(role)),
            alert: palette.style(Role::Alert),
            warn: palette.style(Role::Warn),
            plain: palette.plain(),
            page: match palette.paint(Role::Page) {
                Paint::Background(Tone::Rgb(r, g, b)) => Some((r, g, b)),
                _ => None,
            },
            pictures: None,
            fades: None,
            holds: false,
        }
    }

    /// The style of a stretch of a command line that has `role`.
    fn typed(&self, role: Role) -> Style {
        match role {
            Role::Workflow => self.workflow,
            Role::Steer => self.steer,
            Role::Dim => self.dim,
            _ => self.accent,
        }
    }

    /// The style of the agent called `name`.
    fn agent(&self, name: &str) -> Style {
        match Role::of_agent(name) {
            Role::ClaudeCode => self.programs[0],
            Role::Codex => self.programs[1],
            _ => self.agent,
        }
    }

    /// The style of the number of an issue that stands as `state`.
    fn github(&self, state: GithubState) -> Style {
        let [open, merged, closed] = self.github;
        match state.role() {
            Role::GithubOpen => open,
            Role::GithubMerged => merged,
            Role::GithubClosed => closed,
            _ => self.dim,
        }
    }
}

/// The summary row a group draws, if it draws one.
fn group_summary_text(
    blocks: BlocksRef<'_>,
    busy: bool,
    turn_start: usize,
    unit: Unit,
    hide_timers: bool,
) -> Option<String> {
    let summary = group_summary_stats(blocks, busy, turn_start, unit)?;
    let mut rest = summary;
    rest.thought = None;
    let many = [
        rest.commands,
        rest.questions,
        rest.background_jobs,
        rest.skills,
        rest.mcp_calls,
        rest.web_pages,
        rest.agents_started,
        rest.agents_completed,
    ];
    let others = many.iter().sum::<usize>();
    if others == 0
        && rest.memories.total() == 1
        && let Unit::Group { start, end } = unit
    {
        let memory = (start..end).find_map(|at| match blocks.get(at) {
            Some(Block::Tool(tool)) => tool.memories.first(),
            _ => None,
        });
        if let Some(memory) = memory {
            let said = memory.sentence();
            return Some(match summary.thought {
                Some(wait) => format!("{}, then: {said}", thought_line(wait, hide_timers)),
                None => said,
            });
        }
    }
    if rest.commands == 1
        && others == 1
        && rest.memories.is_empty()
        && let Unit::Group { start, end } = unit
    {
        let named = (start..end)
            .filter_map(|at| match blocks.get(at) {
                Some(Block::Tool(tool))
                    if matches!(tool.state, ToolState::Ok | ToolState::Failed) =>
                {
                    Some(tool.description.trim().to_owned())
                }
                _ => None,
            })
            .find(|named| !named.is_empty());
        if let Some(named) = named {
            return Some(match summary.thought {
                Some(wait) => format!("{}, then: {named}", thought_line(wait, hide_timers)),
                None => named,
            });
        }
    }
    Some(summary_text(summary, hide_timers))
}

/// The one line a folded work group leaves behind: what was thought, what was run,
/// which background jobs were started, what was asked, what was loaded, and which
/// agents were started and completed, naming only the parts there were.
///
/// Two parts are joined with `and` and three run on as a list, so a group that
/// thought, ran commands, and loaded skills reads `Thought for 10s, ran 4
/// commands, loaded 2 skills`.
fn summary_text(summary: Summary, hide_timers: bool) -> String {
    let how_many = |count: usize, one: &str, many: &str| match count {
        0 => None,
        1 => Some(format!("1 {one}")),
        count => Some(format!("{count} {many}")),
    };
    let mut parts: Vec<String> = Vec::new();
    let thought = summary.thought.map(|wait| thought_line(wait, hide_timers));
    let has_thought = thought.is_some();
    parts.extend(thought);
    parts.extend(
        how_many(summary.commands, "command", "commands").map(|said| format!("ran {said}")),
    );
    parts.extend(
        how_many(summary.web_pages, "web page", "web pages").map(|said| format!("read {said}")),
    );
    parts.extend(
        how_many(summary.background_jobs, "background job", "background jobs")
            .map(|said| format!("started {said}")),
    );
    parts.extend(
        how_many(summary.questions, "question", "questions").map(|said| format!("asked {said}")),
    );
    parts.extend(how_many(summary.skills, "skill", "skills").map(|said| format!("loaded {said}")));
    parts.extend(summary.memories.parts());
    parts.extend(
        how_many(summary.mcp_calls, "MCP tool", "MCP tools").map(|said| format!("called {said}")),
    );
    parts.extend(
        how_many(summary.agents_started, "agent", "agents").map(|said| format!("started {said}")),
    );
    parts.extend(
        how_many(summary.agents_completed, "agent", "agents")
            .map(|said| format!("{said} completed")),
    );
    // A sentence starts with a capital, and the thought already has one.
    if !has_thought && let Some(first) = parts.first_mut() {
        first.get_mut(..1).map(str::make_ascii_uppercase);
    }
    match parts.as_slice() {
        [] => String::new(),
        [only] => only.clone(),
        [first, second] => format!("{first} and {second}"),
        _ => parts.join(", "),
    }
}

/// How many queued turns the dock shows before it counts the rest.
const DOCK_SHOWN: usize = 2;

/// The rows between a block and its neighbours.
///
/// One, everywhere except between successive command blocks at the `description`
/// level, and it is the whole of the separation. A block's own air lives
/// inside the block — a turn's band is its words and nothing else — so no two
/// neighbours can both add a row and leave two, and a turn is no looser a unit
/// than a reply or a command.
const BLOCK_GAP: usize = 1;

/// How many ticks of the surface's 33ms clock go by before what may have gained or lost a
/// spinner is drawn again. The dots themselves go by the time (`pictures::spinner`).
pub(crate) const PULSE: u64 = 4;

/// The cells between two pieces of a chrome row.
const GAP: usize = 2;

/// The fewest cells the reason for a retry is drawn in, its colon included: a word
/// or two. Less than that is a fragment nobody can read a reason from.
const REASON_MIN: usize = 14;

/// The mark a reply settles into when its turn ends.
///
/// It stands where the middle one of the spinner's three dots was. `●` (BLACK CIRCLE, U+25CF) is drawn from the same geometric block
/// as the turn's `◆` and at the same size, so the two marks a transcript alternates
/// between weigh the same in the gutter and neither reads as a bullet that wandered
/// in from prose.
const FINISHED: &str = "●";

/// The shortest thought worth a sentence. Below this the row is just the mark: a
/// `Thought for 0.0s` would take a line to say nothing happened.
pub(crate) const THOUGHT_FLOOR: Duration = Duration::from_millis(100);

/// How many rows of a thought the transcript shows while it arrives.
///
/// Reasoning runs long on a hard turn, and this block is built again on every frame
/// of it: the newest rows are the ones that say the model is still at work, and the
/// beginning of a thought the reader has already gone past is not worth the wrap.
const THOUGHT_ROWS: usize = 8;

/// A line that the dock shows.
#[derive(Clone, Debug, Default)]
pub(crate) struct Docked<'a> {
    text: &'a str,
    /// Where the labels of its files are, in order.
    labels: Vec<Range<usize>>,
}

impl<'a> From<&'a str> for Docked<'a> {
    fn from(text: &'a str) -> Self {
        Self {
            text,
            labels: Vec::new(),
        }
    }
}

impl<'a> From<&'a Labelled> for Docked<'a> {
    fn from(shown: &'a Labelled) -> Self {
        Self {
            text: shown.text(),
            labels: shown.labels().to_vec(),
        }
    }
}

impl<'a> From<&'a Draft> for Docked<'a> {
    fn from(draft: &'a Draft) -> Self {
        let labels = draft.placed.iter().map(|placed| placed.range.clone());
        Self {
            text: &draft.text,
            labels: labels.collect(),
        }
    }
}

impl Docked<'_> {
    #[cfg(test)]
    pub(crate) fn text(&self) -> &str {
        self.text
    }

    /// As much of it as fits in `room` cells, its labels in the tone they have in the field.
    fn spans(&self, room: usize, palette: &Palette) -> Vec<Span<'static>> {
        let words = clip(self.text, room);
        // What an ellipsis ends is shorter than the line, and the ellipsis is of no label.
        let kept = match words == self.text {
            true => words.len(),
            false => words.len() - words.chars().next_back().map_or(0, char::len_utf8),
        };
        let mut spans = Vec::new();
        let mut at = 0;
        for label in &self.labels {
            let label = label.start.min(kept)..label.end.min(kept);
            if label.is_empty() {
                continue;
            }
            spans.push(Span::raw(words[at..label.start].to_owned()));
            at = label.end;
            spans.push(Span::styled(
                words[label].to_owned(),
                palette.style(Role::Paste),
            ));
        }
        spans.push(Span::raw(words[at..].to_owned()));
        spans
    }
}

fn docked(shown: Vec<&Labelled>) -> Vec<Docked<'_>> {
    shown.into_iter().map(Docked::from).collect()
}

/// The rows the dock takes: nothing when no line is waiting.
fn dock_rows<S>(steering: &[S], unsent: &[S], queued: &[S]) -> u16 {
    // Each unsent line says what it is, so there is no heading over them.
    let unsent = section_rows(unsent).saturating_sub(1);
    section_rows(steering) + unsent + section_rows(queued)
}

/// The rows one section of the dock takes: its heading, the lines it shows, and
/// the count of the rest.
fn section_rows<S>(lines: &[S]) -> u16 {
    if lines.is_empty() {
        return 0;
    }
    let shown = lines.len().min(DOCK_SHOWN);
    let more = usize::from(lines.len() > DOCK_SHOWN);
    (1 + shown + more) as u16
}

/// The lines that are waiting, pinned to the field they were typed into.
///
/// Two sections, in the order the session reads them: what was steered into the
/// running turn, which is read at its next boundary, and under it what is queued
/// for the turns after. Over both is what was left unsent when the session was last
/// open, where no heading says that it is read next. A waiting line is the same object
/// as a sent one (the mark, the band, the words), moved to the other edge of the
/// surface because it is waiting rather than answered. The heading is what says so in
/// words, which is why the mark takes the section's tone as well: a green turn docked
/// here would read as already sent.
fn draw_dock(frame: &mut Frame<'_>, area: Rect, view: &View<'_>) {
    let mut drawn = Vec::with_capacity(area.height as usize);
    drawn.extend(dock_unsent(&view.unsent, area.width as usize, view.palette));
    drawn.extend(dock_section(
        "Steering Messages",
        Role::Steer,
        &view.steering,
        area.width as usize,
        view.palette,
    ));
    drawn.extend(dock_section(
        "Queued Messages",
        Role::Queued,
        &view.queued,
        area.width as usize,
        view.palette,
    ));
    frame.render_widget(Paragraph::new(drawn), area);
    if view.open.is_none() && view.browse.is_none() {
        press_dock(area, view);
    }
}

/// The first and the last of the messages that wait open with a click, as with their keys.
fn press_dock(area: Rect, view: &View<'_>) {
    let ahead = dock_rows(&view.steering, &view.unsent, &[]) as usize;
    // Each with its row, as far as it has one: a queued one is under a heading.
    let unsent = (0..view.unsent.len()).map(|at| (at, at));
    let queued = (0..view.queued.len()).map(|at| (at, ahead + 1 + at));
    let waiting: Vec<(usize, usize)> = unsent.chain(queued).collect();
    let ends = [
        (waiting.first(), KeyAction::EditFirstQueued),
        (waiting.last(), KeyAction::EditLastQueued),
    ];
    for (end, action) in ends {
        if let Some((_, row)) = end.filter(|(at, _)| *at < DOCK_SHOWN) {
            view.press(area, *row, Press::Waiting(action));
        }
    }
}

/// One section of the dock, or nothing when it has no line to show.
fn dock_section(
    heading: &str,
    role: Role,
    lines: &[Docked<'_>],
    width: usize,
    palette: &Palette,
) -> Vec<Line<'static>> {
    if lines.is_empty() {
        return Vec::new();
    }
    let mut drawn = Vec::with_capacity(section_rows(lines) as usize);
    drawn.push(Line::from(Span::styled(
        format!(" {heading}"),
        palette.style(role),
    )));
    // The two shown are the two that are read next, in the order they were sent,
    // so the dock reads top to bottom the way the transcript does; what the count
    // under them stands for is what is further away in time.
    for text in lines.iter().take(DOCK_SHOWN) {
        drawn.push(turned(
            Some("◆"),
            text.spans(width.saturating_sub(2), palette),
            width,
            Ink::new(palette),
            palette.style(role),
        ));
    }
    drawn.extend(dock_rest(lines, "", palette));
    drawn
}

/// What is said ahead of a line that nothing sends by itself.
const UNSENT: &str = "Not sent: ";

/// The lines that were left unsent. They are not next in anything, so each one says so
/// itself, where the words of a narrow row are still read.
fn dock_unsent(lines: &[Docked<'_>], width: usize, palette: &Palette) -> Vec<Line<'static>> {
    let warn = palette.style(Role::Warn);
    let drawn = lines.iter().take(DOCK_SHOWN).map(|text| {
        let room = width.saturating_sub(2 + cells(UNSENT));
        let mut words = vec![Span::styled(UNSENT, warn)];
        words.extend(text.spans(room, palette));
        turned(Some("◆"), words, width, Ink::new(palette), warn)
    });
    drawn
        .chain(dock_rest(lines, " not sent", palette))
        .collect()
}

/// The count of the lines a section has no row for, which `are` what the section is of.
fn dock_rest<S>(lines: &[S], are: &str, palette: &Palette) -> Option<Line<'static>> {
    let more = lines
        .len()
        .checked_sub(DOCK_SHOWN)
        .filter(|more| *more > 0)?;
    let count = format!(" + {more} more{are}");
    Some(Line::from(Span::styled(count, palette.style(Role::Dim))))
}

/// The rows an agent's conversation keeps from the field under it: the top edge, two
/// rows to read, the line above the field, and the field's two edges.
const AGENT_FLOOR: usize = 6;

/// Draw the conversation of an agent in `app` over `area`, in a box whose foot is the
/// field that sends to it.
///
/// It is the session's own transcript, activity row, and field, drawn from another
/// app, so an agent's conversation reads and scrolls as the one it came from does.
/// `said` takes the activity row's place when there is something to say.
pub(crate) fn draw_agent(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &App,
    top: Line<'static>,
    said: Option<Line<'static>>,
) -> Settled {
    let mut view = View::from(app);
    view.begins();
    // A slash, a `!`, and an `@` are the session's own; to an agent they are text.
    view.shell = false;
    view.marks.retain(|(_, role)| *role == Role::Paste);
    let width = area.width as usize;
    let rows = prompt_rows(
        view.prompt,
        width,
        send(&view).word.is_some(),
        (area.height as usize).saturating_sub(AGENT_FLOOR),
    );
    let layout = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length((rows + 2) as u16),
    ])
    .split(area);
    let inside = |area: Rect| Rect {
        x: area.x + 1,
        width: area.width.saturating_sub(2),
        ..area
    };
    frame.render_widget(Paragraph::new(top), layout[0]);
    let settled = draw_transcript(frame, inside(layout[1]), &view);
    settled.lights_up(frame, view.palette);
    match said {
        Some(said) => {
            let mut row = inside(layout[2]);
            row.x += 1;
            row.width = row.width.saturating_sub(1);
            frame.render_widget(Paragraph::new(said), row);
        }
        None => draw_activity(frame, inside(layout[2]), &view),
    }
    draw_prompt(frame, layout[3], &view, rows, view.browse.is_none());
    if view.browse.is_some() {
        dimmed(frame, layout[3], view.palette);
    }
    let dim = view.palette.style(Role::Dim);
    let buffer = frame.buffer_mut();
    buffer.set_line(
        layout[3].x,
        layout[3].y,
        &crate::menu::seam(width, view.palette),
        area.width,
    );
    for y in layout[1].y..layout[3].y {
        for x in [area.x, area.right() - 1] {
            buffer[(x, y)].set_symbol("│").set_style(dim);
        }
    }
    settled
}

/// How a preview was drawn.
pub(crate) struct Previewed {
    pub(crate) settled: Settled,
    /// Whether all of what it asks is on screen.
    pub(crate) fits: bool,
}

/// Draw the conversation of another session in `app` over `area`, in a box whose foot is the
/// field that sends to it, or what it asks.
///
/// `said` takes the activity row's place when there is something to say. A question that would
/// have a part out of view is not drawn, and says so instead.
pub(crate) fn draw_preview(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &App,
    top: Line<'static>,
    said: Option<Line<'static>>,
) -> Previewed {
    let mut view = View::from(app);
    view.begins();
    view.shell = false;
    // Only a file is named here: what else a list offers is for the open session.
    view.menu.take_if(|menu| menu.source != Source::Files);
    let (width, height) = (area.width as usize, area.height as usize);
    let asking = view.startup.is_some();
    let modal = asking || view.permission.is_some() || view.question.is_some();
    let mut dock = dock_rows(&view.steering, &view.unsent, &view.queued) as usize;
    let mut menu = match modal {
        true => 0,
        false => view.menu.as_ref().map_or(0, |menu| menu.height() + 1),
    };
    // The top edge, the line above the field, and the field's own edges.
    let frame_rows = 4;
    let room = |taken: usize| height.saturating_sub(frame_rows + taken);
    // The question is what has to be read, and then the text that is written.
    if modal || room(dock + menu) < 3 {
        dock = 0;
    }
    if room(menu) < 3 {
        menu = 0;
        view.menu = None;
    }
    let most = match modal {
        true => room(0),
        false => room(dock + menu + PREVIEW_FLOOR),
    }
    .max(1);
    let fits = if asking {
        let layout = startup_layout(&view, width, most);
        let choices = view.startup.map_or(0, |question| question.choices.len());
        let whole = |geometry: &ApprovalGeometry| geometry.max_scroll == 0;
        layout.visible == choices && layout.approval.as_ref().is_none_or(whole)
    } else {
        let whole = |ask| permission::fits(&view, ask, width, most);
        let paged = view.question.is_some_and(crate::app::Question::is_covering);
        view.permission.map_or(!paged, whole)
    };
    let rows = if !fits {
        2.min(most)
    } else if asking {
        startup_rows(&view, width, most)
    } else if let Some(ask) = view.permission {
        permission::rows(&view, ask, width, most)
    } else if modal {
        question_rows(&view, width, most)
    } else {
        prompt_rows(view.prompt, width, send(&view).word.is_some(), most)
    };
    let layout = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(dock as u16),
        Constraint::Length(1),
        Constraint::Length(menu as u16),
        Constraint::Length((rows + 2) as u16),
    ])
    .split(area);
    let inside = |area: Rect| Rect {
        x: area.x + 1,
        width: area.width.saturating_sub(2),
        ..area
    };
    frame.render_widget(Paragraph::new(top), layout[0]);
    let mut settled = draw_transcript(frame, inside(layout[1]), &view);
    settled.lights_up(frame, view.palette);
    settled.answer_top = modal.then_some(layout[5].y);
    if dock > 0 {
        draw_dock(frame, inside(layout[2]), &view);
    }
    match said {
        Some(said) => {
            let mut row = inside(layout[3]);
            row.x += 1;
            row.width = row.width.saturating_sub(1);
            frame.render_widget(Paragraph::new(said), row);
        }
        None => draw_activity(frame, inside(layout[3]), &view),
    }
    if let Some(open) = &view.menu {
        draw_menu(frame, layout[4], &view, open);
    }
    let foot = layout[5];
    if !fits {
        draw_too_long(frame, foot, &view);
    } else if asking {
        draw_startup(frame, foot, &view, rows);
    } else if let Some(ask) = view.permission {
        permission::draw(frame, foot, &view, ask, rows, view.browse.is_none());
    } else if modal {
        draw_question(frame, foot, &view, rows, view.browse.is_none());
    } else {
        draw_prompt(frame, foot, &view, rows, view.browse.is_none());
    }
    if view.browse.is_some() {
        dimmed(frame, foot, view.palette);
    }
    // Every part is a box of its own, and here they are the parts of one.
    let dim = view.palette.style(Role::Dim);
    let buffer = frame.buffer_mut();
    let (left, right) = (area.x, area.right().saturating_sub(1));
    for y in layout[1].y..layout[4].y {
        for x in [left, right] {
            buffer[(x, y)].set_symbol("│").set_style(dim);
        }
    }
    for part in [layout[4], foot] {
        if part.height > 0 {
            buffer[(left, part.y)].set_symbol("├").set_style(dim);
            buffer[(right, part.y)].set_symbol("┤").set_style(dim);
        }
    }
    Previewed { settled, fits }
}

/// The rows of conversation that a preview keeps from the field.
const PREVIEW_FLOOR: usize = 2;

/// Draw that there is a question which does not fit.
fn draw_too_long(frame: &mut Frame<'_>, area: Rect, view: &View<'_>) {
    let width = area.width as usize;
    let border = view.palette.style(Role::Dim);
    let said = [
        (
            "It asks to run a command that does not fit here",
            Role::Prose,
        ),
        ("Open the session to read all of it and answer", Role::Dim),
    ];
    let mut lines = vec![field_edge('╭', '╮', width, border)];
    for (text, role) in said.into_iter().take(area.height.saturating_sub(2).into()) {
        let text = Span::styled(
            list::fit(text, width.saturating_sub(4)),
            view.palette.style(role),
        );
        lines.push(list::row(
            width,
            vec![text],
            Vec::new(),
            false,
            view.palette,
        ));
    }
    lines.push(field_edge('╰', '╯', width, border));
    frame.render_widget(Paragraph::new(lines), area);
}

/// How much the field's frame takes from each side: a border cell and a space.
const FIELD_INSET: usize = 2;

/// One startup box layout: the rows it draws and how many choices are visible.
struct StartupLayout {
    content: Vec<(String, Role)>,
    /// Whether all of the detail gave way, so that what is left of the box says so.
    cut: bool,
    visible: usize,
    /// The first of the rows of each choice, and the one after the last.
    choices: Vec<usize>,
    approval: Option<ApprovalGeometry>,
}

/// What drawing an approval box decided about its command and progress.
struct ApprovalGeometry {
    scroll: usize,
    viewport: usize,
    max_scroll: usize,
    viewed: bool,
}

/// The rows below the command in an approval box.
struct ApprovalFooter {
    lines: Vec<(String, Role)>,
    detail_start: usize,
    detail_len: usize,
    /// The first of the rows of the choices.
    start: usize,
    ends: Vec<usize>,
}

impl ApprovalFooter {
    /// Give up detail rows before anything else, as the plain startup box does.
    fn fit(mut self, rows: usize, reserve: usize) -> Self {
        let target = rows.saturating_sub(reserve);
        let over = self.lines.len().saturating_sub(target).min(self.detail_len);
        if over > 0 {
            self.lines
                .drain(self.detail_start..self.detail_start + over);
            for end in &mut self.ends {
                *end = end.saturating_sub(over);
            }
            self.start = self.start.saturating_sub(over);
            self.detail_len -= over;
        }
        self
    }
}

/// The command as drawn rows: the whole thing, wrapped inside the box and
/// aligned under the first line. Nothing in it can reach the terminal.
fn command_rows(command: Option<&str>, inner: usize) -> Vec<String> {
    let Some(command) = command else {
        return Vec::new();
    };
    let label = "Command: ";
    let indent = " ".repeat(label.len());
    let parts: Vec<&str> = match command.is_empty() {
        true => vec![""],
        false => command.lines().collect(),
    };
    let mut rows = Vec::new();
    for (index, part) in parts.into_iter().enumerate() {
        let prefix = match index {
            0 => label,
            _ => &indent,
        };
        let prefix_width = Span::raw(prefix).width();
        if prefix_width < inner {
            for row in wrap(part, inner - prefix_width) {
                rows.push(format!("{prefix}{row}"));
            }
        } else {
            for row in wrap(&format!("{prefix}{part}"), inner) {
                rows.push(row);
            }
        }
    }
    rows
}

/// The choices, detail and question below an approval's command.
///
/// The unsandboxed choice is held back until the whole command has been reached:
/// until then its rows are a hint that does not count as a choice.
fn approval_footer(
    view: &View<'_>,
    question: &StartupQuestion,
    inner: usize,
    show_unsandboxed: bool,
    status: Option<&str>,
) -> ApprovalFooter {
    let mut lines = Vec::new();
    if let Some(status) = status {
        lines.push((clip(status, inner), Role::Dim));
    }
    let detail_start = lines.len();
    for part in wrap(&question.detail, inner) {
        lines.push((part, Role::Dim));
    }
    let detail_len = lines.len() - detail_start;
    for part in asked(view, question, inner) {
        lines.push((part, Role::Prose));
    }
    lines.push((String::new(), Role::Dim));
    let start = lines.len();
    let mut ends = Vec::with_capacity(question.choices.len());
    let hidden = question.choices.len().saturating_sub(1);
    for (index, choice) in question.choices.iter().enumerate() {
        if !show_unsandboxed && index == hidden {
            let wrapped = wrap(choice, inner);
            let hint = clip("Read the whole command to see every choice", inner);
            for row in 0..wrapped.len() {
                let line = match row {
                    0 => hint.clone(),
                    _ => String::new(),
                };
                lines.push((line, Role::Dim));
            }
            continue;
        }
        for part in wrap(choice, inner) {
            lines.push((part, Role::Prose));
        }
        ends.push(lines.len());
    }
    ApprovalFooter {
        lines,
        detail_start,
        detail_len,
        start,
        ends,
    }
}

/// What has to be pressed to answer a question with no choice marked, from the keys that
/// mark one and take it.
fn how_to_choose(keys: &Keymap) -> Option<String> {
    let named = |action| {
        keys.first(action).map(|key| match key {
            key if key.is_plain(KeyCode::Up) => "\u{2191}".to_owned(),
            key if key.is_plain(KeyCode::Down) => "\u{2193}".to_owned(),
            key => key.caps().join("+"),
        })
    };
    let take = named(KeyAction::ApprovalChoose)?;
    let marks: Vec<String> = [KeyAction::ApprovalPrevious, KeyAction::ApprovalNext]
        .into_iter()
        .filter_map(named)
        .collect();
    (!marks.is_empty()).then(|| format!("Press {} to choose, then {take}", marks.join(" or ")))
}

/// What the top edge of a startup box says, where it has the room.
fn startup_title(view: &View<'_>, question: &StartupQuestion, inner: usize) -> Option<String> {
    let title = match view.leaving {
        true => "Leave Servo?",
        false => &question.question,
    };
    let fits = !title.contains(char::is_control) && cells(title) + 4 <= inner;
    fits.then(|| title.to_owned())
}

/// The question in the box itself: all of it, unless the top edge asks it.
fn asked(view: &View<'_>, question: &StartupQuestion, inner: usize) -> Vec<String> {
    if !view.leaving && startup_title(view, question, inner).is_some() {
        return Vec::new();
    }
    wrap(&question.question, inner)
}

/// The lines of a plain startup question, wrapped to the box's inside width.
fn plain_startup(
    view: &View<'_>,
    question: &StartupQuestion,
    inner: usize,
    rows: usize,
) -> StartupLayout {
    let mut lines = Vec::new();
    // A question with nothing to say ahead of it starts on the first row.
    if !question.detail.is_empty() {
        for part in wrap(&question.detail, inner) {
            lines.push((part, Role::Dim));
        }
    }
    let detail = lines.len();
    for part in asked(view, question, inner) {
        lines.push((part, Role::Prose));
    }
    // The air above the choices, which says how to mark one until one is marked. It takes
    // the same rows either way, so marking one moves nothing.
    let air = lines.len();
    let how = match view.leaving {
        true => None,
        false => how_to_choose(view.keys),
    };
    for part in wrap(&how.unwrap_or_default(), inner) {
        let said = view.startup_pick.is_none().then_some(part);
        lines.push((said.unwrap_or_default(), Role::Dim));
    }
    let air = air..lines.len();
    let start = lines.len();
    // Where each choice ends, to say afterwards how many are in view.
    let mut ends = Vec::with_capacity(question.choices.len());
    for (index, choice) in question.choices.iter().enumerate() {
        let selected = view.startup_pick == Some(index);
        let tone = match selected || view.startup_ready {
            true => Role::Prose,
            false => Role::Dim,
        };
        for part in wrap(choice, inner) {
            lines.push((part, tone));
        }
        ends.push(lines.len());
    }
    // The detail gives up its rows first, and then the air above the choices: a
    // reader who cannot see the choices would be choosing blind.
    let mut over = lines.len().saturating_sub(rows).min(detail);
    lines.drain(detail - over..detail);
    // What is left says that it is not the whole: the last row of the detail that is
    // kept, or the question when none is.
    let cut = over > 0 && over == detail;
    let titled = !view.leaving && startup_title(view, question, inner).is_some();
    if over > 0 && !(cut && titled) {
        let (row, said) = match detail - over {
            0 => (0, format!("\u{2026} {}", lines[0].0)),
            kept => (
                kept - 1,
                format!("{} \u{2026}", lines[kept - 1].0.trim_end()),
            ),
        };
        lines[row].0 = clip(&said, inner);
    }
    if lines.len() > rows {
        lines.drain(air.start - over..air.end - over);
        over += air.len();
    }
    // Choices whose rows are all in view, counted from the first.
    let visible = ends.iter().take_while(|end| **end - over <= rows).count();
    StartupLayout {
        content: lines,
        cut,
        visible,
        choices: [start].iter().chain(&ends).map(|at| at - over).collect(),
        approval: None,
    }
}

/// Lay out an approval box: the whole command scrolls in its own viewport above a
/// footer that keeps the refusal and choices readable.
fn approval_startup(
    view: &View<'_>,
    approval: &Approval,
    question: &StartupQuestion,
    inner: usize,
    rows: usize,
) -> StartupLayout {
    let command = command_rows(approval.command(), inner);
    let total = command.len();
    // Leave the command a useful share of the box even when the footer is long,
    // but never more than it has.
    let reserve = match total {
        0 => 0,
        _ => total.min((rows / 2).max(1)),
    };
    let open = approval.viewed() || !approval.offers_unsandboxed();
    let base = approval_footer(view, question, inner, open, None).fit(rows, reserve);
    let overflow = total > rows.saturating_sub(base.lines.len());
    let mut footer = match overflow {
        true => approval_footer(view, question, inner, open, Some("")).fit(rows, reserve),
        false => base,
    };
    let viewport = match total {
        0 => 0,
        _ => rows.saturating_sub(footer.lines.len()),
    };
    let max_scroll = total.saturating_sub(viewport);
    let scroll = approval.scroll().min(max_scroll);
    let status = overflow.then(|| {
        let (first, last) = match viewport {
            0 => (0, 0),
            _ => (scroll + 1, scroll.saturating_add(viewport).min(total)),
        };
        let page = |action| view.keys.first(action).map(|key| key.caps().join("+"));
        let paging = match (
            page(KeyAction::ApprovalPageUp),
            page(KeyAction::ApprovalPageDown),
        ) {
            (Some(up), Some(down)) => format!(", {up}/{down} to scroll"),
            _ => String::new(),
        };
        format!("Lines {first}-{last} of {total}{paging}")
    });
    if let (true, Some(line)) = (overflow, status.as_deref())
        && let Some(first) = footer.lines.first_mut()
    {
        first.0 = clip(line, inner);
    }
    let at_end = total == 0 || (viewport > 0 && scroll.saturating_add(viewport) >= total);
    let viewed = approval.viewed() || at_end;
    if viewed && !approval.viewed() {
        footer = approval_footer(view, question, inner, true, status.as_deref()).fit(rows, reserve);
    }
    let shown = command.iter().skip(scroll).take(viewport);
    let mut content = Vec::with_capacity(shown.len() + footer.lines.len());
    for line in shown {
        content.push((line.clone(), Role::Prose));
    }
    let prefix = content.len();
    content.extend(footer.lines);
    let visible = footer
        .ends
        .iter()
        .take_while(|end| prefix + **end <= rows)
        .count();
    let choices = [footer.start].into_iter().chain(footer.ends);
    StartupLayout {
        content,
        cut: false,
        visible,
        choices: choices.map(|at| prefix + at).collect(),
        approval: Some(ApprovalGeometry {
            scroll,
            viewport,
            max_scroll,
            viewed,
        }),
    }
}

/// Lay out a grant request: the agent when one asks, what is asked, then the
/// command when there is one, and the fixed choices below. The question and
/// choices stay on screen while the agent and command give up rows first.
fn grant_startup(
    view: &View<'_>,
    grant: &Grant,
    question: &StartupQuestion,
    inner: usize,
    rows: usize,
) -> StartupLayout {
    let question_rows: Vec<(String, Role)> = asked(view, question, inner)
        .into_iter()
        .map(|line| (line, Role::Prose))
        .collect();
    let command_rows: Vec<(String, Role)> = match question.detail.is_empty() {
        true => Vec::new(),
        false => wrap(&question.detail, inner)
            .into_iter()
            .map(|line| (line, Role::Dim))
            .collect(),
    };
    let agent_rows: Vec<(String, Role)> = grant.agent().map_or_else(Vec::new, |agent| {
        wrap(&format!("Agent: {agent}"), inner)
            .into_iter()
            .map(|line| (line, Role::Dim))
            .collect()
    });
    let mut choice_rows = Vec::new();
    let mut choice_ends = Vec::with_capacity(question.choices.len());
    for (index, choice) in question.choices.iter().enumerate() {
        let selected = view.startup_pick == Some(index);
        let tone = match selected || view.startup_ready {
            true => Role::Prose,
            false => Role::Dim,
        };
        for part in wrap(choice, inner) {
            choice_rows.push((part, tone));
        }
        choice_ends.push(choice_rows.len());
    }
    let mut room = rows.saturating_sub(question_rows.len() + choice_rows.len());
    let mut kept_agent = agent_rows;
    if kept_agent.len() > room {
        kept_agent.truncate(room);
        room = 0;
    } else {
        room -= kept_agent.len();
    }
    let mut kept_command = command_rows;
    if kept_command.len() > room {
        kept_command.truncate(room);
        if let Some(last) = kept_command.last_mut() {
            last.0 = clip(&format!("{} \u{2026}", last.0.trim_end()), inner);
        }
        room = 0;
    } else {
        room -= kept_command.len();
    }
    let mut lines = Vec::new();
    lines.extend(kept_agent);
    lines.extend(question_rows);
    lines.extend(kept_command);
    if room >= 1 {
        lines.push((String::new(), Role::Dim));
    }
    let base = lines.len();
    lines.extend(choice_rows);
    let visible = choice_ends
        .iter()
        .take_while(|end| base + **end <= rows)
        .count();
    let choices = [0].into_iter().chain(choice_ends);
    StartupLayout {
        content: lines,
        cut: false,
        visible,
        choices: choices.map(|at| base + at).collect(),
        approval: None,
    }
}

fn startup_layout(view: &View<'_>, width: usize, rows: usize) -> StartupLayout {
    let Some(question) = view.startup else {
        return StartupLayout {
            content: Vec::new(),
            cut: false,
            visible: 0,
            choices: Vec::new(),
            approval: None,
        };
    };
    let inner = width.saturating_sub(FIELD_INSET * 2).max(1);
    match (view.approval, view.grant) {
        (Some(approval), _) => approval_startup(view, approval, question, inner, rows),
        (_, Some(grant)) => grant_startup(view, grant, question, inner, rows),
        _ => plain_startup(view, question, inner, rows),
    }
}

/// How many rows the startup box needs, within what the layout lends it.
fn startup_rows(view: &View<'_>, width: usize, most: usize) -> usize {
    let most = most.max(1);
    startup_layout(view, width, most)
        .content
        .len()
        .min(most)
        .max(1)
}

/// The rows of a box that are not its edges.
fn inside_box(area: Rect) -> Rect {
    Rect {
        y: area.y + 1,
        height: area.height.saturating_sub(2),
        ..area
    }
}

/// Draw the startup question in the prompt slot, with no prompt or send arrow:
/// the question replaces the field until it is answered.
fn draw_startup(frame: &mut Frame<'_>, area: Rect, view: &View<'_>, rows: usize) {
    let width = area.width as usize;
    let border = view.palette.style(Role::Dim);
    let layout = startup_layout(view, width, rows);
    if let (Some(approval), Some(geometry)) = (view.approval, &layout.approval) {
        approval.record(
            geometry.scroll,
            geometry.viewport,
            geometry.max_scroll,
            geometry.viewed,
        );
    }
    let inside = inside_box(area);
    for (index, rows) in layout.choices.windows(2).take(layout.visible).enumerate() {
        for row in rows[0]..rows[1] {
            view.press(inside, row, Press::Choice(index));
        }
    }
    // Said back to the box, which takes only the choices that can be read.
    if let Some(shown) = view.shown {
        shown.set(layout.visible);
    }
    let mut drawn: Vec<Line<'static>> = Vec::with_capacity(rows + 2);
    let title = view
        .startup
        .and_then(|question| startup_title(view, question, question_inner(width)));
    let title = match (title, layout.cut && !view.leaving) {
        (Some(title), true) => format!("\u{2026} {title}"),
        (title, _) => title.unwrap_or_default(),
    };
    drawn.push(question_edge(width, &title, None, view.palette));
    for index in 0..rows {
        let (text, role) = layout
            .content
            .get(index)
            .cloned()
            .unwrap_or_else(|| (String::new(), Role::Dim));
        let pad = width.saturating_sub(FIELD_INSET + cells(&text) + 1);
        let spans = vec![
            Span::styled("│", border),
            Span::raw(" "),
            Span::styled(text, view.palette.style(role)),
            Span::raw(" ".repeat(pad)),
            Span::styled("│", border),
        ];
        drawn.push(Line::from(spans));
    }
    drawn.push(field_edge('╰', '╯', width, border));
    frame.render_widget(Paragraph::new(drawn), area);
    if let Some(pick) = view.startup_pick.filter(|pick| *pick < layout.visible) {
        let marked = layout.choices[pick]..layout.choices[pick + 1];
        list::select(frame.buffer_mut(), area, marked, view.palette);
    }
}

/// The label on the owner-question box: `Question`, unless the model named it.
fn question_label(question: &Question) -> String {
    question
        .title
        .as_deref()
        .map(|title| one_line(&servo_agent_plugin_sdk::without_escapes(title), usize::MAX))
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| "Question".to_owned())
}

/// The room inside the owner-question box for its text.
fn question_inner(width: usize) -> usize {
    width.saturating_sub(FIELD_INSET * 2).max(1)
}

/// The question's text, wrapped after stripping terminal instructions, what is told with it,
/// and after it what is not as usual about it. The agent that asks stands above it, with an
/// empty row between.
fn question_lines(view: &View<'_>, inner: usize) -> Vec<Piece> {
    let Some(question) = view.question else {
        return vec![Piece::new()];
    };
    let palette = view.palette;
    let said = |text: String, role: Role| vec![Span::styled(text, palette.style(role))];
    let mut lines: Vec<Piece> = Vec::new();
    if let Some(agent) = question_agent(question, inner) {
        let parts = agent.into_iter();
        lines.push(parts.flat_map(|(text, role)| said(text, role)).collect());
        lines.push(Piece::new());
    }
    let text = servo_agent_plugin_sdk::without_escapes(&question.text);
    let told = &question.look.lines;
    // The edge of the box says it already.
    if told.is_empty() || text != question_label(question) {
        match question.look.markdown {
            true => {
                let rows = steps::written(question, Text::Words, &text, inner, palette);
                lines.extend(rows.iter().cloned());
            }
            false => {
                let rows = question_words(&text, inner);
                lines.extend(rows.into_iter().map(|row| said(row, Role::Prose)));
            }
        }
        if !told.is_empty() {
            lines.push(Piece::new());
        }
    }
    lines.extend(question_told(view, told, inner));
    if let Some(warning) = question_warning(question, inner) {
        let role = match question.look.refused {
            true => Role::Alert,
            false => Role::Warn,
        };
        lines.push(said(warning, role));
    }
    lines
}

/// `text` in rows of `inner` cells.
fn question_words(text: &str, inner: usize) -> Vec<String> {
    let rows = text.split('\n').flat_map(|line| {
        let mut rows = wrap(line, inner);
        // The space that a row was broken at does not open the next one.
        for row in rows.iter_mut().skip(1) {
            row.drain(..row.len() - row.trim_start().len());
        }
        rows
    });
    rows.collect()
}

/// What is told with a question, with the names of its facts in a column of their own.
fn question_told(view: &View<'_>, told: &[QuestionLine], inner: usize) -> Vec<Piece> {
    let palette = view.palette;
    let clean = servo_agent_plugin_sdk::without_escapes;
    let names = told.iter().filter_map(|line| match line {
        QuestionLine::Field { name, .. } => Some(cells(&clean(name))),
        _ => None,
    });
    let column = (names.max().unwrap_or(0) + GAP).min(inner / 2);
    let mut lines: Vec<Piece> = Vec::new();
    for line in told {
        let (words, role) = match line {
            QuestionLine::Field { name, value, warns } => {
                let role = if *warns { Role::Warn } else { Role::Prose };
                let mut name = clip(&clean(name), column.saturating_sub(GAP));
                for row in question_words(&clean(value), (inner - column).max(1)) {
                    let pad = " ".repeat(column - cells(&name));
                    lines.push(vec![
                        Span::styled(name + &pad, palette.style(Role::Dim)),
                        Span::styled(row, palette.style(role)),
                    ]);
                    name = String::new();
                }
                continue;
            }
            QuestionLine::Row { row, widget } => {
                let look = crate::widgets::Look {
                    quiet: false,
                    ..view.widget_look()
                };
                lines.push(crate::widgets::told(row, widget.as_deref(), look, inner));
                continue;
            }
            QuestionLine::Text { text, .. } => (clean(text), Role::Prose),
            QuestionLine::Note { text } => (clean(text), Role::Dim),
            QuestionLine::Added { text } => (format!("+ {}", clean(text)).into(), Role::User),
            QuestionLine::Removed { text } => (format!("- {}", clean(text)).into(), Role::Alert),
            // What this version does not know is said to be missing, and never left out.
            _ => (crate::browser::reading::MISSING.into(), Role::Warn),
        };
        let rows = question_words(&words, inner);
        lines.extend(
            rows.into_iter()
                .map(|row| vec![Span::styled(row, palette.style(role))]),
        );
    }
    lines
}

/// The row that names the agent that asks, as the box of a permission question has it.
fn question_agent(question: &Question, inner: usize) -> Option<Vec<(String, Role)>> {
    let agent = question.agent.as_ref()?;
    let lead = if inner < permission::LABELLED {
        ""
    } else {
        permission::AGENT
    };
    let mut room = inner;
    let parts = [
        (lead.to_owned(), Role::Dim),
        (agent.id.clone(), Role::Accent),
        (" ".to_owned(), Role::Prose),
    ];
    let parts = parts.into_iter().chain(asking_name(agent));
    let cut = parts.map_while(|(text, role)| {
        if room == 0 {
            return None;
        }
        let text = clamp(&text, room);
        room = room.saturating_sub(cells(&text));
        Some((text, role))
    });
    Some(cut.collect())
}

/// What an agent that asks is called, where another program is known by its color.
fn asking_name(agent: &servo_agent_plugin_sdk::AskingAgent) -> Vec<(String, Role)> {
    let label = &agent.label;
    let Some(program) = agent
        .program
        .map(servo_agent_plugin_sdk::AgentProgram::as_str)
    else {
        return vec![(label.clone(), Role::Prose)];
    };
    let mut name = vec![(format!("@{program}"), Role::of_agent(program))];
    if label != program {
        name.push((format!(" {label}"), Role::Prose));
    }
    name
}

/// The one line that stands out in the question's box, if it has one.
fn question_warning(question: &Question, inner: usize) -> Option<String> {
    let warning = question.look.warning.as_deref()?;
    let warning = servo_agent_plugin_sdk::without_escapes(warning);
    Some(one_line(&warning, inner))
}

/// One question input as it is drawn: terminal controls stripped, with the caret
/// mapped into the stripped text and the paste marks kept when the bytes did not
/// move.
struct QuestionInput {
    empty: bool,
    lines: Vec<String>,
    offsets: Vec<usize>,
    cursor_row: usize,
    cursor_col: usize,
    held: Vec<Range<usize>>,
}

/// The answer of `question` as its box shows it. Of a secret, only the length is drawn.
fn question_answer(question: &Question, inner: usize) -> QuestionInput {
    if !question.look.secret {
        return question_input(&question.answer, inner);
    }
    let count = question.answer.text().trim().chars().count();
    let noun = if count == 1 {
        "character"
    } else {
        "characters"
    };
    let line = clamp(&format!("{count} {noun}"), inner);
    QuestionInput {
        empty: count == 0,
        cursor_row: 0,
        cursor_col: cells(&line),
        offsets: vec![0],
        lines: vec![line],
        held: Vec::new(),
    }
}

fn question_input(input: &crate::input::Input, inner: usize) -> QuestionInput {
    let raw = input.text();
    let safe = servo_agent_plugin_sdk::without_escapes(raw);
    let stripped = matches!(&safe, Cow::Owned(_));
    let text = safe.into_owned();
    let cursor = if stripped {
        let at = input.cursor().min(raw.len());
        servo_agent_plugin_sdk::without_escapes(&raw[..at]).len()
    } else {
        input.cursor()
    };
    let held = if stripped { Vec::new() } else { input.held() };
    let lines = prompt_lines(&text, inner);
    let offsets = prompt_offsets(&text, inner);
    let (cursor_row, cursor_col) = prompt_cursor(&text, cursor, inner);
    QuestionInput {
        empty: raw.trim().is_empty(),
        lines,
        offsets,
        cursor_row,
        cursor_col,
        held,
    }
}

/// One choice as drawn, with, for a multi-select question, the mark of a Markdown task item that says whether it is
/// picked. Each part keeps its own tone, and together they fit in `inner` cells.
fn question_choice(view: &View<'_>, index: usize, inner: usize) -> Vec<(String, Role)> {
    let Some(question) = view.question else {
        return Vec::new();
    };
    let checked = question.multiple && question.selected.get(index).copied().unwrap_or(false);
    let choice = question
        .choices
        .get(index)
        .map(|choice| servo_agent_plugin_sdk::without_escapes(choice))
        .unwrap_or_default();
    let mut parts = Vec::new();
    if question.multiple {
        parts.push(if checked {
            ("✓ ", Role::Accent)
        } else {
            ("○ ", Role::Dim)
        });
    }
    // What each does stands in a column of its own beside them.
    let label = |choice: &str| cells(&servo_agent_plugin_sdk::without_escapes(choice));
    let about = |index: usize| question.look.about.get(index).filter(|it| !it.is_empty());
    let explained = question.choices.iter().enumerate();
    let explained = explained.filter(|(index, _)| about(*index).is_some());
    let widest = explained.map(|(_, it)| label(it)).max();
    let about = about(index);
    let about = about.map(|about| {
        let gap = widest.unwrap_or_default().saturating_sub(cells(&choice)) + 3;
        let about = servo_agent_plugin_sdk::without_escapes(about);
        format!("{}{about}", " ".repeat(gap))
    });
    parts.push((&choice, Role::Prose));
    parts.extend(about.as_deref().map(|about| (about, Role::Dim)));
    if question.look.recommended == Some(index) {
        parts.push(("   recommended", Role::Dim));
    }
    let mut room = inner;
    parts
        .into_iter()
        .map_while(|(part, role)| {
            // `clamp` marks what it cut, so a part with no room at all is left out.
            if room == 0 {
                return None;
            }
            let part = clamp(part, room);
            room = room.saturating_sub(cells(&part));
            Some((part, role))
        })
        .collect()
}

/// One row of the choices of a question.
enum ChoiceRow {
    Choice(usize),
    /// What the choices below it have in common.
    Heading(String),
    Gap,
}

/// The choices of `question` with the headings that they stand under. A gap sets each group
/// apart, also from the choices after it that have no heading.
fn choice_rows(question: &Question) -> Vec<ChoiceRow> {
    let mut rows = Vec::with_capacity(question.choices.len());
    let mut under = "";
    for index in 0..question.choices.len() {
        let group = question.look.groups.get(index).map_or("", String::as_str);
        if group != under {
            if index > 0 {
                rows.push(ChoiceRow::Gap);
            }
            if !group.is_empty() {
                let heading = servo_agent_plugin_sdk::without_escapes(group);
                rows.push(ChoiceRow::Heading(one_line(&heading, usize::MAX)));
            }
            under = group;
        }
        rows.push(ChoiceRow::Choice(index));
    }
    rows
}

/// What the question says of the selected choice, in as many rows as the longest of these
/// texts takes, so that the box keeps its height while the selection moves.
fn choice_detail(question: &Question, inner: usize, palette: &Palette) -> Vec<Piece> {
    let of = |(at, detail): (usize, &String)| {
        let detail = servo_agent_plugin_sdk::without_escapes(detail);
        if detail.trim().is_empty() {
            return Vec::new();
        }
        if question.look.markdown {
            return steps::written(question, Text::Detail(at), &detail, inner, palette).to_vec();
        }
        let mut rows = wrap(&detail, inner);
        for row in rows.iter_mut().skip(1) {
            row.drain(..row.len() - row.trim_start().len());
        }
        let dim = palette.style(Role::Dim);
        let rows = rows.into_iter().map(|row| vec![Span::styled(row, dim)]);
        rows.collect()
    };
    let mut details: Vec<_> = question.look.details.iter().enumerate().map(of).collect();
    let height = details.iter().map(Vec::len).max().unwrap_or_default();
    let mut rows = match question.pick < details.len() {
        true => details.swap_remove(question.pick),
        false => Vec::new(),
    };
    rows.resize(height, Piece::new());
    rows
}

/// How many inner rows the owner-question box needs, within what the layout lends
/// it. The choices or draft keep at least one row so they are always visible.
fn question_rows(view: &View<'_>, width: usize, most: usize) -> usize {
    let Some(question) = view.question else {
        return 1;
    };
    // Its page covers it.
    if question.is_covering() {
        return 1;
    }
    let wanted = steps::Shares::wanted(question, width, view.palette, |inner, least| {
        question_needs(view, question_inner(width), inner, least)
    });
    wanted.min(most.max(1)).max(1)
}

/// How many rows the question or its summary takes at a width of `whole`, when its answers
/// have `inner` of it and at least `least` rows.
fn question_needs(view: &View<'_>, whole: usize, inner: usize, least: usize) -> usize {
    let Some(question) = view.question else {
        return 1;
    };
    if question.in_summary() {
        return steps::summary(question, whole, view.palette).len();
    }
    let q_rows = question_lines(view, whole).len();
    let body = if question.is_choice() {
        let context = question_input(&question.context, inner).lines.len().max(1);
        let context = match question.look.only_choices {
            true => 0,
            false => 1 + context,
        };
        let detail = choice_detail(question, inner, view.palette).len();
        let detail = detail + usize::from(detail > 0);
        choice_rows(question).len() + detail + usize::from(question.blank) + context
    } else {
        question_answer(question, inner).lines.len().max(1)
    };
    q_rows.max(1) + 1 + body.max(least)
}

/// A line of the question, marked with an ellipsis when later lines fell outside
/// the box's rows.
fn question_drawn_line(lines: &[Piece], index: usize, shown: usize, inner: usize) -> Piece {
    let line = lines.get(index).cloned().unwrap_or_default();
    if index + 1 == shown && shown < lines.len() {
        let mut cut = cut_spans(line, inner.saturating_sub(1));
        let style = cut.last().map(|span| span.style).unwrap_or_default();
        if !cut.last().is_some_and(|span| span.content.ends_with('…')) {
            cut.push(Span::styled("…", style));
        }
        return cut;
    }
    line
}

/// The top edge of the owner-question box, carrying its title when there is room.
fn question_edge(
    width: usize,
    label: &str,
    workflow: Option<&str>,
    palette: &Palette,
) -> Line<'static> {
    let border = palette.style(Role::Dim);
    let prose = palette.style(Role::Prose);
    let room = width.saturating_sub(5);
    let label = one_line(label, room);
    if !label.is_empty() && cells(&label) + 5 <= width {
        let fill = width - cells(&label) - 5;
        let mut spans = vec![Span::styled("╭─ ", border)];
        spans.extend(crate::list::naming(&label, workflow, prose, palette));
        let end = format!(" {}{}", "─".repeat(fill), "╮");
        spans.push(Span::styled(end, border));
        Line::from(spans)
    } else {
        field_edge('╭', '╮', width, border)
    }
}

/// Draw the owner question in the field slot: a distinct box carrying the
/// sanitized question and either choice rows with an optional context field or the
/// free-form multiline editor. The box shows as many rows as fit and scrolls
/// choices, context, or the draft around the current position when the terminal
/// cannot hold all of it.
fn draw_question(frame: &mut Frame<'_>, area: Rect, view: &View<'_>, rows: usize, cursor: bool) {
    let Some(question) = view.question else {
        return;
    };
    let width = area.width as usize;
    let palette = view.palette;
    let border = palette.style(Role::Dim);
    let shares = steps::Shares::of(question, width, rows.max(1), palette, |inner, least| {
        question_needs(view, question_inner(width), inner, least)
    });
    let (inner, lead) = (shares.inner, shares.head);
    let label = match question.in_summary() {
        true => "Your answers".to_owned(),
        false => question_label(question),
    };
    let mut drawn: Vec<Line<'static>> = Vec::with_capacity(rows + 2);
    drawn.push(question_edge(
        width,
        &label,
        question.look.workflow.as_deref(),
        palette,
    ));
    let boxed = |line: Piece| {
        let pad =
            width.saturating_sub(FIELD_INSET * 2 + line.iter().map(Span::width).sum::<usize>());
        let mut spans = vec![Span::styled("│", border), Span::raw(" ")];
        spans.extend(line);
        spans.push(Span::raw(" ".repeat(pad + 1)));
        spans.push(Span::styled("│", border));
        Line::from(spans)
    };
    if lead > 0 {
        let (row, spots) = steps::titles(question, question_inner(width), palette);
        for (index, (at, wide)) in spots.into_iter().enumerate() {
            let spot = Rect {
                x: area.x + (FIELD_INSET + at) as u16,
                width: wide as u16,
                ..inside_box(area)
            };
            view.press(spot.intersection(area), 0, Press::Step(index));
        }
        drawn.push(boxed(row));
        drawn.extend((1..lead).map(|_| boxed(Piece::new())));
    }
    let whole = question_inner(width);
    let foot = lead + shares.main;
    let mut under: Vec<Line<'static>> = Vec::new();
    if shares.below > 0 {
        let rows = shares.below - 1;
        let place = Rect {
            y: area.y + 1 + (foot + 1) as u16,
            height: rows as u16,
            ..area
        };
        let preview = steps::preview(question, whole, rows, place, palette);
        under.push(boxed(Piece::new()));
        under.extend(preview.into_iter().map(boxed));
    }
    if let Some(sure) = steps::sure(question, whole, palette).filter(|_| shares.note > 0) {
        under.extend((1..shares.note).map(|_| boxed(Piece::new())));
        under.push(boxed(sure));
    }
    if question.in_summary() {
        let mut lines = steps::summary(question, whole, palette);
        lines.resize(shares.main, Piece::new());
        drawn.extend(lines.into_iter().map(boxed));
        drawn.extend(under);
        drawn.push(field_edge('╰', '╯', width, border));
        frame.render_widget(Paragraph::new(drawn), area);
        return;
    }
    let rows = shares.main;
    // What is marked in the box ends where a preview begins.
    let main = Rect {
        y: area.y + lead as u16,
        width: match shares.beside.is_some() {
            true => (inner + FIELD_INSET * 2) as u16,
            false => area.width,
        },
        height: (rows + 2) as u16,
        ..area
    };
    let q_lines = question_lines(view, whole);
    let choice = question.is_choice();
    let choice_lines: Vec<Vec<(String, Role)>> = (0..question.choices.len())
        .map(|index| question_choice(view, index, inner))
        .collect();
    let laid = choice_rows(question);
    let detail = choice_detail(question, inner, palette);
    let detail_total = detail.len() + usize::from(!detail.is_empty());
    let answer = question_answer(question, inner);
    let takes_context = choice && !question.look.only_choices;
    let context_input = takes_context.then(|| question_input(&question.context, inner));
    let mut cursor_col = answer.cursor_col;
    let placeholder = (!choice && answer.empty).then_some(match question.blank {
        _ if question.look.secret => ("Paste it here", Role::Dim),
        true => ("Type a non-blank answer.", Role::Alert),
        false => ("Type an answer.", Role::Dim),
    });
    if placeholder.is_some() {
        cursor_col = 0;
    }
    let choice_alert = choice && question.blank;
    let context_focus = choice && question.context_focused;

    let rows = rows.max(1);
    let context_gap = usize::from(takes_context);
    let context_total = context_input
        .as_ref()
        .map_or(0, |input| input.lines.len().max(1));
    let body_total = if choice {
        laid.len() + detail_total + usize::from(choice_alert) + context_gap + context_total
    } else {
        answer.lines.len().max(1)
    };
    // A preview beside the choices needs its rows too.
    let body_total = body_total.max(steps::beside(question, shares.beside, palette));
    let gap = usize::from(rows >= 3 && !q_lines.is_empty() && body_total > 0);
    let available = rows.saturating_sub(gap);
    let mut body_rows = body_total.min((available / 2).max(1)).min(available);
    let mut q_rows = q_lines.len().min(available.saturating_sub(body_rows));
    let mut left = available.saturating_sub(q_rows + body_rows);
    let add = left.min(body_total.saturating_sub(body_rows));
    body_rows += add;
    left -= add;
    let add = left.min(q_lines.len().saturating_sub(q_rows));
    q_rows += add;
    let gap = if gap == 1 && q_rows > 0 && body_rows > 0 {
        1
    } else {
        0
    };

    let alert_rows = usize::from(choice_alert && body_rows >= 2);
    // What a choice does stays in view before the other choices do, which scroll.
    let detail_rows = detail.len().min(body_rows.saturating_sub(alert_rows + 1));
    let listed = laid.len() + detail_rows + alert_rows;
    let detail_gap = usize::from(detail_rows > 0 && body_rows > listed);
    let listed = listed + detail_gap;
    let show_context = choice && context_input.is_some() && body_rows > listed + context_gap;
    let context_gap_rows = if show_context { context_gap } else { 0 };
    let context_rows = if show_context {
        body_rows
            .saturating_sub(listed + context_gap_rows)
            .min(context_total)
    } else {
        0
    };
    let below = detail_gap + detail_rows + alert_rows + context_gap_rows + context_rows;
    let choice_rows = body_rows.saturating_sub(below).min(laid.len());
    let picked = laid
        .iter()
        .position(|row| matches!(row, ChoiceRow::Choice(index) if *index == question.pick))
        .unwrap_or_default();
    let first_choice = picked
        .saturating_sub(choice_rows.saturating_sub(1))
        .min(laid.len().saturating_sub(choice_rows));
    let detail_start = choice_rows + detail_gap;
    let alert_start = detail_start + detail_rows;
    let context_start = alert_start + alert_rows + context_gap_rows;
    let first_answer = if body_rows == 0 {
        0
    } else {
        answer
            .cursor_row
            .saturating_sub(body_rows.saturating_sub(1))
            .min(answer.lines.len().saturating_sub(body_rows))
    };
    let first_context = if context_rows == 0 {
        0
    } else {
        context_input
            .as_ref()
            .map(|input| {
                input
                    .cursor_row
                    .saturating_sub(context_rows.saturating_sub(1))
                    .min(input.lines.len().saturating_sub(context_rows))
            })
            .unwrap_or(0)
    };
    let body_start = q_rows + gap;
    let beside = shares.beside.map(|wide| {
        let place = Rect {
            x: area.x + (FIELD_INSET + inner + GAP) as u16,
            y: area.y + (1 + lead + body_start) as u16,
            width: wide as u16,
            height: body_rows as u16,
        };
        steps::preview(question, wide, body_rows, place, palette)
    });
    let place = Rect {
        y: area.y + 1 + lead as u16,
        height: q_rows as u16,
        ..area
    };
    let words = steps::words_in_view(view, question, &q_lines, whole, place);

    let mut on = None;
    for y in 0..rows {
        let mut spans = vec![Span::styled("│", border), Span::raw(" ")];
        let mut text_width = 0usize;
        if y < q_rows {
            let line = words.get(y).cloned().unwrap_or_default();
            text_width = line.iter().map(Span::width).sum();
            spans.extend(line);
        } else if y >= body_start && y < body_start + body_rows {
            let at = y - body_start;
            if choice {
                let inside = inside_box(main);
                if at < choice_rows {
                    match laid.get(first_choice + at) {
                        Some(&ChoiceRow::Choice(index)) => {
                            view.press(inside, y, Press::Choice(index));
                            if index == question.pick {
                                on = Some(y);
                            }
                            for (text, role) in choice_lines.get(index).into_iter().flatten() {
                                text_width += cells(text);
                                spans.push(Span::styled(text.clone(), palette.style(*role)));
                            }
                        }
                        Some(ChoiceRow::Heading(heading)) => {
                            let line = clamp(heading, inner);
                            text_width = cells(&line);
                            spans.push(Span::styled(line, palette.style(Role::Dim)));
                        }
                        Some(ChoiceRow::Gap) | None => {}
                    }
                } else if at >= detail_start && at < alert_start {
                    let line = question_drawn_line(&detail, at - detail_start, detail_rows, inner);
                    text_width = line.iter().map(Span::width).sum();
                    spans.extend(line);
                } else if alert_rows == 1 && at == alert_start {
                    let line = clamp("Select at least one choice.", inner);
                    text_width = cells(&line);
                    spans.push(Span::styled(line, palette.style(Role::Alert)));
                } else if show_context && at >= context_start {
                    let context_at = at - context_start;
                    view.press(inside, y, Press::Beside);
                    if let Some(context) = &context_input {
                        if context_at == 0 && context.empty {
                            let hint = if context_focus {
                                "Type additional context."
                            } else {
                                "Tab to add additional context."
                            };
                            let line = clamp(hint, inner);
                            text_width = cells(&line);
                            spans.push(Span::styled(line, palette.style(Role::Dim)));
                        } else {
                            let index = first_context + context_at;
                            let line = context.lines.get(index).cloned().unwrap_or_default();
                            let text = clamp(&line, inner);
                            text_width = cells(&text);
                            match context.offsets.get(index) {
                                Some(&offset) if text == line && !context.held.is_empty() => {
                                    spans.extend(marked(
                                        &text,
                                        offset,
                                        &context.held,
                                        palette.style(Role::Dim),
                                    ));
                                }
                                _ => spans.push(Span::raw(text)),
                            }
                        }
                    }
                }
            } else if let Some((hint, role)) = placeholder
                && at == 0
            {
                let line = clamp(hint, inner);
                text_width = cells(&line);
                spans.push(Span::styled(line, palette.style(role)));
            } else {
                let index = first_answer + at;
                let line = answer.lines.get(index).cloned().unwrap_or_default();
                let text = clamp(&line, inner);
                text_width = cells(&text);
                match answer.offsets.get(index) {
                    Some(&offset) if text == line && !answer.held.is_empty() => {
                        spans.extend(marked(
                            &text,
                            offset,
                            &answer.held,
                            palette.style(Role::Dim),
                        ));
                    }
                    _ => spans.push(Span::raw(text)),
                }
            }
        }
        let pad = match beside.as_ref().filter(|_| y >= body_start) {
            Some(preview) => {
                let line = preview.get(y - body_start).cloned().unwrap_or_default();
                let drawn = line.iter().map(Span::width).sum::<usize>();
                let gap = (inner + GAP).saturating_sub(text_width);
                spans.push(Span::raw(" ".repeat(gap)));
                spans.extend(line);
                whole.saturating_sub(inner + GAP + drawn) + 1
            }
            None => width.saturating_sub(FIELD_INSET + text_width + 1),
        };
        spans.push(Span::raw(" ".repeat(pad)));
        spans.push(Span::styled("│", border));
        drawn.push(Line::from(spans));
    }
    drawn.extend(under);
    drawn.push(field_edge('╰', '╯', width, border));
    frame.render_widget(Paragraph::new(drawn), area);
    if let Some(row) = on {
        list::select(frame.buffer_mut(), main, row..row + 1, palette);
    }

    if !cursor {
        return;
    }
    if !choice {
        let y = main.y + 1 + (body_start + answer.cursor_row.saturating_sub(first_answer)) as u16;
        let x = area.x + FIELD_INSET as u16 + cursor_col as u16;
        frame.set_cursor_position((
            x.min(area.right().saturating_sub(2)),
            y.min(area.bottom().saturating_sub(2)),
        ));
    } else if context_focus
        && show_context
        && let Some(context) = &context_input
    {
        let input_at = context.cursor_row.saturating_sub(first_context);
        let row = body_start + context_start + input_at;
        let y = main.y + 1 + row as u16;
        let x = area.x + FIELD_INSET as u16 + context.cursor_col as u16;
        frame.set_cursor_position((
            x.min(area.right().saturating_sub(2)),
            y.min(area.bottom().saturating_sub(2)),
        ));
    }
}

fn draw_prompt(frame: &mut Frame<'_>, area: Rect, view: &View<'_>, rows: usize, cursor: bool) {
    let width = area.width as usize;
    let arrow = send(view);
    let worded = arrow.word.is_some();
    // The control shares the field's last row, and its cells are not the line's
    // on any row: the text is wrapped at what the control leaves, sized by it,
    // and the caret is placed in the room that is left. Reserving it only where
    // the control is drawn clipped the end of a line that was still submitted,
    // and put the caret under the control.
    let tailed = field_tail(worded);
    let room = field_room(width, worded);
    let lines = prompt_lines(view.prompt, room);
    let offsets = prompt_offsets(view.prompt, room);
    let (row, column) = prompt_cursor(view.prompt, view.cursor, room);
    // The field scrolls rather than growing past what the layout lent it, so the
    // newest line stays the one the caret is on.
    let first = row.saturating_sub(rows.saturating_sub(1));
    let border = view.palette.style(match view.open {
        _ if view.shell => Role::Shell,
        Some(open) => waiting_role(open),
        None => Role::Dim,
    });

    let marks: Vec<_> = (view.marks.iter())
        .map(|(range, role)| (range.clone(), view.palette.style(*role)))
        .collect();
    let chrome = crate::markdown::Chrome::new(view.palette);
    let marks = crate::written::beneath(&marks, &view.written, &chrome);
    let marks = crate::proof::under(marks, &view.doubts);

    let mut drawn: Vec<Line<'static>> = Vec::with_capacity(rows + 2);
    // The open list sits on the field's top edge: the rounded corners become the
    // seam the two boxes meet on, so they read as one object rather than two.
    drawn.push(match view.open {
        _ if view.menu.is_some() => crate::menu::seam(width, view.palette),
        Some(open) => list::titled_edge('╭', '╮', width, &open_title(open), border),
        None if view.files > 0 => {
            let title = format!("Message with {}", counted_files(view.files));
            list::titled_edge('╭', '╮', width, &title, border)
        }
        None => field_edge('╭', '╮', width, border),
    });
    if let Some((sign, role)) = view.dictation {
        drawn[0] = signed(&drawn[0], sign, view.palette.style(role), border);
    }
    let hangs = |index: usize| {
        let at = offsets.get(first + index).copied();
        at.is_some_and(|at| hangs(view.prompt, at))
    };
    for index in 0..rows {
        let last = index + 1 == rows;
        let mut tail: Vec<Span<'static>> = Vec::with_capacity(3);
        if last {
            // The control keeps the end of the field's last row, so the way out
            // of the field is in the same place whatever the line says.
            if let Some(word) = arrow.word {
                tail.push(Span::styled(
                    format!("{word} "),
                    view.palette.style(Role::Dim),
                ));
            }
            let sign = match view.lights.1 {
                PromptLights::None => "→",
                _ => "❯",
            };
            tail.push(Span::styled(sign, arrow.style));
            tail.push(Span::raw(" "));
        }
        let inside = inside_box(area);
        let row_text = lines
            .get(first + index)
            .map(String::as_str)
            .unwrap_or_default();
        // The space a row was broken at is not the start of the next one.
        let led = usize::from(hangs(index));
        let row_text = &row_text[led..];
        let (text, cut) = prompt_clamp(row_text, room);
        // Only the row the control is on gives up its cells to it: every other row
        // runs to the right edge, and a row that stopped short of it put the field's
        // border two cells inside itself.
        let taken = if last { tailed } else { 0 };
        let drawn_cells = cells(text) + usize::from(cut);
        let pad = width.saturating_sub(FIELD_INSET + drawn_cells + taken + 1);
        let mut spans = vec![Span::styled("│", border), Span::raw(" ")];
        if let Some(at) = offsets.get(first + index) {
            // The send control is not the text.
            let written = Rect {
                x: inside.x + FIELD_INSET as u16,
                width: inside
                    .width
                    .saturating_sub((FIELD_INSET + 1 + taken) as u16),
                ..inside
            };
            view.press(written, index, Press::Text(at + led, text.len()));
        }
        match offsets.get(first + index).map(|at| at + led) {
            _ if view.prompt.is_empty() && index == 0 => {
                let nudge = clip(view.nudge, pad.saturating_sub(1));
                spans.push(Span::styled(nudge.clone(), view.palette.style(Role::Faint)));
                spans.push(Span::raw(" ".repeat(pad.saturating_sub(cells(&nudge)))));
                spans.extend(tail);
                spans.push(Span::styled("│", border));
                drawn.push(Line::from(spans));
                continue;
            }
            Some(at) => {
                spans.extend(marked_each(text, at, &marks));
                if cut {
                    let style = style_at(at + text.len(), &marks).unwrap_or_default();
                    spans.push(Span::styled("…", style));
                }
            }
            None => spans.push(Span::raw(text.to_owned())),
        }
        spans.push(Span::raw(" ".repeat(pad)));
        if last {
            spans.extend(tail);
        }
        spans.push(Span::styled("│", border));
        drawn.push(Line::from(spans));
    }
    drawn.push(field_edge('╰', '╯', width, border));
    spread(&mut drawn);
    frame.render_widget(Paragraph::new(drawn), area);
    // A border that says something, such as that the line goes to the shell, keeps its color.
    let (lights, kind) = view.lights;
    if kind != PromptLights::None
        && !view.shell
        && view.open.is_none()
        && let Some(page) = view.palette.ground()
    {
        lights.paint(frame.buffer_mut(), area, border, page, kind);
    }

    // The prompt takes keys whatever the session is doing — a line typed over a
    // running turn joins the queue — so the cursor sits in it the whole time,
    // inside the frame and clear of the control that shares its last row. While a
    // command's box is up the keys are the box's, and a caret in a field that is
    // not taking them would say otherwise.
    if !cursor {
        return;
    }
    let column = column.saturating_sub(usize::from(hangs(row.saturating_sub(first))));
    let x = area.x + FIELD_INSET as u16 + column as u16;
    let y = area.y + 1 + (row.saturating_sub(first)) as u16;
    frame.set_cursor_position((
        x.min(area.right().saturating_sub(4)),
        y.min(area.bottom().saturating_sub(2)),
    ));
}

/// `edge`, a top edge, with `sign` at its right end.
fn signed(edge: &Line<'static>, sign: &str, style: Style, border: Style) -> Line<'static> {
    let width = edge.width();
    if width < cells(sign) + 6 {
        return edge.clone();
    }
    let mut spans = cut_to(edge, width - cells(sign) - 4);
    spans.extend([
        Span::raw(" "),
        Span::styled(sign.to_owned(), style),
        Span::raw(" "),
        Span::styled("─╮", border),
    ]);
    Line::from(spans)
}

/// The first `room` cells of `line`, with nothing said of the rest.
fn cut_to(line: &Line<'static>, room: usize) -> Piece {
    let mut left = room;
    let mut kept = Vec::new();
    for span in &line.spans {
        let (text, _) = prompt_clamp(&span.content, left);
        left -= cells(text);
        kept.push(Span::styled(text.to_owned(), span.style));
        if left == 0 {
            break;
        }
    }
    kept
}

/// Whether the row of `prompt` that starts at byte `at` goes on with a line that was broken
/// at a space, and so starts with that space.
fn hangs(prompt: &str, at: usize) -> bool {
    at > 0 && !prompt[..at].ends_with('\n') && prompt[at..].starts_with(' ')
}

/// The tone of a message that waits, in the dock and in the field.
fn waiting_role(open: Open) -> Role {
    match open.unsent {
        true => Role::Warn,
        false => Role::Queued,
    }
}

/// What the field holds while a message that waits is open in it. Its files are not part of
/// the text, so they are counted here.
fn open_title(open: Open) -> String {
    let what = match open.unsent {
        true => "Editing unsent message",
        false => "Editing queued message",
    };
    match open.files {
        0 => what.to_owned(),
        files => format!("{what} with {}", counted_files(files)),
    }
}

fn counted_files(files: usize) -> String {
    match files {
        1 => "1 file".to_owned(),
        files => format!("{files} files"),
    }
}

/// What the send control would do with the line as it stands.
struct Arrow {
    style: Style,
    /// The word before the arrow, six cells with its space, when a turn is
    /// running and there is a line to send.
    word: Option<&'static str>,
}

/// The control reports the future it is offering: dim on an empty field, blue
/// when `Enter` starts a turn, and while one is running what the line will do —
/// `Steer` in blue when it joins that turn, `Queue` in orange when it has to wait
/// behind it. A terminal that reports a held modifier gets the word, and it follows
/// the key: with Ctrl or Option down the line does the other thing. A terminal that
/// cannot gets the arrow in `Enter`'s tone and no word, because a word it could not
/// change when the alternate key is pressed would be a claim about only one of the
/// two keys.
///
/// Over a message that is open both keys do the same, so the word is there on every
/// terminal: `Queue` puts it back behind the turn that runs, and `Drop` is what is left to
/// do with one that was emptied.
fn send(view: &View<'_>) -> Arrow {
    let does = |role, word| Arrow {
        style: view.palette.style(role),
        word: Some(word),
    };
    match view.open {
        Some(open) if open.emptied => return does(Role::Warn, "Drop"),
        Some(_) if view.status.busy() => return does(Role::Queued, "Queue"),
        _ => {}
    }
    if view.prompt.is_empty() && view.files == 0 {
        return Arrow {
            style: view.palette.style(Role::Dim),
            word: None,
        };
    }
    if view.shell {
        return Arrow {
            style: view.palette.style(Role::Shell),
            word: None,
        };
    }
    if !view.status.busy() {
        // Beside the lights a new turn has their color, so that blue is left to steering.
        let starts = match view.lights.1 {
            PromptLights::None => Role::Steer,
            _ => Role::Accent,
        };
        return Arrow {
            style: view.palette.style(starts),
            word: None,
        };
    }
    let mode = match view.alternate_held {
        true => view.submit_while_running.inverse(),
        false => view.submit_while_running,
    };
    let (style, word) = match mode {
        SubmitWhileRunning::Steer => (view.palette.style(Role::Steer), "Steer"),
        SubmitWhileRunning::Queue => (view.palette.style(Role::Queued), "Queue"),
        _ => (view.palette.style(Role::Steer), "Submit"),
    };
    Arrow {
        style,
        word: view.enhanced_keys.then_some(word),
    }
}

/// The top or bottom of the field: rounded corners and a rule between them.
fn field_edge(left: char, right: char, width: usize, style: Style) -> Line<'static> {
    let rule = width.saturating_sub(2);
    Line::from(Span::styled(
        format!("{left}{}{right}", "─".repeat(rule)),
        style,
    ))
}

/// The settled thought line: how long the model thought. While the timers are hidden the
/// duration goes.
fn thought_line(wait: Duration, hide_timers: bool) -> String {
    match hide_timers {
        true => "Thought".to_owned(),
        false => format!("Thought for {}", elapsed(wait.as_millis() as u64)),
    }
}

/// The row a turn ends on: how, how long it took, what it cost, what it changed, and which
/// models a router chose for it.
fn turn_line(ended: &TurnEnd, width: usize, ink: Ink) -> Line<'static> {
    let (mark, tone, did) = match ended.reason {
        TurnReason::Completed => ('✓', ink.mark, "Completed in"),
        TurnReason::Interrupted | TurnReason::Stopped => ('■', ink.dim, "Stopped after"),
        _ => ('✗', ink.alert, "Failed after"),
    };
    let mut spans = lead(mark, tone);
    let said = match ended.took {
        Some(took) => format!("{did} {}", in_seconds(took)),
        None => did.split(' ').next().unwrap_or(did).to_owned(),
    };
    spans.push(Span::styled(said, ink.dim));
    let mut apart = |piece: Vec<Span<'static>>| {
        spans.push(Span::raw("   "));
        spans.extend(piece);
    };
    if let Some(cost) = ended.cost {
        let cost = crate::readout::dollars(cost);
        apart(vec![Span::styled(cost, ink.dim)]);
    }
    if let Some(lines) = ended.lines {
        apart(vec![
            Span::styled(format!("+{}", lines.added), ink.mark),
            Span::raw(" "),
            Span::styled(format!("\u{2212}{}", lines.removed), ink.alert),
        ]);
    }
    // Last, because it is the longest and the row is cut at its end.
    if let Some(routed) = &ended.routed {
        apart(vec![Span::styled(routed.said.clone(), ink.dim)]);
    }
    Line::from(cut_spans(spans, width))
}

/// How long something took, in whole seconds and at least one: `3s`, `1m 12s`, `2h 05m`.
fn in_seconds(took: Duration) -> String {
    let seconds = (took.as_millis() as u64).div_ceil(1_000).max(1);
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3_600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3_600, seconds % 3_600 / 60),
    }
}

/// A token count as it reads at a glance: `820`, `1.2k`, `34.5k`.
pub(crate) fn count(tokens: u64) -> String {
    if tokens < 1_000 {
        return tokens.to_string();
    }
    let thousands = tokens as f64 / 1_000.0;
    if thousands < 100.0 {
        format!("{thousands:.1}k")
    } else {
        format!("{:.0}k", thousands)
    }
}

/// How long a command ran, in the unit a person would say it in.
fn elapsed(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1_000.0)
    } else {
        format!("{}m {:02}s", ms / 60_000, ms % 60_000 / 1_000)
    }
}

/// `text` in at most `room` cells, ended with an ellipsis when it does not fit.
///
/// Counted the way the terminal counts, so the result is never wider than the room it
/// was given and never splits a symbol in half.
pub(crate) fn clip(text: &str, room: usize) -> String {
    if cells(text) <= room {
        return text.to_owned();
    }
    if room == 0 {
        return String::new();
    }
    // The ellipsis is a cell of its own, so the text keeps `room - 1`.
    let mut out = String::new();
    let mut used = 0;
    for (character, width) in crate::cells::steps(text) {
        if used + width > room - 1 {
            break;
        }
        used += width;
        out.push(character);
    }
    out.push('…');
    out
}

/// One row of a turn: the mark when `mark` carries one, then the text, filled to
/// the edge so the band is a block rather than a highlighted paragraph.
fn turned(
    mark: Option<&str>,
    words: Vec<Span<'static>>,
    width: usize,
    ink: Ink,
    mark_style: Style,
) -> Line<'static> {
    // One cell before the mark, so a turn does not sit against the terminal's own
    // edge. Every row of a turn keeps that cell, whether or not it carries a mark,
    // so a wrapped line stays in the column its first row started in.
    let drawn: usize = words.iter().map(|span| cells(&span.content)).sum();
    let mut spans = Vec::with_capacity(words.len() + 4);
    spans.push(Span::raw(" "));
    match mark {
        Some(mark) => spans.push(Span::styled(mark.to_owned(), mark_style)),
        None => spans.push(Span::raw(" ")),
    }
    spans.push(Span::raw(" ".repeat(gutter() - 2)));
    spans.extend(words);
    spans.push(Span::raw(
        " ".repeat(width.saturating_sub(gutter() + drawn)),
    ));
    Line::from(spans).style(ink.band)
}

/// One file a turn carried: its kind, then its name, in the metadata tone and in
/// the body's column.
///
/// The row is clipped, never wrapped: a name is metadata, so a long one gives up
/// its end rather than taking a second row. Names come out of a log and can hold
/// anything, so the row is drawn from what [`plain`] leaves of them; a name with
/// nothing printable in it is as good as none.
fn attached(attachment: &Attachment, width: usize, ink: Ink) -> Line<'static> {
    let kind = match attachment.kind {
        AttachmentKind::Image => "Image",
        AttachmentKind::Pdf => "PDF",
        AttachmentKind::Audio => "Audio",
        AttachmentKind::Document => "Document",
    };
    let name = attachment.name.as_deref().map(plain).unwrap_or_default();
    let row = match name.is_empty() {
        true => kind.to_owned(),
        false => format!("{kind} · {name}"),
    };
    Line::from(vec![
        Span::raw(" ".repeat(gutter())),
        Span::styled(clip(&row, width.saturating_sub(gutter())), ink.dim),
    ])
}

/// The cells between two pictures that stand side by side.
const BETWEEN_PICTURES: usize = 2;

/// The fewest cells that a picture gets beside another. With less they stand one under the
/// other.
const BESIDE_PICTURE: usize = 28;

/// The pictures that the model showed: side by side in a terminal that draws them, each
/// under its name and what it shows. Everywhere else a row names each, and a click opens it.
fn shown_lines(
    out: &mut Vec<Line<'static>>,
    shown: &[crate::app::ShownPicture],
    width: usize,
    ink: Ink,
) {
    const LEAD: &str = "Image · ";
    let room = width.saturating_sub(gutter());
    let name = |place: usize, room: usize| {
        let it = &shown[place];
        let named = clip(&plain(&it.name), room.saturating_sub(cells(LEAD)));
        let style = match it.kept {
            Some(_) => {
                let style = ink.prose.add_modifier(Modifier::UNDERLINED);
                crate::markdown::picture_tagged(style, place)
            }
            None => ink.prose,
        };
        [Span::styled(LEAD, ink.dim), Span::styled(named, style)]
    };
    let caption = |place: usize| shown[place].caption.as_deref().map(plain);
    let drawn = |place: usize, columns: usize| -> Vec<Span<'static>> {
        let (Some(path), Some(room)) = (&shown[place].kept, ink.pictures) else {
            return Vec::new();
        };
        pictures::rows(path, columns, room)
    };
    let indent = || Span::raw(" ".repeat(gutter()));

    let count = shown.len().max(1);
    let each = (room.saturating_sub(BETWEEN_PICTURES * (count - 1)) / count).min(pictures::WIDEST);
    let beside = count > 1 && each >= BESIDE_PICTURE;
    let columns = if beside { each } else { room };
    let all: Vec<_> = (0..shown.len()).map(|at| drawn(at, columns)).collect();
    if all.iter().any(Vec::is_empty) {
        // One that cannot be drawn would leave a hole, so all are named.
        let widest = shown.iter().map(|it| cells(&plain(&it.name))).max();
        for place in 0..shown.len() {
            let mut spans = vec![indent()];
            spans.extend(name(place, room));
            let used = spans.iter().map(Span::width).sum::<usize>();
            let column = gutter() + cells(LEAD) + widest.unwrap_or(0) + 2;
            // Words that have little room beside the name go under it.
            let words = caption(place).unwrap_or_default();
            if words.is_empty() {
                out.push(Line::from(spans));
                continue;
            }
            let (from, left) = match column + cells(&words).min(20) <= width {
                true => (column, width - column),
                false => (gutter(), room.max(1)),
            };
            let mut rows = wrap(&words, left).into_iter();
            if from == column {
                spans.push(Span::raw(" ".repeat(column.saturating_sub(used))));
                spans.push(Span::styled(rows.next().unwrap_or_default(), ink.dim));
            }
            out.push(Line::from(spans));
            for row in rows {
                out.push(Line::from(vec![
                    Span::raw(" ".repeat(from)),
                    Span::styled(row, ink.dim),
                ]));
            }
        }
        return;
    }
    // Each picture as a column of rows: its name, what it shows, and itself.
    let has_caption = (0..shown.len()).any(|at| caption(at).is_some());
    let column = |place: usize, rows: Vec<Span<'static>>| {
        let mut own = vec![name(place, columns).to_vec()];
        let words = caption(place);
        if words.is_some() || (beside && has_caption) {
            let words = clip(&words.unwrap_or_default(), columns);
            own.push(vec![Span::styled(words, ink.dim)]);
        }
        own.extend(rows.into_iter().map(|row| {
            let style = crate::markdown::picture_tagged(row.style, place);
            vec![row.style(style)]
        }));
        own
    };
    let all: Vec<_> = all
        .into_iter()
        .enumerate()
        .map(|(place, rows)| column(place, rows))
        .collect();
    if !beside {
        for (at, rows) in all.into_iter().enumerate() {
            if at > 0 {
                out.push(Line::default());
            }
            for row in rows {
                out.push(Line::from([vec![indent()], row].concat()));
            }
        }
        return;
    }
    for at in 0..all.iter().map(Vec::len).max().unwrap_or(0) {
        let mut spans = vec![indent()];
        for (place, rows) in all.iter().enumerate() {
            let row = rows.get(at).cloned().unwrap_or_default();
            let used: usize = row.iter().map(Span::width).sum();
            spans.extend(row);
            if place + 1 < all.len() {
                let pad = (columns + BETWEEN_PICTURES).saturating_sub(used);
                spans.push(Span::raw(" ".repeat(pad)));
            }
        }
        out.push(Line::from(spans));
    }
}

/// The head of a thought: what the model is doing, and how long it has been doing
/// it.
///
/// The head takes the thought's own mark, so the block is a block the way a turn or
/// a reply is and the aside under it is read as one thing. The words start in the
/// body's column and the row is italic, so it reads as an aside about the reply
/// rather than as its first sentence.
///
/// A window too short for anyone to have noticed it draws no row at all: a
/// `Thought for 0.0s` is noise in the place where the reply belongs.
///
/// The clock, when there is one, is against the right edge rather than beside the
/// words: it is the column every other clock on the transcript ends in, so a
/// command's own cost and a thought line up, and a number that moves does not move
/// the sentence it belongs to.
fn heading(head: &str, clock: Option<String>, width: usize, ink: Ink) -> Line<'static> {
    let style = ink.dim.add_modifier(Modifier::ITALIC);
    let mut spans = lead(THOUGHT, ink.dim);
    spans.push(Span::styled(head.to_owned(), style));
    if let Some(clock) = clock {
        let room = width.saturating_sub(gutter() + cells(head) + cells(&clock));
        if room >= 2 {
            spans.push(Span::raw(" ".repeat(room)));
            spans.push(Span::styled(clock, ink.dim));
        }
    }
    Line::from(spans)
}

/// The source a live thought lays out, kept small enough that a long thought
/// costs the same on every frame as a short one.
const THOUGHT_SOURCE: usize = 4 * 1024;

/// The tail of a streaming thought, and the markdown context it begins in.
///
/// A live thought only ever grows, so the stream remembers how much of the
/// reasoning it has already taken and appends just the new bytes. Once the source
/// window passes twice [`THOUGHT_SOURCE`] it drops a prefix back to the budget,
/// cutting at a line or block boundary where it can. Dropping a prefix can land
/// inside a fenced block, so the stream remembers the fence that was open and
/// puts its opener back in front of the window it lays out.
#[derive(Default)]
struct ThoughtStream {
    seen: usize,
    window: String,
    hidden: bool,
    /// Rendered rows dropped from the window, which the unseen count includes.
    dropped_rows: usize,
    /// The rows the bounded window last accounted for, reused while it is still.
    arrived: usize,
    /// The fence open where the window begins, when the cut landed inside one.
    opening: Option<Fence>,
    /// Where the line starts that its one row shows, and since when.
    line: Option<(usize, Instant)>,
}

/// How long one line of a thought stays before a newer one takes its place.
const LINE_HOLD: Duration = Duration::from_secs(1);

/// How long a line of a thought takes to get its color.
const LINE_FADE: Duration = Duration::from_millis(200);

#[derive(Clone)]
struct Fence {
    marker: char,
    len: usize,
    info: String,
}

impl ThoughtStream {
    /// The line of `reasoning` for a row of its own, and how long it has been there. That is
    /// the newest one, unless it `holds` one that had no time to be read yet.
    fn line<'a>(&mut self, reasoning: &'a str, holds: bool) -> (&'a str, Duration) {
        let end = reasoning.trim_end().len();
        let newest = reasoning[..end].rfind('\n').map_or(0, |at| at + 1);
        let now = Instant::now();
        let kept = self.line.filter(|&(start, since)| {
            start == newest
                || (holds
                    && start < newest
                    && reasoning.is_char_boundary(start)
                    && now.duration_since(since) < LINE_HOLD)
        });
        let (start, since) = *self.line.insert(kept.unwrap_or((newest, now)));
        let line = reasoning[start..].lines().next().unwrap_or_default();
        (line, now.duration_since(since))
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    /// Follow `reasoning` into the window, reporting whether anything moved.
    fn update(&mut self, reasoning: &str, room: usize, ink: Ink) -> bool {
        let start = self.seen.saturating_sub(self.window.len());
        let aligned = reasoning.len() >= self.seen
            && reasoning.get(start..self.seen) == Some(self.window.as_str());
        let mut moved = !aligned;
        if !aligned {
            self.reset();
        }
        if reasoning.len() > self.seen {
            self.window.push_str(&reasoning[self.seen..]);
            self.seen = reasoning.len();
            moved = true;
        }
        if self.window.len() > THOUGHT_SOURCE * 2 && self.trim(room, ink) {
            moved = true;
        }
        moved
    }

    /// Drop a prefix back to the budget, keeping the context the tail needs.
    ///
    /// Returns whether the window was cut. Rows lost are measured, not counted
    /// as source lines, so a wrapped or partially folded tail still accounts
    /// for every row that arrived.
    fn trim(&mut self, room: usize, ink: Ink) -> bool {
        let cut = self.cut_at(self.window.len().saturating_sub(THOUGHT_SOURCE));
        if cut == 0 || cut >= self.window.len() {
            return false;
        }
        let style = ink.dim.add_modifier(Modifier::ITALIC);
        let before = {
            let source = self.source();
            thought_layout(&source, room, ink, style).len()
        };
        let mut opening = self.opening.clone();
        for line in self.window[..cut].split_inclusive('\n') {
            advance_fence(&mut opening, line);
        }
        self.opening = opening;
        self.window.drain(..cut);
        self.hidden = true;
        let after = {
            let source = self.source();
            thought_layout(&source, room, ink, style).len()
        };
        self.dropped_rows += before.saturating_sub(after);
        true
    }

    /// Where a cut near `target` can start, preferring a block a reader can read
    /// the tail as a continuation of.
    fn cut_at(&self, target: usize) -> usize {
        let len = self.window.len();
        let mut at = target.min(len);
        while at < len && !self.window.is_char_boundary(at) {
            at += 1;
        }
        let horizon = at.saturating_add(THOUGHT_SOURCE).min(len);
        let mut start = 0;
        let mut line = None;
        let mut context = None;
        for text in self.window.split_inclusive('\n') {
            if start >= at {
                if line.is_none() && text.ends_with('\n') {
                    line = Some(start);
                }
                if context.is_none() && start <= horizon && starts_a_block(text) {
                    context = Some(start);
                }
            }
            start += text.len();
            if start > horizon {
                break;
            }
        }
        context
            .or(line)
            .filter(|cut| *cut > 0 && *cut < len)
            .unwrap_or(at)
    }

    /// The window to lay out, with the opener of a fence it begins inside.
    fn source(&self) -> std::borrow::Cow<'_, str> {
        let Some(fence) = &self.opening else {
            return std::borrow::Cow::Borrowed(&self.window);
        };
        let mut out = String::new();
        for _ in 0..fence.len {
            out.push(fence.marker);
        }
        out.push_str(&fence.info);
        out.push('\n');
        out.push_str(&self.window);
        std::borrow::Cow::Owned(out)
    }
}

/// Whether a line begins a markdown block the tail can safely begin at.
fn starts_a_block(line: &str) -> bool {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return false;
    }
    let text = trimmed
        .trim_end_matches('\n')
        .trim_end_matches('\r')
        .trim_end();
    if text.is_empty()
        || text.starts_with("# ")
        || text.starts_with('>')
        || text.starts_with("- ")
        || text.starts_with("* ")
        || text.starts_with("+ ")
        || text.starts_with("```")
        || text.starts_with("~~~")
    {
        return true;
    }
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && text[digits..].starts_with(". ")
}

/// Follow a fenced code block's state across one source line.
fn advance_fence(state: &mut Option<Fence>, line: &str) {
    let line = line.trim_end_matches('\n').trim_end_matches('\r');
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return;
    }
    let Some(marker @ ('`' | '~')) = trimmed.chars().next() else {
        return;
    };
    let run = trimmed.chars().take_while(|ch| *ch == marker).count();
    if let Some(fence) = state.as_ref() {
        if fence.marker == marker && run >= fence.len && trimmed[run..].trim().is_empty() {
            *state = None;
        }
        return;
    }
    if run < 3 {
        return;
    }
    let info = trimmed[run..].trim();
    if marker == '`' && info.contains('`') {
        return;
    }
    *state = Some(Fence {
        marker,
        len: run,
        info: info.to_owned(),
    });
}

/// The reasoning a running turn has streamed, as the rows it takes.
///
/// Dim and italic, in the column every block's words start in: a thought is the
/// model's own aside, and it is drawn as one rather than as the reply it is the
/// preamble to. The markdown is laid out with the same structure as a reply but
/// in the thought's own tone, without the reply's role colours or syntax
/// highlighting. The newest rows are kept, because that is the end that is moving.
fn thought_rows(
    reasoning: &str,
    width: usize,
    ink: Ink,
    limit: Option<usize>,
) -> (Vec<Line<'static>>, usize) {
    thought_rows_stream(reasoning, width, ink, limit, &mut ThoughtStream::default())
}

/// Lay out a thought source in its column, without trailing blank rows.
fn thought_layout(source: &str, room: usize, ink: Ink, style: Style) -> Vec<Line<'static>> {
    let mut rows =
        crate::markdown::render_styled(source, room, ink.chrome.monochrome(), style, gutter());
    while rows
        .last()
        .is_some_and(|row| row.spans.iter().all(|span| span.content.trim().is_empty()))
    {
        rows.pop();
    }
    rows
}

/// The same rows, keeping a live thought's bounded source in `stream`.
fn thought_rows_stream(
    reasoning: &str,
    width: usize,
    ink: Ink,
    limit: Option<usize>,
    stream: &mut ThoughtStream,
) -> (Vec<Line<'static>>, usize) {
    let room = width.saturating_sub(gutter()).max(1);
    let style = ink.dim.add_modifier(Modifier::ITALIC);
    let bounded = limit.is_some();
    if bounded {
        stream.update(reasoning, room, ink);
    }
    let source = if bounded {
        stream.source()
    } else {
        std::borrow::Cow::Borrowed(reasoning)
    };
    let mut rows = thought_layout(&source, room, ink, style);
    let cap = limit.unwrap_or(rows.len());
    let hidden = rows.len() > cap || (bounded && stream.hidden);
    // The omission row is part of the live cap, so the block never takes more
    // than the cap's rows from the transcript.
    let keep = if hidden { cap.saturating_sub(1) } else { cap };
    let cut = rows.len().saturating_sub(keep);
    let mut out = Vec::with_capacity(rows.len() - cut + usize::from(hidden));
    if hidden {
        // The rows above are not on the screen, and a thought that starts mid
        // sentence without saying so reads as the model losing its place.
        out.push(Line::from(vec![
            Span::raw(" ".repeat(gutter())),
            Span::styled("…", style),
        ]));
    }
    let arrived = if bounded {
        stream.dropped_rows.saturating_add(rows.len())
    } else {
        rows.len()
    };
    if bounded {
        stream.arrived = arrived;
    }
    for row in rows.drain(cut..) {
        let mut spans = Vec::with_capacity(row.spans.len() + 1);
        spans.push(Span::raw(" ".repeat(gutter())));
        spans.extend(row.spans);
        out.push(Line::from(spans));
    }
    (out, arrived)
}

/// How many rows a folded thought accounts for, kept proportional to its
/// bounded window rather than its whole source.
fn thought_arrival_stream(
    reasoning: &str,
    width: usize,
    ink: Ink,
    stream: &mut ThoughtStream,
) -> usize {
    let room = width.saturating_sub(gutter()).max(1);
    if !stream.update(reasoning, room, ink) {
        return stream.arrived;
    }
    let style = ink.dim.add_modifier(Modifier::ITALIC);
    let source = stream.source();
    let rows = thought_layout(&source, room, ink, style).len();
    stream.arrived = stream.dropped_rows.saturating_add(rows);
    stream.arrived
}

/// A reply's row with the turn's mark in front of it.
///
/// The mark sits in the column the user's `◆` sits in, on the reply's first row, so
/// a turn is one object down one column instead of a mark with a body somewhere
/// under it. While the turn runs the mark turns, and the motion is the only thing on
/// the surface that says it has not stopped; when it ends the mark settles into a
/// dot and stops asking to be looked at.
fn marked_row(mark: &str, style: Style, line: Line<'static>) -> Line<'static> {
    let mut spans = lead(mark, style);
    spans.extend(line.spans);
    Line::from(spans).style(line.style)
}

/// The cells every block starts with: the mark's column, the mark, and the cell
/// between the mark and the block's words.
///
/// One helper so a block cannot land its mark in a column of its own: a turn, a
/// reply, a command and a note all begin here, and everything that draws a mark
/// derives its inset from `MARK` rather than from a literal.
fn lead(mark: impl Into<String>, style: Style) -> Vec<Span<'static>> {
    let mark = mark.into();
    let wide = cells(&mark);
    // Three dots reach the edge, and everything else stands under the middle one.
    let before = usize::from(wide == 1);
    vec![
        Span::raw(" ".repeat(before)),
        Span::styled(mark, style),
        Span::raw(" ".repeat(gutter().saturating_sub(before + wide))),
    ]
}

/// One block and the rows that separate it from the blocks around it.
///
/// This is the single place the transcript's vertical rhythm is decided: one blank
/// row between any two blocks, the same for a turn as for a reply or a command. A
/// block owns the rows above itself, so two neighbours cannot both add a gap and
/// leave two; and no block draws a gap of its own, so the rhythm cannot drift
/// block by block. A turn's band is its words, which is why a band is followed by
/// the same single row as anything else. Successive command blocks at the
/// `description` level are the one exception: with the command hidden, they are
/// a list of labels and sit against one another with no blank row between them.
///
/// Returns the block's arrival count — its own rows before any gap — or zero if
/// it drew nothing, so the caller can find the block before the next one
/// without an empty reply resetting the rhythm.
fn spaced(
    out: &mut Vec<Line<'static>>,
    block: &Block,
    after_tool: bool,
    showing: Showing,
    stream: &mut ThoughtStream,
    cache: &mut MarkdownCache,
) -> (usize, usize) {
    // The block is drawn where it is going to be kept, so the gap can be decided
    // from what it actually drew. A block with no rows of its own is not a block:
    // a gap above nothing would be a second blank row where its neighbours only
    // asked for one.
    let mut lines = Vec::new();
    let content = block_lines_stream(&mut lines, block, showing, stream, cache);
    if lines.is_empty() {
        return (0, 0);
    }
    let adjacent =
        showing.commands == CommandLevel::Description && listed_command(block) && after_tool;
    let gap = if adjacent { 0 } else { BLOCK_GAP };
    // The first block of a transcript draws its row too: the transcript is
    // bottom-anchored, so that row scrolls away rather than leaving the opening
    // block against the title row.
    let start = out.len();
    for _ in 0..gap {
        out.push(Line::default());
    }
    out.extend(lines);
    (content, start)
}

/// Whether `block` is a command the model ran, which at the `description` level
/// sits against the one before it. A person's command keeps its own room, as
/// their turns do, so two of their bands never run together.
fn listed_command(block: &Block) -> bool {
    matches!(block, Block::Tool(tool) if !tool.person)
}

/// The rows a block starts with that say nothing: the gap `spaced` puts above it.
///
/// A block drawn into a transcript begins with [`BLOCK_GAP`] blank rows, and one more after
/// the end of a turn, so a
/// window can hold the gap and none of the block it was drawn for.
fn gap(block: &[Line<'static>]) -> usize {
    block
        .iter()
        .take(BLOCK_GAP + 1)
        .take_while(|line| line.spans.is_empty())
        .count()
}

/// One block's lines, appended to `out`, and how many rows have arrived in it.
///
/// The count is not always the rows `out` gained: a folded thought, a clipped
/// command, and a capped output all stop growing on screen before they stop
/// arriving. It is the same measure for a given block and width, so a later
/// frame can tell that something arrived below a frozen view.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn block_lines(
    out: &mut Vec<Line<'static>>,
    block: &Block,
    width: usize,
    ink: Ink,
    commands: CommandLevel,
    live: usize,
    expanded: bool,
) -> usize {
    let showing = Showing {
        width,
        ink,
        commands,
        live,
        expanded,
        suppress_thought: false,
        hide_timers: false,
        thinking: ThinkingVerbosity::Block,
    };
    block_lines_stream(
        out,
        block,
        showing,
        &mut ThoughtStream::default(),
        &mut MarkdownCache::default(),
    )
}

/// One block's lines, keeping the streaming thought's bounded tail in `stream`.
/// How a block is drawn: what the frame and the settings say of it.
#[derive(Clone, Copy)]
struct Showing {
    width: usize,
    ink: Ink,
    commands: CommandLevel,
    /// The rows a running command or thought may take.
    live: usize,
    expanded: bool,
    suppress_thought: bool,
    hide_timers: bool,
    thinking: ThinkingVerbosity,
}

/// The rows of a block, ready to draw.
fn block_lines_stream(
    out: &mut Vec<Line<'static>>,
    block: &Block,
    showing: Showing,
    stream: &mut ThoughtStream,
    cache: &mut MarkdownCache,
) -> usize {
    let before = out.len();
    let arrived = block_rows(out, block, showing, stream, cache);
    spread(&mut out[before..]);
    arrived
}

/// Write the tabs of `lines` as the spaces they were measured as, since the renderer
/// draws a tab as nothing.
fn spread(lines: &mut [Line<'_>]) {
    for line in lines {
        for span in &mut line.spans {
            if span.content.contains('\t') {
                span.content = span.content.replace('\t', crate::cells::TAB).into();
            }
        }
    }
}

fn block_rows(
    out: &mut Vec<Line<'static>>,
    block: &Block,
    showing: Showing,
    stream: &mut ThoughtStream,
    cache: &mut MarkdownCache,
) -> usize {
    let Showing {
        width,
        ink,
        commands,
        live,
        expanded,
        suppress_thought,
        hide_timers,
        thinking: thinking_as,
    } = showing;
    let before = out.len();
    match block {
        Block::User {
            text,
            ran,
            files,
            attachments,
            marks,
            agents,
        } => {
            // A line has one or the other: a command names no agent and no session.
            let mut marks: Vec<_> = match agents.is_empty() {
                true => marks
                    .iter()
                    .map(|(at, role)| (at.clone(), ink.typed(*role)))
                    .collect(),
                false => agents
                    .iter()
                    .map(|at| {
                        let named = &text[at.clone()];
                        let style = match named.starts_with('&') {
                            true => ink.session,
                            false => ink.agent(named.trim_start_matches('@')),
                        };
                        (at.clone(), style)
                    })
                    .collect(),
            };
            marks.extend(numbers_of(text, files, ink));
            let marks = sent_marks(text, marks, ink);
            user_lines(out, (text, *ran, &marks), files, attachments, width, ink);
        }
        Block::Reply {
            text,
            reasoning,
            running,
            thought,
            thinking,
        } => {
            let reply = ReplyParts {
                text,
                reasoning,
                running: *running,
                thought: *thought,
                active: *thinking,
            };
            let look = ReplyLook {
                width,
                ink,
                live,
                expanded,
                suppress_thought,
                hide_timers,
                thinking: thinking_as,
            };
            return reply_lines(out, reply, look, stream, cache);
        }
        Block::Answer { name, answer } => {
            let lead = "Your answer to ";
            let text = format!("{lead}{name}\n{answer}");
            let marks = [(0..lead.len(), ink.dim)];
            user_lines(out, (&text, true, &marks), &[], &[], width, ink);
        }
        Block::Pictures(shown) => shown_lines(out, shown, width, ink),
        Block::Output(text) => output_lines(out, text, width, ink, cache),
        Block::Turn(ended) => out.push(turn_line(ended, width, ink)),
        Block::Note { kind, text } => note_lines(out, *kind, text, width, ink),
        Block::Workflow(news) => workflow_lines(out, news, width, ink),
        Block::Models(note) => note_lines(out, NoteKind::Feedback, &note.said, width, ink),
        Block::Warning { message, hint } => warning_lines(out, message, hint, width, ink),
        Block::Failure { problem, hint } => failure_lines(out, problem, hint, width, ink),
        Block::Tool(tool) => {
            // A command that loaded a skill is one line saying which, whatever the
            // command level: what it printed is the skill's text, which the model
            // needs and the reader does not. A failed one is drawn as the command
            // it is, and `Ctrl+O` opens any of them back into one.
            if !tool.expanded
                && let (Some(name), true) = (
                    tool.skill_load(),
                    matches!(
                        tool.state,
                        ToolState::Ok | ToolState::Job | ToolState::Running
                    ),
                )
            {
                let said = match tool.state {
                    ToolState::Running => "Loading",
                    _ => "Loaded",
                };
                out.push(skill_row(said, name, width, ink));
                return out.len() - before;
            }
            if !tool.expanded
                && let Some(said) = tool.memory_sentence()
            {
                out.push(quiet_row(&said, width, ink));
                return out.len() - before;
            }
            tool_lines(out, tool, width, ink, commands, live, hide_timers);
            let drawn = out.len() - before;
            return drawn.max(tool_arrived(tool, width, commands));
        }
        Block::Skill { name } => out.push(skill_row("Loaded", name, width, ink)),
        Block::Report {
            title,
            words,
            state,
            took_ms,
            program,
            is_session,
            expanded,
        } => {
            if *is_session {
                return message_lines(out, title, words, *expanded, width, ink);
            }
            let took = took_ms.filter(|_| !hide_timers);
            let title = (title.as_str(), *state, took, program.as_ref());
            return report_lines(out, title, words, *expanded, width, ink);
        }
    }
    out.len() - before
}

/// What an agent answered, as a command's block with no command in it: which agent and
/// how it ended, then its words folded the way output is. Returns how many rows it has
/// arrived in.
///
/// Nothing on it is a turn's or a reply's, and the words stay quieter than either,
/// because neither the person nor this session's model said them.
fn report_lines(
    out: &mut Vec<Line<'static>>,
    (title, state, took, program): (
        &str,
        Option<AgentState>,
        Option<u64>,
        Option<&ProgramVersion>,
    ),
    words: &str,
    expanded: bool,
    width: usize,
    ink: Ink,
) -> usize {
    let mark = match state {
        Some(AgentState::Finished) => Some(("✓", ink.mark)),
        Some(AgentState::Failed) => Some(("✗", ink.alert)),
        Some(_) => Some(("■", ink.warn)),
        None => None,
    };
    let mut status: Vec<Span<'static>> = Vec::new();
    if let Some((mark, style)) = mark {
        status.push(Span::styled(mark, style));
        status.extend(took.map(|took| Span::styled(format!(" {}", elapsed(took)), ink.dim)));
        // What it cost is between its user and whoever they have a plan with.
        let paid = program.map(|it| Span::styled(format!("  {}", it.paid_by()), ink.dim));
        status.extend(paid);
    }
    let status_width: usize = status.iter().map(Span::width).sum();
    let title = clip(title, width.saturating_sub(gutter() + status_width + 2));
    let between = width.saturating_sub(gutter() + cells(&title) + status_width);
    let mut line = lead(CALL, ink.accent);
    let name = program.map(|it| it.name.as_str());
    match name.and_then(|name| Some((name, title.strip_prefix('@')?.strip_prefix(name)?))) {
        Some((name, rest)) => {
            line.push(Span::styled(format!("@{name}"), ink.agent(name)));
            line.push(Span::styled(rest.to_owned(), ink.prose));
        }
        None => line.push(Span::styled(title, ink.prose)),
    }
    line.push(Span::raw(" ".repeat(between)));
    line.extend(status);
    out.push(Line::from(line));
    if words.is_empty() {
        return 1;
    }
    let room = width.saturating_sub(gutter()).max(1);
    let total = words.lines().count();
    // What a failed one said is what went wrong, as a failed command's output is.
    let quiet = if state == Some(AgentState::Failed) && !ink.plain {
        ink.alert.add_modifier(Modifier::DIM)
    } else {
        ink.dim
    };
    let rows = if expanded {
        thought_layout(words, room, ink, quiet)
    } else {
        let head: Vec<(char, Style)> = words
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .map(|ch| (ch, quiet))
            .collect();
        vec![Line::from(with_more(
            &head,
            room,
            total.saturating_sub(1),
            ink,
        ))]
    };
    for row in rows {
        let mut spans = vec![Span::raw(" ".repeat(gutter()))];
        spans.extend(row.spans);
        out.push(Line::from(spans).style(row.style));
    }
    1 + total
}

/// What another session of the user's wrote, after its title and folded as output is.
fn message_lines(
    out: &mut Vec<Line<'static>>,
    title: &str,
    words: &str,
    expanded: bool,
    width: usize,
    ink: Ink,
) -> usize {
    /// How many rows are shown of a folded one.
    const SHOWN: usize = 4;
    let room = width.saturating_sub(gutter()).max(1);
    let named = format!("{}:", clip(title, room.saturating_sub(1)));
    let text = format!("{named} {words}");
    let rows = prompt_lines(&text, room);
    let total = rows.len();
    let marks = [(0..named.len(), ink.session)];
    let starts = prompt_offsets(&text, room);
    for (at, (row, start)) in rows.into_iter().zip(starts).enumerate() {
        let mut spans = match at {
            0 => lead(SESSION, ink.session),
            _ => vec![Span::raw(" ".repeat(gutter()))],
        };
        if !expanded && total > SHOWN && at == SHOWN - 1 {
            let head: Vec<(char, Style)> = row.chars().map(|ch| (ch, ink.prose)).collect();
            spans.extend(with_more(&head, room, total - SHOWN, ink));
            out.push(Line::from(spans));
            break;
        }
        spans.extend(leading(&row, start, &marks, ink.prose));
        out.push(Line::from(spans));
    }
    total
}

/// The words of a turn the person typed, and what it carried.
fn user_lines(
    out: &mut Vec<Line<'static>>,
    (text, ran, marks): (&str, bool, &[(Range<usize>, Style)]),
    files: &[servo_agent_plugin_sdk::MentionedFile],
    attachments: &[Attachment],
    width: usize,
    ink: Ink,
) {
    // The band is the line's own base style, so every span that does not
    // name a background — the text, the padding, the mark — sits on it.
    // Bold on top of the fill would be two signals for one thing.
    // The band is the turn's own words and nothing else: one row per line
    // they take. The single blank row `spaced` puts above and below it is the
    // whole of the air around a turn, the same row every other block gets, so
    // a band never claims rows it did not say anything in.
    // A line that did not run takes the alert tone rather than your own
    // green: the failure under it is the turn's, so the mark it sits under
    // must not read as a turn that went through.
    let mark = match ran {
        true => ink.mark,
        false => ink.alert,
    };
    let room = width.saturating_sub(gutter()).max(1);
    let rows = prompt_lines(text, room);
    let offsets = prompt_offsets(text, room);
    for (at, (row, &offset)) in rows.iter().zip(&offsets).enumerate() {
        let words = marked_each(row, offset, marks);
        let mut line = turned((at == 0).then_some("◆"), words, width, ink, mark);
        // A line break of the person's own takes a byte between two rows.
        if let Some(next) = rows.get(at + 1)
            && offsets[at + 1] == offset + row.len()
        {
            line.push_span(crate::rows::goes_on_to(row, next));
        }
        out.push(line);
    }
    // The files sit under the words they were sent with, off the band: the
    // band is the turn's own words and nothing else, and a file is something
    // the line carried rather than something its author wrote.
    for attachment in attachments {
        out.push(attached(attachment, width, ink));
        if let (Some(path), Some(room)) = (&attachment.kept, ink.pictures) {
            for row in pictures::rows(path, width.saturating_sub(gutter()), room) {
                out.push(Line::from(vec![Span::raw(" ".repeat(gutter())), row]));
            }
        }
    }
    // The files the line named with `@` went to the model beside it as text,
    // and the reader gets a row each rather than their text, in the same
    // place and the same shape as a file the message carried.
    for file in files {
        out.push(mentioned(file, width, ink));
    }
}

/// What one reply block holds.
#[derive(Clone, Copy)]
struct ReplyParts<'a> {
    text: &'a str,
    reasoning: &'a str,
    running: bool,
    thought: Option<Duration>,
    active: bool,
}

/// How a reply is to be drawn.
#[derive(Clone, Copy)]
struct ReplyLook {
    width: usize,
    ink: Ink,
    live: usize,
    expanded: bool,
    suppress_thought: bool,
    hide_timers: bool,
    thinking: ThinkingVerbosity,
}

/// `style` with `strength` of its color, where colors can fade into the `page`.
fn fainter(style: Style, page: Option<Rgb>, strength: f32) -> Style {
    match (page, style.fg) {
        (Some(page), Some(Color::Rgb(r, g, b))) if strength < 1.0 => {
            style.fg(fade::mixed((r, g, b), page, strength))
        }
        _ => style,
    }
}

/// The row of a thought the model is having: the start of its newest line. That is how it
/// goes on, sentence by sentence, without a row that never stands still.
///
/// `shown` is that line, and how long it has been there.
fn newest_thought(shown: (&str, Duration), width: usize, ink: Ink) -> Line<'static> {
    let mut row = heading("Thinking…", None, width, ink);
    let (line, age) = shown;
    let said = Some(line.replace("**", "")).filter(|line| !line.trim().is_empty());
    let mut style = ink.dim;
    if age < LINE_FADE {
        let strength = age.as_secs_f32() / LINE_FADE.as_secs_f32();
        style = fainter(style, ink.fades, strength.max(0.12));
    }
    let room = width.saturating_sub(row.width() + 1);
    if let Some(said) = said
        && room > 1
    {
        row.spans.push(Span::styled(
            format!(" {}", one_line(said.trim(), room)),
            style,
        ));
    }
    row
}

/// A reply's thought row, thought and words; the rows that arrived in it.
fn reply_lines(
    out: &mut Vec<Line<'static>>,
    reply: ReplyParts<'_>,
    look: ReplyLook,
    stream: &mut ThoughtStream,
    cache: &mut MarkdownCache,
) -> usize {
    let ReplyParts {
        text,
        reasoning,
        running,
        thought,
        active,
    } = reply;
    let ReplyLook {
        width,
        ink,
        expanded,
        suppress_thought,
        hide_timers,
        ..
    } = look;
    let before = out.len();
    // The turn is one object down one column: the mark sits in the cell the
    // user's `◆` sits in, on the turn's first row, and the reply's body
    // hangs under it. While the turn runs the mark turns, and the motion is
    // the only thing on the surface that says it has not stopped; when it
    // ends the mark settles into a filled disc and the wait it spent is the
    // one thing the row has to report.
    //
    // A reply with no words draws no row at all. The mark exists to precede
    // something, and a lone ring on a blank row reads as a reply that failed
    // to draw rather than as a reply that has none. A turn that only ran
    // commands keeps its command blocks; its gutter stays empty until the
    // model says something there.
    let speaks = !text.trim().is_empty();
    // The thought the model is having, while it is having it. It lives for
    // the length of the turn and folds away when the turn ends: what the
    // turn did is the reply, and the reasoning behind it is the working
    // that a reader watching an apparently idle surface needs and a reader
    // of a finished turn does not. That is the slot the row above was
    // always shaped for, and it was empty because nothing filled it.
    //
    // It is what is happening only while the model is thinking: the moment
    // it answers, the window closes, and a live clock over a finished
    // thought says the model is still working on the thing it has already
    // moved past. It went the other way once too — a `Thought for` over a
    // thought still being written, in a turn that had already said something
    // and was thinking again — so the block carries the flag rather than the
    // draw reading it out of how much reasoning there is: the two states are
    // exclusive, live while the window is open, the measurement once closed.
    let thinking = running && active;
    // One aside for the turn's thinking, never two. While a thought streams
    // the row says what is happening and how long it has been happening
    // for; once it stops, the row reports how long it took.
    let one_line = look.thinking == ThinkingVerbosity::Line && thinking && !expanded;
    let aside = match thinking {
        true if one_line => Some(newest_thought(
            stream.line(reasoning, ink.holds),
            width,
            ink,
        )),
        true => Some(heading(
            "Thinking…",
            (!hide_timers).then(|| elapsed(thought.unwrap_or_default().as_millis() as u64)),
            width,
            ink,
        )),
        false if suppress_thought && !expanded => None,
        false => thought.filter(|wait| *wait >= THOUGHT_FLOOR).map(|wait| {
            let label = thought_line(wait, hide_timers);
            heading(&label, None, width, ink)
        }),
    };
    if let Some(row) = &aside {
        out.push(row.clone());
    }
    let shows_thought =
        !one_line && !reasoning.trim().is_empty() && (expanded || (running && active));
    let (thought_height, drawn_thought_height) =
        thought_body(out, reasoning, shows_thought, look, stream);
    if (aside.is_some() || shows_thought) && speaks {
        // One blank row, so the aside about the turn does not run into the
        // first thing the turn said. The aside and the reply under it are
        // one block, so there is nothing to separate it from when the reply
        // said nothing.
        out.push(Line::default());
    }
    if !speaks {
        let drawn = out.len() - before;
        return drawn + thought_height.saturating_sub(drawn_thought_height);
    }
    let (mark, style) = match running {
        true => (spinner(), ink.dim),
        false => (FINISHED, ink.accent),
    };
    // What works is quiet, and the disc it settles into takes the accent of `$` and
    // the branch glyph, so the three are the surface's own chrome.
    let mut body = cache
        .render(
            text,
            width.saturating_sub(gutter()).max(1),
            ink.chrome,
            Style::new(),
            gutter(),
        )
        .iter();
    match body.next() {
        Some(line) => out.push(marked_row(mark, style, line.clone())),
        // Words that rendered to nothing still came from the model, so the
        // mark is on the row they landed on.
        None => out.push(marked_row(mark, style, Line::default())),
    }
    for line in body {
        let mut spans = vec![Span::raw(" ".repeat(gutter()))];
        spans.extend(line.spans.iter().cloned());
        out.push(Line::from(spans).style(line.style));
    }
    let drawn = out.len() - before;
    drawn + thought_height.saturating_sub(drawn_thought_height)
}

/// The reasoning under a reply's thought row, as far as it is shown; the rows
/// the whole of it takes, and the rows drawn.
fn thought_body(
    out: &mut Vec<Line<'static>>,
    reasoning: &str,
    shows_thought: bool,
    look: ReplyLook,
    stream: &mut ThoughtStream,
) -> (usize, usize) {
    let ReplyLook {
        width,
        ink,
        live,
        expanded,
        ..
    } = look;
    let mut thought_height = 0;
    let mut drawn_thought_height = 0;
    // The reasoning body is live only while the model is still thinking:
    // the moment the window closes it folds to the row above, so a finished
    // turn does not leave the working behind its answer on screen. An
    // expanded reply is the reader asking for it back, in full.
    if reasoning.trim().is_empty() {
        // A reply can keep its block and lose its reasoning on a retry.
        // The next thought starts over rather than appending to the window
        // the attempt before it left.
        stream.reset();
    } else {
        // The thought's full height is counted even when it is folded:
        // the rows were seen, and the answer that folded them is what
        // arrives next. Folding must not make the transcript look shorter
        // than what the reader has already seen.
        if shows_thought && expanded {
            stream.reset();
            let (rows, full) = thought_rows(reasoning, width, ink, None);
            thought_height += full;
            drawn_thought_height = rows.len();
            out.extend(rows);
        } else if shows_thought {
            let (rows, full) = thought_rows_stream(reasoning, width, ink, Some(live), stream);
            thought_height += full;
            drawn_thought_height = rows.len();
            out.extend(rows);
        } else {
            thought_height += thought_arrival_stream(reasoning, width, ink, stream);
        }
    }
    (thought_height, drawn_thought_height)
}

/// What a command said, hanging under the line that asked for it.
fn output_lines(
    out: &mut Vec<Line<'static>>,
    text: &str,
    width: usize,
    ink: Ink,
    cache: &mut MarkdownCache,
) {
    // What a command said hangs off the same column every marked block's
    // words start in, so the output sits under the `↳` that asked for it
    // instead of running back to the edge and reading as a block of its own.
    // It carries no mark of its own: it is not a turn, and the one thing the
    // row would say is that nothing said it.
    for line in cache.render(
        text,
        width.saturating_sub(gutter()).max(1),
        ink.chrome,
        Style::new(),
        gutter(),
    ) {
        let mut spans = vec![Span::raw(" ".repeat(gutter()))];
        spans.extend(line.spans.iter().cloned());
        out.push(Line::from(spans).style(line.style));
    }
}

/// Feedback prose drawn as plain text: terminal controls never reach the screen
/// and Markdown code marks are not shown as punctuation.
pub(crate) fn plain_feedback(text: &str) -> String {
    let said = servo_agent_plugin_sdk::tilde_said(text);
    servo_agent_plugin_sdk::display_safe(&said).replace('`', "")
}

/// A marked note: the machine's own working, a question, a compaction outcome,
/// or a harness wake.
/// What another session asked, with how that went at the right edge, as a command has it.
fn asked_lines(
    out: &mut Vec<Line<'static>>,
    (answered, duration_ms): (bool, u64),
    text: &str,
    width: usize,
    ink: Ink,
) {
    let mark = if answered { "✓" } else { "✗" };
    let went = format!("{mark} {}", elapsed(duration_ms));
    let edge = Span::raw(went.as_str()).width() + 2;
    let body = width.saturating_sub(gutter() + edge).max(1);
    for (at, row) in prompt_lines(text, body).into_iter().enumerate() {
        if at > 0 {
            let indent = Span::raw(" ".repeat(gutter()));
            out.push(Line::from(vec![indent, Span::styled(row, ink.dim)]));
            continue;
        }
        let gap = (width.saturating_sub(gutter()))
            .saturating_sub(Span::raw(row.as_str()).width() + edge - 2);
        let mut spans = lead(SESSION, ink.session);
        spans.push(Span::styled(row, ink.dim));
        spans.push(Span::raw(" ".repeat(gap)));
        spans.push(Span::styled(went.clone(), ink.dim));
        out.push(Line::from(spans));
    }
}

fn note_lines(out: &mut Vec<Line<'static>>, kind: NoteKind, text: &str, width: usize, ink: Ink) {
    if let NoteKind::Goal(note) = kind {
        return goal_lines(out, note, text, width, ink);
    }
    if let NoteKind::Plan(note) = kind {
        return plan_lines(out, note, text, width, ink);
    }
    if let NoteKind::Asked {
        answered,
        duration_ms,
    } = kind
    {
        return asked_lines(out, (answered, duration_ms), text, width, ink);
    }
    let text = plain_feedback(text);
    let body = width.saturating_sub(gutter()).max(1);
    // A compaction and a feedback message are one remark each, so the mark is
    // on the first row and the rest hangs in the body column.
    let once = match kind {
        NoteKind::Compaction => Some(COMPACTED),
        NoteKind::Feedback => Some(HINT),
        NoteKind::Question
        | NoteKind::Wake
        | NoteKind::Goal(_)
        | NoteKind::Plan(_)
        | NoteKind::Asked { .. } => None,
    };
    if let Some(mark) = once {
        let marks = web_marks(&text, ink);
        let rows = prompt_lines(&text, body);
        let starts = prompt_offsets(&text, body);
        for (at, (row, start)) in rows.into_iter().zip(starts).enumerate() {
            let mut spans = match at {
                0 => lead(mark, ink.dim),
                _ => vec![Span::raw(" ".repeat(gutter()))],
            };
            spans.extend(leading(&row, start, &marks, ink.dim));
            out.push(Line::from(spans));
        }
        return;
    }
    // The mark names the kind and the tone says how much it matters: `?` while
    // the surface waits on an answer, and `↵` in the primary cyan accent for
    // the harness waking itself.
    let (mark, mark_style, style) = match kind {
        NoteKind::Question => (ASKED, ink.accent, ink.accent),
        NoteKind::Wake => (
            ACTIVATED,
            ink.accent,
            ink.dim.add_modifier(Modifier::ITALIC),
        ),
        NoteKind::Feedback
        | NoteKind::Compaction
        | NoteKind::Goal(_)
        | NoteKind::Plan(_)
        | NoteKind::Asked { .. } => {
            unreachable!("handled above")
        }
    };
    // A note cannot be expanded and the transcript does not scroll
    // sideways, so each of its lines is wrapped to what the row has left
    // after the marker. A provider's complaint is usually longer than the
    // terminal is wide, and its end is the part that says what to do.
    for line in prompt_lines(&text, body) {
        let mut spans = lead(mark, mark_style);
        spans.push(Span::styled(line, style));
        out.push(Line::from(spans));
    }
}

/// The mark of a line about a workflow, and what joins the rows below it to that.
const WORKFLOW: char = '❯';
const JOINED: &str = "│";
const JOINED_LAST: &str = "└→";

/// The cells before the words of a block about a workflow: a column more than elsewhere,
/// because an arrow that joins its line takes two.
fn workflow_gutter() -> usize {
    gutter() + 1
}

/// The most rows of the diagram over the start of a workflow. A larger one would push away what
/// the person was reading, and `/workflows` has it.
const PLAN_MAX: usize = 60;

/// The steps of a workflow from left to right, or from top to bottom where that is too wide.
fn workflow_plan(
    source: &str,
    width: usize,
    chrome: crate::markdown::Chrome,
) -> Option<Vec<Line<'static>>> {
    let down = source.replacen("flowchart LR", "flowchart TB", 1);
    // A command, whose shape has the tone of an agent elsewhere.
    let chrome = crate::markdown::Chrome {
        agent: chrome.accent,
        ..chrome
    };
    let drawn = [source, &down]
        .into_iter()
        .find_map(|source| crate::markdown::diagram(source, width, chrome))?;
    (drawn.len() <= PLAN_MAX).then_some(drawn)
}

/// What happened to a run of a workflow. The rows that belong to it hang below, joined by a
/// line in the gutter.
fn workflow_lines(out: &mut Vec<Line<'static>>, news: &WorkflowNews, width: usize, ink: Ink) {
    let body = width.saturating_sub(workflow_gutter()).max(1);
    if let WorkflowNews::Started {
        diagram: Some(source),
        ..
    } = news
        && let Some(rows) = workflow_plan(source, body, ink.chrome)
    {
        for mut row in rows {
            row.spans
                .insert(0, Span::raw(" ".repeat(workflow_gutter())));
            out.push(row);
        }
        out.push(Line::default());
    }
    let gutter = |mark: &str, style: Style| {
        let right = " ".repeat(workflow_gutter().saturating_sub(1 + cells(mark)));
        vec![
            Span::raw(" "),
            Span::styled(mark.to_owned(), style),
            Span::raw(right),
        ]
    };
    let spans = news.line().into_iter().map(|(kind, text)| {
        let style = match kind {
            WorkflowInk::Name => ink.workflow,
            WorkflowInk::Wrong => ink.warn,
            WorkflowInk::Dim => ink.dim,
            _ => ink.prose,
        };
        let text = plain_feedback(&text).replace('\n', " ");
        text.chars().map(|char| (char, style)).collect::<Vec<_>>()
    });
    let words: Vec<(char, Style)> = spans.flatten().collect();
    let below = news.below().into_iter();
    let below: Vec<Vec<String>> = below
        .map(|text| prompt_lines(&plain_feedback(text), body))
        .collect();
    let joined = below.iter().map(Vec::len).sum::<usize>();
    // Every row down to the first one of the last remark is part of the line.
    let arrow = joined.saturating_sub(below.last().map_or(0, Vec::len));
    for (at, row) in wrap_styled(&words, body).into_iter().enumerate() {
        let mut line = match at {
            0 => gutter(&WORKFLOW.to_string(), ink.workflow),
            _ if joined > 0 => gutter(JOINED, ink.dim),
            _ => gutter("", ink.dim),
        };
        line.extend(runs(&row));
        out.push(Line::from(line));
    }
    for (at, text) in below.into_iter().flatten().enumerate() {
        let mut line = match at.cmp(&arrow) {
            Ordering::Less => gutter(JOINED, ink.dim),
            Ordering::Equal => gutter(JOINED_LAST, ink.dim),
            Ordering::Greater => gutter("", ink.dim),
        };
        let style = match news {
            WorkflowNews::Checked { .. } | WorkflowNews::Answered { .. } => ink.prose,
            _ => ink.dim,
        };
        line.push(Span::styled(text, style));
        out.push(Line::from(line));
    }
}

/// The stretches of a note that lead somewhere on the web, each in its style: an address, an
/// account on GitHub, and the number of a pull request, whose color is known by the frame.
fn web_marks(text: &str, ink: Ink) -> Vec<(Range<usize>, Style)> {
    let to = |tag: Option<Color>, style: Style| match tag {
        Some(tag) => style
            .add_modifier(Modifier::UNDERLINED)
            .underline_color(tag),
        None => style,
    };
    let mut marks: Vec<(Range<usize>, Style)> = crate::links::addresses(text)
        .into_iter()
        .map(|range| {
            let tag = crate::links::tag(&text[range.clone()]);
            (range, to(tag, ink.accent))
        })
        .collect();
    let word = |from: usize, is_in: fn(char) -> bool| {
        let rest = &text[from..];
        from + rest.find(|ch: char| !is_in(ch)).unwrap_or(rest.len())
    };
    for (at, says) in text.match_indices("GitHub as @") {
        let name = at + says.len();
        let end = word(name, |ch| ch.is_ascii_alphanumeric() || ch == '-');
        if end > name {
            let url = format!("https://github.com/{}", &text[name..end]);
            marks.push((name - 1..end, to(crate::links::tag(&url), ink.accent)));
        }
    }
    for (at, _) in text.match_indices('#') {
        let end = word(at + 1, |ch| ch.is_ascii_digit());
        let joined = |ch: char| ch.is_alphanumeric() || matches!(ch, '/' | '_' | '-' | '#');
        let stands_alone = !text[..at].ends_with(joined) && !text[end..].starts_with(joined);
        let number = text[at + 1..end].parse().ok().filter(|_| stands_alone);
        if let Some(tag) = number.and_then(crate::links::number) {
            marks.push((at..end, ink.dim.underline_color(tag)));
        }
    }
    marks.sort_by_key(|(range, _)| range.start);
    marks
}

/// `row`, which starts at `from` in the text that `marks` are of, with those in their styles.
fn leading(
    row: &str,
    from: usize,
    marks: &[(Range<usize>, Style)],
    rest: Style,
) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut at = 0;
    for (range, style) in marks {
        let start = range.start.saturating_sub(from).clamp(at, row.len());
        let end = range.end.saturating_sub(from).clamp(start, row.len());
        if start < end {
            spans.push(Span::styled(row[at..start].to_owned(), rest));
            spans.push(Span::styled(row[start..end].to_owned(), *style));
            at = end;
        }
    }
    spans.push(Span::styled(row[at..].to_owned(), rest));
    spans.retain(|span| !span.content.is_empty());
    spans
}

/// The pull requests that the prompt names, by number, each as it is drawn there and with where
/// it leads.
pub(crate) fn numbers(view: &View<'_>) -> HashMap<u32, (Style, String)> {
    let env = adornment_env(view);
    let spans = view.adornments.iter().filter_map(|one| one.render(&env));
    spans
        .flatten()
        .filter_map(|span| {
            let number = span.text.strip_prefix('#')?.parse().ok()?;
            Some((number, (view.palette.style(span.role), span.link?)))
        })
        .collect()
}

/// A line about the session's goal: how it stands in the color of that, and then the rest.
fn goal_lines(out: &mut Vec<Line<'static>>, note: GoalNote, text: &str, width: usize, ink: Ink) {
    let (tone, rest) = match note {
        GoalNote::Set | GoalNote::GoesOn => (ink.accent, ink.dim),
        GoalNote::Changed => (ink.accent, ink.prose),
        GoalNote::NotMet | GoalNote::NeedsInput => (ink.warn, ink.prose),
        GoalNote::Paused => (ink.warn, ink.dim),
        GoalNote::Met => (ink.mark, ink.dim),
        _ => (ink.dim, ink.dim),
    };
    let safe = servo_agent_plugin_sdk::display_safe(text);
    let body = width.saturating_sub(gutter()).max(1);
    // The head is short enough to be on the first line, but for a very narrow terminal.
    let mut left = match safe.starts_with(note.head()) {
        true => note.head().len(),
        false => 0,
    };
    for (at, row) in prompt_lines(&safe, body).into_iter().enumerate() {
        let mut spans = match at {
            0 => lead(GOAL, tone),
            _ => vec![Span::raw(" ".repeat(gutter()))],
        };
        let head = left.min(row.len());
        left = match row.len() < left {
            // A space is lost where the line breaks.
            true => left.saturating_sub(row.len() + 1),
            false => 0,
        };
        let (head, after) = row.split_at(row.floor_char_boundary(head));
        spans.push(Span::styled(head.to_owned(), tone));
        spans.push(Span::styled(after.to_owned(), rest));
        out.push(Line::from(spans));
    }
}

/// How the lines about a plan begin, and the tone of that. The plan's title follows some.
const PLAN_HEADS: [(&str, PlanTone); 9] = [
    ("Changed plan approved with notes", PlanTone::Good),
    ("Changed plan approved", PlanTone::Good),
    ("Changed plan ", PlanTone::New),
    ("Plan approved with notes", PlanTone::Good),
    ("Plan approved", PlanTone::Good),
    ("Plan completed", PlanTone::Good),
    ("Plan canceled", PlanTone::New),
    ("Plan mode:", PlanTone::New),
    ("Plan ", PlanTone::New),
];

#[derive(Clone, Copy)]
enum PlanTone {
    New,
    Good,
}

/// How a line about a task of the plan begins.
const TASK_HEAD: &str = "Task:";

/// `text` without the backticks of its inline code, and where that code is in it.
fn without_ticks(text: &str) -> (String, Vec<Range<usize>>) {
    let mut out = String::with_capacity(text.len());
    let mut codes = Vec::new();
    let mut parts = text.split('`');
    out.push_str(parts.next().unwrap_or_default());
    while let (Some(code), after) = (parts.next(), parts.next()) {
        let start = out.len();
        out.push_str(code);
        // A single backtick opens nothing.
        if let Some(after) = after {
            codes.push(start..out.len());
            out.push_str(after);
        }
    }
    (out, codes)
}

/// What became of a plan: how it stands in the color of that, what it is about, and after two
/// spaces what there is to say about it. The person's own notes are under it.
fn plan_lines(out: &mut Vec<Line<'static>>, note: PlanNote, text: &str, width: usize, ink: Ink) {
    let safe = servo_agent_plugin_sdk::display_safe(text).replace("**", "");
    let body = width.saturating_sub(gutter()).max(1);
    let (first, below) = safe.split_once('\n').unwrap_or((&safe, ""));
    let (first, codes) = without_ticks(first);
    let first = first.as_str();
    let about = first.find("  ").map_or(first, |at| &first[..at]);
    let task = match first.starts_with(TASK_HEAD) {
        true => TASK_HEAD.len(),
        false => 0,
    };
    let headed = PLAN_HEADS.iter().find(|(head, _)| first.starts_with(head));
    let headed = headed.filter(|_| {
        use PlanNote::{Approved, Completed, Mode, Off, Proposed};
        let is_off = note == Off && !first.starts_with("Plan canceled");
        matches!(note, Mode | Proposed | Approved | Completed | Off) && !is_off
    });
    let (mark, head, about_tone) = match (headed, note) {
        (Some((head, tone)), _) => {
            let tone = match tone {
                PlanTone::New => ink.accent,
                PlanTone::Good => ink.mark,
            };
            let rest = if note == PlanNote::Mode {
                ink.dim
            } else {
                ink.prose
            };
            (tone, head.trim_end().len(), rest)
        }
        (None, PlanNote::TaskDone) => (ink.accent, task, ink.prose),
        (None, PlanNote::TaskFailed) => (ink.alert, task, ink.prose),
        (None, PlanNote::TaskWaits) => (ink.warn, task, ink.prose),
        (None, PlanNote::TaskDropped | PlanNote::TaskAdded | PlanNote::TaskOpen) => {
            (ink.dim, task, ink.prose)
        }
        (None, PlanNote::NotEnforced) => (ink.warn, 0, ink.warn),
        _ => (ink.dim, 0, ink.dim),
    };
    let mut marks = vec![(0..head, mark)];
    let mut done = head;
    // One that the head covers is drawn with it.
    for code in codes.into_iter().filter(|code| code.start >= head) {
        let code = code.start.min(about.len())..code.end.min(about.len());
        marks.push((done..code.start, about_tone));
        done = code.end;
        marks.push((code, ink.accent));
    }
    marks.push((done..about.len(), about_tone));
    let starts = prompt_offsets(first, body);
    for (at, (row, start)) in prompt_lines(first, body).iter().zip(starts).enumerate() {
        let mut spans = match at {
            0 => lead(note.mark(), mark),
            _ => vec![Span::raw(" ".repeat(gutter()))],
        };
        spans.extend(leading(row, start, &marks, ink.dim));
        out.push(Line::from(spans));
    }
    let under = match note {
        PlanNote::Mode => ink.warn,
        _ => ink.prose,
    };
    if !below.is_empty() {
        for row in prompt_lines(below, body) {
            out.push(Line::from(vec![
                Span::raw(" ".repeat(gutter())),
                Span::styled(row, under),
            ]));
        }
    }
}

/// A labeled warning or error row: one icon and one `Warning:`/`Error:` label on
/// the first row, with continuations aligned at the body column.
fn labeled_lines(
    out: &mut Vec<Line<'static>>,
    icon: char,
    label: &str,
    text: &str,
    text_style: Style,
    width: usize,
) {
    let text = plain_feedback(text);
    let body = width.saturating_sub(gutter()).max(1);
    let label = format!("{label}: ");
    let first_guard = label.chars().count();
    let mut rows = wrap_guarded(&format!("{label}{text}"), body, first_guard).into_iter();
    if let Some(first) = rows.next() {
        let mut spans = lead(icon, text_style);
        spans.push(Span::styled(first, text_style));
        out.push(Line::from(spans));
    }
    for row in rows {
        out.push(Line::from(vec![
            Span::raw(" ".repeat(gutter())),
            Span::styled(row, text_style),
        ]));
    }
}

/// A `✦ Hint:` row, dim, sharing `▲`'s icon column and the label column.
fn hint_lines(out: &mut Vec<Line<'static>>, hint: &str, width: usize, ink: Ink) {
    labeled_lines(out, HINT, "Hint", hint, ink.dim, width);
}

/// Something to look twice at and the specific next step under it.
fn warning_lines(out: &mut Vec<Line<'static>>, message: &str, hint: &str, width: usize, ink: Ink) {
    labeled_lines(out, FAULT, "Warning", message, ink.warn, width);
    hint_lines(out, hint, width, ink);
}

/// A failure and the specific next step under it.
fn failure_lines(out: &mut Vec<Line<'static>>, problem: &str, hint: &str, width: usize, ink: Ink) {
    labeled_lines(out, FAULT, "Error", problem, ink.alert, width);
    hint_lines(out, hint, width, ink);
}

/// How the words of a turn look: `marks`, the files it names, and its Markdown, as they
/// looked in the field.
fn sent_marks(
    text: &str,
    mut marks: Vec<(Range<usize>, Style)>,
    ink: Ink,
) -> Vec<(Range<usize>, Style)> {
    if text.starts_with(['/', '!']) {
        marks.sort_by_key(|(at, _)| at.start);
        return marks;
    }
    let sent = crate::input::Draft {
        text: text.to_owned(),
        ..crate::input::Draft::default()
    };
    let files = crate::mention::ranges(&sent).into_iter();
    marks.extend(files.map(|range| (range, ink.steer)));
    let own: Vec<_> = marks.iter().map(|(range, _)| range.clone()).collect();
    crate::written::beneath(&marks, &crate::written::looks(text, &own), &ink.chrome)
}

/// The numbers in the words of a turn that the model was sent an issue for, each in the color
/// of how that stood.
fn numbers_of(
    text: &str,
    files: &[servo_agent_plugin_sdk::MentionedFile],
    ink: Ink,
) -> Vec<(Range<usize>, Style)> {
    let stands = |number: &str| files.iter().find(|file| file.path == number)?.state;
    if files.iter().all(|file| file.state.is_none()) {
        return Vec::new();
    }
    let sent = crate::input::Draft {
        text: text.to_owned(),
        ..crate::input::Draft::default()
    };
    let numbers = crate::mention::numbers(&sent).into_iter();
    numbers
        .filter_map(|at| Some((at.clone(), ink.github(stands(&text[at])?))))
        .collect()
}

/// The one row an issue or a pull request that a line named is drawn as: `Issue · #123 Crash
/// on startup`, with its number in the color of how it stood. The title gives way.
fn referenced(
    file: &servo_agent_plugin_sdk::MentionedFile,
    what: &str,
    room: usize,
    ink: Ink,
) -> Line<'static> {
    let title = servo_agent_plugin_sdk::display_safe(file.title.as_deref().unwrap_or_default());
    let before = format!("{what} · ");
    let said = crate::list::fit(&format!("{before}{} {title}", file.path), room);
    let number = before.len()..before.len() + file.path.len();
    let tone = file.state.map_or(ink.dim, |state| ink.github(state));
    let mut spans = vec![Span::raw(" ".repeat(gutter()))];
    match (said.get(..number.start), said.get(number.clone())) {
        (Some(before), Some(number_said)) if number_said == file.path => {
            spans.push(Span::styled(before.to_owned(), ink.dim));
            spans.push(Span::styled(number_said.to_owned(), tone));
            let title = said[number.end..].trim_end();
            spans.push(Span::styled(title.to_owned(), ink.dim));
        }
        // There is not even room for the number.
        _ => spans.push(Span::styled(said, ink.dim)),
    }
    Line::from(spans)
}

/// The one row a file a line named with `@` is drawn as: `File · src/main.rs, 120
/// lines`. A resource says what it is called too, and that it was only named when it holds
/// no text: `Resource · docs:guide://money, Money and rounding, 9 lines`.
///
/// It is the row a file the message carried is, in the body's column and dim, so a
/// line that carries both reads as one list. The path is what the row is for, so it
/// is the part that gives way, cut from its middle; the size is short and says how
/// much the model was given.
fn mentioned(
    file: &servo_agent_plugin_sdk::MentionedFile,
    width: usize,
    ink: Ink,
) -> Line<'static> {
    let room = width.saturating_sub(gutter());
    let row = |said: String| {
        Line::from(vec![
            Span::raw(" ".repeat(gutter())),
            Span::styled(clip(&said, room), ink.dim),
        ])
    };
    let resource = match file.kind {
        MentionKind::Issue => return referenced(file, "Issue", room, ink),
        MentionKind::PullRequest => return referenced(file, "PR", room, ink),
        kind => kind == MentionKind::Resource,
    };
    let size = match (file.lines, file.range) {
        (_, Some(range)) if range.first == range.last => format!("line {range}"),
        (_, Some(range)) => format!("lines {range}"),
        (0, _) if resource => "not read".to_owned(),
        (1, _) => "1 line".to_owned(),
        (lines, _) => format!("{lines} lines"),
    };
    let what = if resource { "Resource" } else { "File" };
    // A long title gives way before the size does, and the address before the title.
    let title = file.title.as_deref().map_or_else(String::new, |title| {
        format!(", {}", crate::list::fit(title, room / 3))
    });
    let size = format!("{title}, {size}");
    let path = crate::list::mid(
        &file.path,
        room.saturating_sub(what.len() + " · ".chars().count() + crate::list::cells(&size)),
    );
    row(format!("{what} · {path}{size}"))
}

/// The one row a skill leaves in the transcript: `Loaded 1 skill: fix`.
///
/// It is drawn the way a finished thought is, a dim row that says what happened and
/// not what it was made of, because a skill is working the reader asked for and the
/// model reads rather than something they have to.
fn skill_row(said: &str, name: &str, width: usize, ink: Ink) -> Line<'static> {
    quiet_row(&format!("{said} 1 skill: {name}"), width, ink)
}

/// One dim row that says what happened.
fn quiet_row(row: &str, width: usize, ink: Ink) -> Line<'static> {
    heading(
        &crate::list::fit(row, width.saturating_sub(gutter()).max(1)),
        None,
        width,
        ink,
    )
}

/// What stands for the running mark until the frame is written (`pictures::spinner`): one
/// cell in kitty and Ghostty, whose image also takes the blanks beside it, and three
/// anywhere else. A blank has to follow it.
pub(crate) fn spinner() -> &'static str {
    match pictures::spinner::shown() {
        true => pictures::spinner::MARK,
        false => pictures::spinner::DOTS,
    }
}

/// The same where a mark has one cell in every terminal, as in a list.
pub(crate) fn small_spinner() -> &'static str {
    match pictures::spinner::shown() {
        true => pictures::spinner::MARK,
        false => pictures::spinner::SMALL,
    }
}

/// Whether `row` is the row a turn's mark is on: the one whose second span is the spinner
/// or the dot it settles into. Finding it by what it holds stays right when a row is added
/// above it.
fn turning(row: &Line<'_>) -> bool {
    row.spans
        .get(1)
        .is_some_and(|mark| mark.content == spinner() || mark.content == FINISHED)
}

/// What a command shows: what the agent said it was doing, what it ran, and
/// whatever came back — the last two at the level the surface was asked for.
///
/// A command is drawn as three rows of evidence rather than one line of chrome.
/// The `$` row is the description at prose weight, because it is what a reader
/// scans; the `↳` row is the command at metadata weight, because it is what they
/// check when the description is not enough; the output sits under it, quieter
/// still. The outcome is on the description's row, against the right edge, so the
/// eye can run down one column of marks instead of reading every block.
///
/// The two marks sit in the transcript's mark column, and every row of the block
/// starts its words in the body's — the same insets the turn and the reply use, so
/// the block belongs to the turn above it rather than to the margin.
#[allow(clippy::too_many_arguments)]
fn tool_lines(
    out: &mut Vec<Line<'static>>,
    tool: &Tool,
    width: usize,
    ink: Ink,
    commands: CommandLevel,
    live: usize,
    hide_timers: bool,
) {
    tool_title(out, tool, width, ink, hide_timers);
    ran_rows(out, tool, width, ink, commands, live);
    printed_rows(out, tool, width, ink, commands, live);
}

/// Whether a command has ended, however it ended.
fn finished(tool: &Tool) -> bool {
    matches!(
        tool.state,
        ToolState::Ok | ToolState::Job | ToolState::Failed | ToolState::Stopped
    )
}

/// What a command is for, and how it went.
fn tool_title(
    out: &mut Vec<Line<'static>>,
    tool: &Tool,
    width: usize,
    ink: Ink,
    hide_timers: bool,
) {
    let (mark, word) = outcome(tool, ink, hide_timers);
    let status_width = mark.width() + cells(&word);
    let description_style = if tool.description_placeholder {
        ink.dim.add_modifier(Modifier::ITALIC)
    } else {
        ink.prose
    };
    // The description wraps with the `$` on its first row only: the mark names
    // the block, and every row after it is the same sentence continuing.
    let mut rows = wrap(&tool.description, width.saturating_sub(gutter()).max(1)).into_iter();
    let first = rows.next().unwrap_or_default();
    let rest: Vec<String> = rows.collect();
    // The status shares the row only when the description is one row and the two
    // fit side by side. A clipped exit code is a different fact than the whole
    // one, so it moves to a row of its own rather than losing its last digit.
    let beside = rest.is_empty() && gutter() + cells(&first) + 2 + status_width <= width;
    // A command the person ran is something they said, so its line takes their
    // green and sits on their band, however it ended. What it printed does not.
    let mark_style = if tool.person { ink.mark } else { ink.accent };
    let banded = |mut spans: Vec<Span<'static>>| {
        if !tool.person {
            return Line::from(spans);
        }
        let drawn: usize = spans.iter().map(Span::width).sum();
        spans.push(Span::raw(" ".repeat(width.saturating_sub(drawn))));
        Line::from(spans).style(ink.band)
    };
    let mut line = lead(CALL, mark_style);
    line.push(Span::styled(first.clone(), description_style));
    if beside {
        line.push(Span::raw(
            " ".repeat(
                width
                    .saturating_sub(gutter() + cells(&first) + status_width)
                    .max(2),
            ),
        ));
        line.push(mark.clone());
        if !word.is_empty() {
            line.push(Span::styled(word.clone(), ink.dim));
        }
    }
    out.push(banded(line));
    for row in rest {
        out.push(banded(vec![
            Span::raw(" ".repeat(gutter())),
            Span::styled(row, description_style),
        ]));
    }
    if !beside {
        // The outcome is against the right edge, one row of its own.
        if status_width <= width {
            let mut line = vec![Span::raw(" ".repeat(width - status_width))];
            line.push(mark);
            if !word.is_empty() {
                line.push(Span::styled(word, ink.dim));
            }
            out.push(Line::from(line));
        } else {
            // A summary wider than the row is not optional detail: its tail is the
            // exit code or the path where the rest of the output went, so it wraps
            // under the mark instead of the terminal cutting it off.
            let room = width.saturating_sub(gutter()).max(1);
            let mut rows = wrap(word.trim_start(), room).into_iter();
            let mut first = lead(mark.content, mark.style);
            first.push(Span::styled(rows.next().unwrap_or_default(), ink.dim));
            out.push(Line::from(first));
            for row in rows {
                out.push(Line::from(vec![
                    Span::raw(" ".repeat(gutter())),
                    Span::styled(row, ink.dim),
                ]));
            }
        }
    }
}

/// The named shell a command ran in, as its row says it. Empty for one that started
/// clean.
fn shell_label(tool: &Tool) -> String {
    tool.shell
        .as_ref()
        .map(|name| format!("[{name}] "))
        .unwrap_or_default()
}

/// What the first row of a command starts with.
fn command_lead(tool: &Tool, ink: Ink) -> Vec<Span<'static>> {
    let mut spans = lead(COMMAND, ink.dim);
    let label = shell_label(tool);
    if !label.is_empty() {
        spans.push(Span::styled(label, ink.prose));
    }
    spans
}

/// The command as it ran, at the command level that shows it.
fn ran_rows(
    out: &mut Vec<Line<'static>>,
    tool: &Tool,
    width: usize,
    ink: Ink,
    commands: CommandLevel,
    live: usize,
) {
    // A command is drawn as it ran. Wrapping it would move a flag onto a row of
    // its own and read as a different command, so it takes one row and the
    // terminal cuts the end off.
    let shows_command = tool.shows_command(commands);
    if shows_command {
        let lines: Vec<&str> = tool.command.lines().collect();
        let first = command_lead(tool, ink);
        let full = width.saturating_sub(gutter());
        let beside = cells(&shell_label(tool));
        if tool.expanded {
            for (at, line) in lines.iter().enumerate() {
                let mut spans = if at == 0 {
                    first.clone()
                } else {
                    vec![Span::raw(" ".repeat(gutter()))]
                };
                spans.push(Span::styled((*line).to_owned(), ink.dim));
                out.push(Line::from(spans));
            }
        } else if finished(tool) {
            // A finished command is one clipped row. The rest is one key away,
            // and a transcript made of every argument the model ever typed stops
            // being a transcript a person can read.
            if let Some(line) = lines.first() {
                let body: Vec<(char, Style)> = line.chars().map(|ch| (ch, ink.dim)).collect();
                let room = full.saturating_sub(beside);
                let mut spans = first;
                spans.extend(with_more(&body, room, lines.len().saturating_sub(1), ink));
                out.push(Line::from(spans));
            }
        } else {
            // A command still being written or run keeps its newest rows, with
            // the oldest ones folded into one omission row inside the live cap.
            let hidden = lines.len() > live;
            let keep = if hidden {
                live.saturating_sub(1)
            } else {
                lines.len()
            };
            let skip = lines.len().saturating_sub(keep);
            if hidden {
                out.push(Line::from(vec![
                    Span::raw(" ".repeat(gutter())),
                    Span::styled("…", ink.dim),
                ]));
            }
            for (at, line) in lines.iter().enumerate().skip(skip) {
                let (mut spans, room) = if skip == 0 && at == 0 {
                    (first.clone(), full.saturating_sub(beside))
                } else {
                    (vec![Span::raw(" ".repeat(gutter()))], full)
                };
                spans.push(Span::styled(clip(line, room).to_owned(), ink.dim));
                out.push(Line::from(spans));
            }
        }
    }
}

/// What the command printed, when the reader is shown it.
fn printed_rows(
    out: &mut Vec<Line<'static>>,
    tool: &Tool,
    width: usize,
    ink: Ink,
    commands: CommandLevel,
    live: usize,
) {
    let shows_command = tool.shows_command(commands);
    // Output is what a reader opts into, except when there is something to
    // answer for: a failure's output is the failure.
    let shows_output = tool.shows_output(commands);
    if !shows_output {
        return;
    }
    // Two cells under the command's words rather than under its mark, because it
    // is the command's output rather than the command.
    let indent = if shows_command {
        gutter() + 2
    } else {
        gutter()
    };
    let room = width.saturating_sub(indent);
    // A failed command's output takes the alert tone at dim weight, so the row
    // that says something went wrong is red even when the command said nothing.
    let output_ink = if tool.state == ToolState::Failed && !ink.plain {
        ink.alert.add_modifier(Modifier::DIM)
    } else {
        ink.dim
    };
    // An expanded command is meant to be read in full: the transcript's own
    // viewport is what keeps it on screen, so nothing is dropped here.
    let mut painter = ansi::Painter::new(output_ink, ink.plain).on_page(ink.page);
    if tool.expanded {
        let lines: Vec<&str> = tool.output.lines().collect();
        for line in lines {
            let cells = painter.paint(line);
            let mut rows = wrap_styled(&cells, room).into_iter().peekable();
            while let Some(row) = rows.next() {
                let mut spans = vec![Span::raw(" ".repeat(indent)), crate::rows::begins()];
                spans.extend(runs(&row));
                spans.extend(rows.peek().map(|next| goes_on_to(&row, next)));
                out.push(Line::from(spans));
            }
        }
        return;
    }
    if finished(tool) {
        let lines: Vec<&str> = tool.output.lines().collect();
        let total = tool
            .output_lines
            .map(|n| n as usize)
            .unwrap_or_else(|| lines.len());
        if total == 0 && tool.output_head.is_empty() {
            return;
        }
        let head = if tool.output_lines.is_some() {
            tool.output_head.as_str()
        } else {
            lines.first().copied().unwrap_or("")
        };
        let painted = painter.paint(head);
        let mut spans = vec![Span::raw(" ".repeat(indent)), crate::rows::begins()];
        spans.extend(with_more(&painted, room, total.saturating_sub(1), ink));
        out.push(Line::from(spans));
        return;
    }
    // While output streams, only its newest rows are shown; the rest is still in
    // the capture and comes back on `Ctrl+O`.
    let lines: Vec<&str> = tool.output.lines().collect();
    if lines.is_empty() {
        return;
    }
    let hidden = lines.len() > live || (!tool.output_whole && tool.output_bytes.is_some());
    let keep = if hidden {
        live.saturating_sub(1)
    } else {
        lines.len()
    };
    let skip = lines.len().saturating_sub(keep);
    if hidden {
        out.push(Line::from(Span::styled(
            format!("{}…", " ".repeat(indent)),
            ink.dim,
        )));
    }
    for (at, line) in lines.iter().enumerate() {
        let cells = painter.paint(line);
        if at < skip {
            continue;
        }
        let mut spans = vec![Span::raw(" ".repeat(indent)), crate::rows::begins()];
        spans.extend(runs(&clamp_styled(&cells, room)));
        out.push(Line::from(spans));
    }
}

/// How many rows a command block has arrived in, including the ones a clipped
/// row or capped output is not showing.
///
/// The description is always drawn. The command and output are counted at their
/// full logical height when they are shown at all: a finished command's tail, a
/// run still writing its command, and output that replaced its oldest row with a
/// new one all arrive without making the block taller on screen.
fn tool_arrived(tool: &Tool, width: usize, commands: CommandLevel) -> usize {
    let room = width.saturating_sub(gutter()).max(1);
    let mut rows = wrap(&tool.description, room).len();
    // The outcome is beside the description when it fits and on a row of its own
    // when it does not; one row either way is enough to keep the count moving.
    rows += 1;
    if tool.shows_command(commands) && !tool.command.is_empty() {
        rows += tool.command.lines().count().max(1);
    }
    if tool.shows_output(commands) {
        let lines = tool.output.lines().count();
        let logical = tool
            .output_lines
            .map(|lines| lines as usize)
            .unwrap_or_else(|| (tool.output_newlines as usize).max(lines));
        rows += logical;
    }
    rows
}

/// A clipped first row with a dim trailing count of the logical lines below it,
/// against the row's right edge.
///
/// The count is reserved before clipping the text, so the one thing the row has
/// to say about output it does not show is never the thing the terminal cuts off.
fn with_more(input: &[(char, Style)], room: usize, more: usize, ink: Ink) -> Vec<Span<'static>> {
    if more == 0 {
        return runs(&clamp_styled(input, room));
    }
    let suffix = format!("(+ {more} line{})", if more == 1 { "" } else { "s" });
    let width = cells(&suffix);
    if room >= width {
        let content = room.saturating_sub(width + 1);
        let mut spans = Vec::new();
        let mut used = 0;
        if content > 0 && !input.is_empty() {
            let clipped = runs(&clamp_styled(input, content));
            used = clipped.iter().map(|span| cells(&span.content)).sum();
            spans.extend(clipped);
        }
        let padding = if used > 0 {
            room.saturating_sub(used + width)
        } else {
            room.saturating_sub(width)
        };
        if padding > 0 {
            spans.push(Span::raw(" ".repeat(padding)));
        }
        spans.push(Span::styled(suffix, ink.dim));
        spans
    } else {
        vec![Span::styled(clip(&suffix, room).to_owned(), ink.dim)]
    }
}

/// What the right edge of a command's row says about it.
///
/// A settled command is a mark and what it cost; a failure is a red mark and the
/// code it failed with; a running one is the spinner and the word for it. The
/// word is metadata and stays dim — the mark is the signal, and it is the only
/// thing on the row that is coloured.
fn outcome(tool: &Tool, ink: Ink, hide_timers: bool) -> (Span<'static>, String) {
    let (mark, style) = match tool.state {
        // A call being written and a call that is out are both the model at work,
        // and the row is the reader's answer to a silence either way. It moves: a
        // mark that stood still through the longest silence in a turn said nothing
        // was happening in it. It is one call reporting on itself rather than the
        // turn's mark, so it is a spinner of its own.
        ToolState::Composing | ToolState::Running => (spinner().to_owned(), ink.dim),
        // The same green the turn's `◆` takes, because a call that worked and the
        // turn that asked for it are the same kind of news. The two marks stay
        // different shapes so the green is never asked to say which is which.
        ToolState::Ok => ("✓".to_owned(), ink.mark),
        // Neither worked nor failed yet, so it is as quiet as the words that say where
        // it went.
        ToolState::Job => ("→".to_owned(), ink.dim),
        ToolState::Failed => ("✗".to_owned(), ink.alert),
        ToolState::Stopped => ("■".to_owned(), ink.warn),
    };
    let word = match tool.state {
        // How long it has been running, against the right edge: the number moves
        // while the call does, and settles into what the call cost when it stops.
        // It is the same clock a settled call shows, so a command's row reads one
        // number before and after it ends.
        ToolState::Running if hide_timers => String::new(),
        ToolState::Running => tool
            .duration_ms
            .map(|run| format!(" {}", elapsed(run)))
            .unwrap_or_default(),
        // The row is the call as the model is writing it, and the model is not
        // running it yet. A word for that would be the readout's `Executing` said
        // twice in the same frame.
        ToolState::Composing => String::new(),
        ToolState::Job => {
            let job = tool.job.as_deref().unwrap_or_default();
            match tool.duration_ms.filter(|_| !hide_timers) {
                // The limit is most often whole minutes, which need no seconds.
                Some(ran) => {
                    let ran = elapsed(ran);
                    format!(" Job {job} · {}", ran.strip_suffix(" 00s").unwrap_or(&ran))
                }
                None => format!(" Job {job}"),
            }
        }
        _ => {
            let summary = if hide_timers {
                tool.summary_without_duration()
            } else {
                tool.summary()
            };
            if summary.is_empty() {
                String::new()
            } else {
                format!(" {summary}")
            }
        }
    };
    (Span::styled(mark, style), word)
}

/// The prompt as it is drawn, one entry per screen row.
pub(crate) fn prompt_lines(prompt: &str, width: usize) -> Vec<String> {
    prompt
        .split('\n')
        .flat_map(|line| wrap(line, width))
        .collect()
}

/// The byte offset in `prompt` at which each row of [`prompt_lines`] starts.
fn prompt_offsets(prompt: &str, width: usize) -> Vec<usize> {
    let mut offsets = Vec::new();
    let mut line_at = 0usize;
    for line in prompt.split('\n') {
        let mut at = line_at;
        for row in wrap(line, width) {
            offsets.push(at);
            at += row.len();
        }
        line_at += line.len() + 1;
    }
    offsets
}

/// The style that one of `marks` gives the byte at `at`, if one covers it.
fn style_at(at: usize, marks: &[(Range<usize>, Style)]) -> Option<Style> {
    let mark = marks.iter().find(|(range, _)| range.contains(&at));
    mark.map(|(_, style)| *style)
}

/// `text`, a stretch of the prompt starting at byte `at`, as spans with the
/// placeholders in `held` drawn in `held_style`.
fn marked(text: &str, at: usize, held: &[Range<usize>], held_style: Style) -> Vec<Span<'static>> {
    let marks: Vec<_> = held.iter().map(|at| (at.clone(), held_style)).collect();
    marked_each(text, at, &marks)
}

/// `text`, a stretch of a line starting at byte `at`, as spans with each of `marks` in its own
/// style. They come in order and apart.
fn marked_each(text: &str, at: usize, marks: &[(Range<usize>, Style)]) -> Vec<Span<'static>> {
    let end = at + text.len();
    let mut spans = Vec::new();
    let mut done = 0usize;
    for (range, style) in marks {
        let from = range.start.clamp(at, end) - at;
        let to = range.end.clamp(at, end) - at;
        if from >= to {
            continue;
        }
        if from > done {
            spans.push(Span::raw(text[done..from].to_owned()));
        }
        spans.push(Span::styled(text[from..to].to_owned(), *style));
        done = to;
    }
    if done < text.len() || spans.is_empty() {
        spans.push(Span::raw(text[done..].to_owned()));
    }
    spans
}

/// `line` as the display rows it takes at `width`, preferring a break after a
/// space over cutting a word. The first row will not end at a space in its
/// first `first_guard` characters, so a `Warning:` or `Hint:` label stays with
/// the start of its message even when the message is one long word.
pub(crate) fn wrap_guarded(line: &str, width: usize, first_guard: usize) -> Vec<String> {
    let cells: Vec<(char, ())> = line.chars().map(|ch| (ch, ())).collect();
    wrap_cells_guarded(&cells, width, first_guard)
        .into_iter()
        .map(|row| row.into_iter().map(|(ch, ())| ch).collect())
        .collect()
}

fn wrap(line: &str, width: usize) -> Vec<String> {
    wrap_guarded(line, width, 0)
}

/// `cells` as rows of at most `width` cells each, keeping what each character is
/// drawn in and breaking at a space when one can end a row. Every cell stays in
/// order, so the rows join back to the input.
pub(crate) fn wrap_styled(cells: &[(char, Style)], width: usize) -> Vec<Vec<(char, Style)>> {
    wrap_cells_guarded(cells, width, 0)
}

/// The mark of a row whose line goes on in `next`.
fn goes_on_to(row: &[(char, Style)], next: &[(char, Style)]) -> Span<'static> {
    let text = |cells: &[(char, Style)]| cells.iter().map(|(ch, _)| *ch).collect::<String>();
    crate::rows::goes_on_to(&text(row), &text(next))
}

fn wrap_cells_guarded<T: Copy>(
    cells: &[(char, T)],
    width: usize,
    first_guard: usize,
) -> Vec<Vec<(char, T)>> {
    let width = width.max(1);
    let mut rows: Vec<Vec<(char, T)>> = Vec::new();
    let mut current: Vec<(char, T)> = Vec::new();
    let mut used = 0usize;
    let mut index = 0usize;
    let text: String = cells.iter().map(|&(ch, _)| ch).collect();
    let wides: Vec<usize> = crate::cells::steps(&text).map(|(_, wide)| wide).collect();
    while let Some(&(ch, style)) = cells.get(index) {
        let wide = wides[index];
        if used + wide > width && used > 0 {
            // If the overflow is a word, start it on the next row when the
            // current row has a space to end on. A space that overflows stays
            // where it falls, so consecutive spaces do not start blank rows.
            let guard = if rows.is_empty() { first_guard } else { 0 };
            let split = (!ch.is_whitespace())
                .then(|| current.iter().rposition(|&(c, _)| c.is_whitespace()))
                .flatten()
                .map(|at| at + 1)
                .filter(|&at| at > guard);
            if let Some(at) = split {
                let tail = current.split_off(at);
                used = wides[index - tail.len()..index].iter().sum();
                rows.push(std::mem::take(&mut current));
                current = tail;
                continue;
            }
            rows.push(std::mem::take(&mut current));
            used = 0;
            continue;
        }
        current.push((ch, style));
        used += wide;
        index += 1;
    }
    rows.push(current);
    rows
}

/// `cells` as one row of at most `width` cells, cut with `…` in the style of the
/// text it stands in for.
fn clamp_styled(cells: &[(char, Style)], width: usize) -> Vec<(char, Style)> {
    let mut out = Vec::new();
    let mut used = 0usize;
    let text: String = cells.iter().map(|&(ch, _)| ch).collect();
    for (&(ch, style), (_, wide)) in cells.iter().zip(crate::cells::steps(&text)) {
        if used + wide > width {
            out.push(('…', style));
            break;
        }
        out.push((ch, style));
        used += wide;
    }
    out
}

/// One span per run of characters drawn alike, so a row's colour costs one span
/// rather than one per character.
fn runs(cells: &[(char, Style)]) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut text = String::new();
    let mut style: Option<Style> = None;
    for &(ch, at) in cells {
        if let Some(style) = style
            && style != at
        {
            spans.push(Span::styled(std::mem::take(&mut text), style));
        }
        style = Some(at);
        text.push(ch);
    }
    if let Some(style) = style {
        spans.push(Span::styled(text, style));
    }
    spans
}

/// Which row and column the cursor is drawn at, in screen cells.
pub(crate) fn prompt_cursor(prompt: &str, cursor: usize, width: usize) -> (usize, usize) {
    let at = cursor.min(prompt.len());
    let mut row = 0usize;
    let mut line_at = 0usize;
    for line in prompt.split('\n') {
        let end = line_at + line.len();
        if at <= end {
            let rows = wrap(line, width);
            let mut start = line_at;
            for (index, drawn) in rows.iter().enumerate() {
                let row_end = start + drawn.len();
                if at < row_end || (index + 1 == rows.len() && at <= row_end) {
                    return (row, cells(&line[start - line_at..at - line_at]));
                }
                row += 1;
                start = row_end;
            }
            return (row, 0);
        }
        row += wrap(line, width).len();
        line_at = end + 1;
    }
    (row, 0)
}

/// How many cells a line occupies, which is what the terminal measures: a
/// character wider than one cell takes more of the row than it is long.
fn cells(line: &str) -> usize {
    crate::cells::width(line)
}

/// How many rows the prompt needs, capped at what the layout gives it.
fn prompt_rows(prompt: &str, width: usize, worded: bool, most: usize) -> usize {
    let room = field_room(width, worded);
    let lines = prompt_lines(prompt, room).len();
    lines.clamp(1, most.max(1))
}

/// The cells a line of the field has to itself: inside the edges, and short of the
/// control that shares the last row.
///
/// The layout asks this for the field's height and the field asks it for its
/// wrap, so a draft that wraps onto a second row is drawn on a second row: counting
/// the edges and not the control put the last word of a long line under the arrow,
/// or off the row it was laid out for.
fn field_room(width: usize, worded: bool) -> usize {
    let inner = width.saturating_sub(FIELD_INSET * 2).max(1);
    inner.saturating_sub(field_tail(worded)).max(1)
}

/// The cells the send control takes at the end of the field's last row: the arrow
/// and its space, and a six-cell word before them while one is shown.
fn field_tail(worded: bool) -> usize {
    match worded {
        true => 8,
        false => 2,
    }
}

/// `text` as one row of at most `width` cells.
///
/// Whitespace folds to a space, because a tab in a preview would move the row's
/// columns, and a reply's own line breaks have no meaning in the middle of a chrome
/// row.
pub(crate) fn one_line(text: &str, width: usize) -> String {
    let flat: String = text
        .chars()
        .map(|ch| if ch.is_whitespace() { ' ' } else { ch })
        .collect();
    clamp(flat.trim(), width)
}

/// The longest prefix of `line` that fits in `width` cells, and whether it had to
/// stop short of the whole line.
fn prompt_clamp(line: &str, width: usize) -> (&str, bool) {
    let mut used = 0usize;
    let mut at = 0;
    for (ch, wide) in crate::cells::steps(line) {
        if used + wide > width {
            return (&line[..at], true);
        }
        used += wide;
        at += ch.len_utf8();
    }
    (line, false)
}

fn clamp(line: &str, width: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for (ch, wide) in crate::cells::steps(line) {
        if used + wide > width {
            out.push('…');
            break;
        }
        out.push(ch);
        used += wide;
    }
    out
}

/// The summary a block shows beside its mark.
impl Tool {
    /// What a command failed with, without the time it took: used while a
    /// question is up and the duration clocks are withheld.
    fn summary_without_duration(&self) -> String {
        match self.exit {
            Some(exit) if exit != 0 => format!("(exit {exit})"),
            _ => String::new(),
        }
    }

    pub(crate) fn summary(&self) -> String {
        let mut parts = Vec::new();
        // `✓` already says the command succeeded, so the only exit code worth a
        // cell is the one that failed. What came back is on the block itself when
        // the level or the outcome asks for it, so its length is not repeated.
        if let Some(exit) = self.exit
            && exit != 0
        {
            // Parenthesised so the summary reads as one aside rather than as a
            // second field: `✗ (exit 101) 1.2s`, not `✗ exit 101 1.2s`.
            parts.push(format!("(exit {exit})"));
        }
        if let Some(duration) = self.duration_ms {
            parts.push(elapsed(duration));
        }
        // Where the rest of the output went is the model's business, not the
        // reader's: the block says how long the command took and that some of its
        // output is not shown, and the path to the file is a session-shaped token
        // the transcript paid half a row for.
        parts.join(" ")
    }
}

#[cfg(test)]
mod arranged;
#[cfg(test)]
mod journey;
#[cfg(test)]
mod tests;
