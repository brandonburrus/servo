//! Drawing the question whether a line may run.
//!
//! The box has two parts. What is asked about is above: the whole line, then what
//! raised the question. It scrolls when it does not fit, and until its end has been
//! on screen the answers that run the line are not offered. What answers it is
//! below, and always keeps the row the keyboard is on.

use std::ops::Range;
use std::sync::Arc;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use servo_agent_plugin_sdk::PermissionDecision;
use servo_agent_plugin_sdk::protocol::{WorkflowStart, workflow_title};

use super::{
    FIELD_INSET, Hint, Palette, Role, View, cells, clip, field_edge, moving, prompt_cursor,
    prompt_lines, question_inner, runs, wrap_styled,
};
use crate::app::permission::glob::{Field, Fit};
use crate::app::permission::{Ask, Read, Stage, Starts};
use crate::clicks::Press;
use crate::keymap::KeyAction;
use crate::palette_style::PaletteStyle;

/// What the line is announced as. A wrapped row and a line break start under the
/// line and not under this, so nothing in it can pass for a row of the box.
const LABEL: &str = "Command: ";

/// What the folder of a call that names one is announced as, as wide as [`LABEL`].
const FOLDER: &str = "Folder:  ";

/// What the named shell of a call is announced as, as wide as [`LABEL`].
const SHELL: &str = "Shell:   ";

/// What the agent that asks is announced as, as wide as [`LABEL`].
pub(super) const AGENT: &str = "Agent:   ";
/// What the view that asks is announced as, as wide as [`LABEL`].
const VIEW: &str = "View:    ";

/// The narrowest inside the box can be before the line is led by [`MARK`] alone.
pub(super) const LABELLED: usize = 24;

/// The mark a command block leads with, in place of the label.
const MARK: &str = "$ ";

/// One row inside the box, short of its borders.
pub(crate) type Row = Vec<Span<'static>>;

/// The part of the box that answers.
struct Foot {
    rows: Vec<Row>,
    /// The answer that each of the rows is, when it is one that can be given now.
    answers: Vec<(usize, usize)>,
    /// The rows that must stay on screen: the ones the keyboard is on.
    focus: Range<usize>,
    /// Where the caret is, when a field is being typed into.
    caret: Option<(usize, usize)>,
}

/// The box as it is drawn.
struct Plan {
    rows: Vec<Row>,
    /// The rows the person is on.
    on: Range<usize>,
    answers: Vec<(usize, usize)>,
    caret: Option<(usize, usize)>,
    read: Read,
}

/// How many rows the box needs, within what the layout lends it.
pub(super) fn rows(view: &View<'_>, ask: &Ask, width: usize, most: usize) -> usize {
    let inner = question_inner(width);
    let body = body(ask, inner, view.palette).len();
    let foot = foot(ask, inner, view.palette, AIR, true).rows.len();
    (body + foot).clamp(1, most.max(1))
}

/// Whether all of the line and every answer to it fit in `most` rows at once.
pub(super) fn fits(view: &View<'_>, ask: &Ask, width: usize, most: usize) -> bool {
    let inner = question_inner(width);
    let body = body(ask, inner, view.palette).len();
    body + foot(ask, inner, view.palette, 0, true).rows.len() <= most
}

/// Draw the box, and tell the question how much of it the reader has seen.
pub(super) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    view: &View<'_>,
    ask: &Ask,
    rows: usize,
    cursor: bool,
) {
    let width = area.width as usize;
    let border = view.palette.style(Role::Dim);
    let plan = plan(view, ask, question_inner(width), rows.max(1));
    for (row, answer) in plan.answers {
        view.press(super::inside_box(area), row, Press::Choice(answer));
    }
    let mut drawn = vec![edge(view, ask, width)];
    let blank = std::iter::repeat_with(Row::new);
    for row in plan.rows.into_iter().chain(blank).take(rows) {
        let used: usize = row.iter().map(|span| cells(&span.content)).sum();
        let mut spans = vec![Span::styled("│", border), Span::raw(" ")];
        spans.extend(row);
        spans.push(Span::raw(
            " ".repeat(width.saturating_sub(FIELD_INSET + used + 1)),
        ));
        spans.push(Span::styled("│", border));
        drawn.push(Line::from(spans));
    }
    drawn.push(field_edge('╰', '╯', width, border));
    frame.render_widget(Paragraph::new(drawn), area);
    crate::list::select(frame.buffer_mut(), area, plan.on, view.palette);
    if let Some((row, column)) = plan.caret.filter(|_| cursor) {
        let x = area.x + (FIELD_INSET + column) as u16;
        let y = area.y + 1 + row as u16;
        frame.set_cursor_position((
            x.min(area.right().saturating_sub(2)),
            y.min(area.bottom().saturating_sub(2)),
        ));
    }
    ask.record(plan.read);
}

/// The keys of the box, for the status row.
pub(super) fn hints(view: &View<'_>, ask: &Ask) -> Vec<Hint> {
    let keys = view.keys;
    let hint = |action: KeyAction, verb: &'static str| {
        keys.first(action).map(|key| Hint {
            keys: key.caps(),
            verb: verb.into(),
        })
    };
    let tab = |verb: &'static str| {
        Some(Hint {
            keys: vec!["Tab".to_owned()],
            verb: verb.into(),
        })
    };
    let starts = ask.begins();
    let no = hint(
        KeyAction::ApprovalDeny,
        if starts { "Cancel" } else { "Decline" },
    );
    let hints = match ask.stage {
        Stage::Answering => [
            moving(keys, KeyAction::ApprovalPrevious, KeyAction::ApprovalNext),
            hint(KeyAction::ApprovalChoose, "Choose"),
            tab("Reason"),
            no,
        ],
        Stage::Reasoning => [
            None,
            hint(
                KeyAction::ApprovalChoose,
                if starts { "Cancel with this" } else { "Refuse" },
            ),
            tab("Answers"),
            no,
        ],
        Stage::Remembering | Stage::Allowing => {
            let last = ask.at + 1 >= ask.fields.len();
            [
                None,
                hint(
                    KeyAction::ApprovalChoose,
                    if last { "Allow" } else { "Next" },
                ),
                tab("Answers"),
                no,
            ]
        }
    };
    hints.into_iter().flatten().collect()
}

/// The top edge: what is asked, and how many questions wait. A box too narrow for
/// both keeps the count.
fn edge(view: &View<'_>, ask: &Ask, width: usize) -> Line<'static> {
    let border = view.palette.style(Role::Dim);
    let label = match ask.stage {
        Stage::Remembering => "Allow for this session",
        Stage::Allowing => "Always allow",
        _ => match ask.starts() {
            Some(starts) => starts.question,
            None if ask.rerun => "Run this command again?",
            None => "Run this command?",
        },
    };
    let place = match view.permissions {
        0 | 1 => String::new(),
        waiting => format!(" 1 of {waiting} ─"),
    };
    let taken = 3 + cells(&place);
    let label = if taken + cells(label) + 2 <= width {
        label.to_owned()
    } else if ask.starts().is_some() {
        // What would start is nowhere else in the box.
        clip(label, width.saturating_sub(taken + 2))
    } else {
        String::new()
    };
    if taken + 1 > width {
        return field_edge('╭', '╮', width, border);
    }
    let mut spans = vec![Span::styled("╭─", border)];
    if !label.is_empty() {
        let prose = view.palette.style(Role::Prose);
        let workflow = ask.starts().and_then(|starts| starts.workflow);
        let title = workflow.map(|start| workflow_title(&start.workflow));
        let parts = title.as_ref().and_then(|title| label.split_once(title));
        spans.push(Span::raw(" "));
        match (parts, title.as_ref()) {
            (Some((before, after)), Some(title)) => {
                let name = view.palette.style(Role::Workflow);
                spans.extend([
                    Span::styled(before.to_owned(), prose),
                    Span::styled(title.clone(), name.add_modifier(Modifier::BOLD)),
                    Span::styled(after.to_owned(), prose),
                ]);
            }
            _ => spans.push(Span::styled(label, prose)),
        }
        spans.push(Span::raw(" "));
    }
    let used: usize = spans.iter().map(|span| cells(&span.content)).sum();
    let rule = width.saturating_sub(used + cells(&place) + 1);
    spans.push(Span::styled(
        format!("{}{place}╮", "─".repeat(rule)),
        border,
    ));
    Line::from(spans)
}

/// Fit the two parts into `rows`.
fn plan(view: &View<'_>, ask: &Ask, inner: usize, rows: usize) -> Plan {
    let palette = view.palette;
    let body = body(ask, inner, palette);
    let total = body.len();
    // Half the box is the line's when the line needs it, and one row is always the
    // answers'.
    let reserve = total.min((rows / 2).max(1)).min(rows - 1);
    let room = rows - reserve;
    let air = (0..=AIR)
        .rev()
        .find(|air| foot(ask, inner, palette, *air, true).rows.len() <= room)
        .unwrap_or(0);
    let answering = foot(ask, inner, palette, air, true).rows.len().min(room);
    let mut viewport = total.min(rows - answering);
    let overflow = total > viewport;
    let counted = overflow && viewport > 1;
    viewport -= usize::from(counted);
    let max_scroll = total - viewport;
    let scroll = ask.read().scroll.min(max_scroll);
    let read = Read {
        scroll,
        viewport,
        max_scroll,
        whole: ask.read().whole || (viewport > 0 && scroll == max_scroll),
    };

    let mut drawn = body[scroll..scroll + viewport].to_vec();
    if counted {
        drawn.push(vec![Span::styled(
            clip(&progress(view, read, total), inner),
            palette.style(Role::Dim),
        )]);
    }
    let foot = foot(ask, inner, palette, air, read.whole);
    let first = foot
        .focus
        .end
        .saturating_sub(answering)
        .min(foot.focus.start)
        .min(foot.rows.len() - answering);
    let caret = foot
        .caret
        .map(|(row, column)| (drawn.len() + row.saturating_sub(first), column));
    let ahead = drawn.len();
    let on_screen = |(row, answer): (usize, usize)| {
        let row = row.checked_sub(first).filter(|row| *row < answering)?;
        Some((ahead + row, answer))
    };
    // A reason that is typed is not one of the rows to choose from.
    let on = match ask.stage {
        Stage::Reasoning => 0..0,
        _ => {
            let at = |row: usize| ahead + row.saturating_sub(first).min(answering);
            at(foot.focus.start)..at(foot.focus.end)
        }
    };
    let answers = foot.answers.into_iter().filter_map(on_screen).collect();
    drawn.extend(foot.rows.into_iter().skip(first).take(answering));
    Plan {
        rows: drawn,
        on,
        answers,
        caret,
        read,
    }
}

/// Which rows of the text are on screen, and the keys that move through it.
fn progress(view: &View<'_>, read: Read, total: usize) -> String {
    let page = |action| view.keys.first(action).map(|key| key.caps().join("+"));
    let paging = match (
        page(KeyAction::ApprovalPageUp),
        page(KeyAction::ApprovalPageDown),
    ) {
        (Some(up), Some(down)) => format!(", {up}/{down} to scroll"),
        _ => String::new(),
    };
    format!(
        "Lines {}-{} of {total}{paging}",
        read.scroll + 1,
        read.scroll + read.viewport
    )
}

/// The whole line and what raised the question about it.
///
/// None of it changes while the box is up, and a line that writes a file is easily
/// thousands of rows, so it is laid out once for each width and not on every frame.
fn body(ask: &Ask, inner: usize, palette: &Palette) -> Arc<Vec<Row>> {
    let mut laid = ask.laid.borrow_mut();
    if let Some((width, rows)) = &*laid
        && *width == inner
    {
        return Arc::clone(rows);
    }
    let rows = Arc::new(lay_out(ask, inner, palette));
    *laid = Some((inner, Arc::clone(&rows)));
    rows
}

fn lay_out(ask: &Ask, inner: usize, palette: &Palette) -> Vec<Row> {
    let mut rows = Vec::new();
    if let Some(agent) = &ask.agent {
        let lead = if inner < LABELLED { "" } else { AGENT };
        let mut said = toned(&agent.id, palette.style(Role::Accent));
        said.extend(toned(" ", palette.style(Role::Prose)));
        for (text, role) in super::asking_name(agent) {
            said.extend(toned(&text, palette.style(role)));
        }
        hang(&mut rows, lead, said, inner, palette);
    }
    if let Some(view) = &ask.view {
        let lead = if inner < LABELLED { "" } else { VIEW };
        let mut said = toned(&view.title, palette.style(Role::Accent));
        let server = format!(" mcp-{}", view.server);
        said.extend(toned(&server, palette.style(Role::Dim)));
        hang(&mut rows, lead, said, inner, palette);
    }
    if let Some(start) = ask.starts().and_then(|starts| starts.workflow) {
        rows.extend(workflow_rows(start, inner, palette));
        return rows;
    }
    if let Some(Starts { about, .. }) = ask.starts() {
        for (index, text) in about.iter().enumerate() {
            let role = if index == 0 { Role::Prose } else { Role::Dim };
            hang(
                &mut rows,
                "",
                toned(text, palette.style(role)),
                inner,
                palette,
            );
            if index == 0 && about.len() > 1 {
                rows.push(Row::new());
            }
        }
        return rows;
    }
    line(&mut rows, ask, inner, palette);
    if let Some(shell) = &ask.shell {
        let lead = if inner < LABELLED { "" } else { SHELL };
        let said = toned(&shell.name, palette.style(Role::Prose));
        hang(&mut rows, lead, said, inner, palette);
    }
    if let Some(dir) = &ask.dir {
        let lead = if inner < LABELLED { "@ " } else { FOLDER };
        let said = toned(dir, palette.style(Role::Prose));
        hang(&mut rows, lead, said, inner, palette);
    }
    rows.push(Row::new());
    if ask.rerun {
        let said = "It already ran once and was stopped at a guarded file. The whole of it runs \
                    again, so anything it did happens twice.";
        let said = toned(said, palette.style(Role::Warn));
        hang(&mut rows, "", said, inner, palette);
    }
    let dim = palette.style(Role::Dim);
    if let Some(shell) = &ask.shell
        && !shell.changed.is_empty()
    {
        let said = format!(
            "Earlier commands in this shell changed {}.",
            shell.changed.join(", ")
        );
        hang(&mut rows, "", toned(&said, dim), inner, palette);
    }
    if let Some(why) = &ask.unreadable {
        let said = format!("It could not be read: {why}. It can only be refused or run once.");
        hang(&mut rows, "", toned(&said, dim), inner, palette);
    }
    for said in ask.said() {
        match said.name {
            None => hang(&mut rows, "", toned(&said.cause, dim), inner, palette),
            Some(name) => {
                let mut text = toned(&name, palette.style(Role::Prose));
                text.extend(toned(&format!(" · {}", said.cause), dim));
                hang(&mut rows, "- ", text, inner, palette);
            }
        }
    }
    rows
}

/// The cells for the labels at the left of a workflow that would start, with the gap.
const NAMED: usize = 13;

/// The narrowest inside the box can be before each label stands over what it names.
const BESIDE: usize = 48;

/// What a workflow that would start does, is given, and may use.
fn workflow_rows(start: &WorkflowStart, inner: usize, palette: &Palette) -> Vec<Row> {
    let beside = inner >= BESIDE;
    let width = if beside { inner - NAMED } else { inner };
    let dim = palette.style(Role::Dim);
    let prose = palette.style(Role::Prose);
    let wrapped = |text: &str, role: Role| {
        let mut rows = Vec::new();
        hang(
            &mut rows,
            "",
            toned(text, palette.style(role)),
            width,
            palette,
        );
        rows
    };
    let mut parts: Vec<(&'static str, Vec<Row>)> = Vec::new();
    let mut description = wrapped(&start.description, Role::Prose);
    if let Some(warning) = &start.warning {
        description.extend(wrapped(warning, Role::Warn));
    }
    parts.push(("Description", description));
    if !start.inputs.is_empty() {
        parts.push(("Inputs", given(start, width, palette)));
    }
    let chrome = crate::markdown::Chrome::new(palette);
    let drawn = |width| super::workflow_plan(&start.diagram, width, chrome);
    // A diagram that has no room beside the label can still have some below it.
    let mut is_over = false;
    let steps = drawn(width).or_else(|| {
        is_over = true;
        drawn(inner)
    });
    let steps = match steps {
        Some(rows) => rows.into_iter().map(|row| row.spans).collect(),
        None => {
            is_over = false;
            let outline = start.steps.iter();
            let steps = outline.flat_map(|step| wrapped(step, Role::Prose));
            steps.collect()
        }
    };
    parts.push(("Steps", steps));
    parts.push(("Limits", wrapped(&start.limits, Role::Prose)));
    if let Some(updates) = &start.updates {
        parts.push(("Updates", wrapped(updates, Role::Prose)));
    }
    let mut rows = Vec::new();
    for (label, part) in parts {
        if !rows.is_empty() {
            rows.push(Row::new());
        }
        if !beside || (label == "Steps" && is_over) {
            rows.push(vec![Span::styled(clip(label, inner), dim)]);
            rows.extend(part);
            continue;
        }
        for (at, row) in part.into_iter().enumerate() {
            let lead = if at == 0 { label } else { "" };
            let mut line = vec![Span::styled(format!("{lead:<NAMED$}"), dim)];
            line.extend(row);
            rows.push(line);
        }
    }
    // Text without a tone of its own reads as the rest of the box.
    for span in rows.iter_mut().flatten() {
        span.style = prose.patch(span.style);
    }
    rows
}

/// The inputs of a workflow that would start, with their values in one column.
fn given(start: &WorkflowStart, width: usize, palette: &Palette) -> Vec<Row> {
    let names = start.inputs.iter().map(|given| cells(&given.name));
    let widest = names.max().unwrap_or(0).min(width / 3);
    let mut rows = Vec::new();
    for given in &start.inputs {
        let name = format!("{:<widest$}", given.name);
        let lead = cells(&name) + 3;
        let role = if given.is_file {
            Role::Steer
        } else {
            Role::Prose
        };
        let value = toned(&given.value, palette.style(role));
        let wrapped = wrap_styled(&value, width.saturating_sub(lead).max(1));
        for (at, part) in wrapped.into_iter().enumerate() {
            let mut row = match at {
                0 => vec![
                    Span::styled(name.clone(), palette.style(Role::Workflow)),
                    Span::styled(" = ", palette.style(Role::Dim)),
                ],
                _ => vec![Span::raw(" ".repeat(lead))],
            };
            row.extend(runs(&part));
            rows.push(row);
        }
    }
    rows
}

fn toned(text: &str, style: Style) -> Vec<(char, Style)> {
    text.chars().map(|character| (character, style)).collect()
}

/// The line as it is written, with what raised the question underlined.
fn line(rows: &mut Vec<Row>, ask: &Ask, inner: usize, palette: &Palette) {
    let plain = palette.style(Role::Prose);
    let marked = palette
        .style(Role::Accent)
        .add_modifier(Modifier::UNDERLINED);
    let spans: Vec<Range<usize>> = ask
        .items
        .iter()
        .filter_map(|item| Some(item.start?..item.end?))
        .collect();
    let style = |at: usize| {
        if spans.iter().any(|span| span.contains(&at)) {
            marked
        } else {
            plain
        }
    };
    let first = if inner < LABELLED { MARK } else { LABEL };
    let rest = &"         "[..first.len()];
    let mut start = 0;
    for (index, part) in ask.line.split('\n').enumerate() {
        let cells = part
            .char_indices()
            .map(|(at, character)| (character, style(start + at)))
            .collect();
        hang(
            rows,
            if index == 0 { first } else { rest },
            cells,
            inner,
            palette,
        );
        start += part.len() + 1;
    }
}

/// `cells` wrapped under `lead`, which stands on the first row alone.
fn hang(
    rows: &mut Vec<Row>,
    lead: &'static str,
    text: Vec<(char, Style)>,
    inner: usize,
    palette: &Palette,
) {
    let indent = cells(lead);
    for (index, part) in wrap_styled(&text, inner.saturating_sub(indent))
        .into_iter()
        .enumerate()
    {
        let mut row = Row::new();
        if indent > 0 {
            row.push(match index {
                0 => Span::styled(lead, palette.style(Role::Dim)),
                _ => Span::raw(" ".repeat(indent)),
            });
        }
        row.extend(runs(&part));
        rows.push(row);
    }
}

/// How roomy the answers are drawn at most: with a blank row on each side and the
/// row that offers a reason. Each step down gives up the least useful of them.
const AIR: usize = 3;

/// What answers the question. `whole` says whether the line has been read.
fn foot(ask: &Ask, inner: usize, palette: &Palette, air: usize, whole: bool) -> Foot {
    match ask.stage {
        Stage::Answering | Stage::Reasoning => answers(ask, inner, palette, air, whole),
        Stage::Remembering => globs(ask, inner, palette, air, false),
        Stage::Allowing => globs(ask, inner, palette, air, true),
    }
}

/// The globs to settle on, each with how it stands to the line and, when it goes to
/// the config, the entry as it is written there.
fn globs(ask: &Ask, inner: usize, palette: &Palette, air: usize, entries: bool) -> Foot {
    let mut rows = Vec::new();
    if air > 1 {
        rows.push(Row::new());
    }
    let mut focus = 0..0;
    let mut caret = None;
    for (index, field) in ask.fields.iter().enumerate() {
        let start = rows.len();
        let text = field.input.text();
        let picked = index == ask.at;
        let parts = prompt_lines(text, inner).into_iter();
        rows.extend(parts.map(|part| vec![Span::raw(part)]));
        let (said, role) = match &field.fit {
            Fit::Covers(said) => (said, Role::Dim),
            Fit::Misses(said) => (said, Role::Warn),
            Fit::Invalid(said) => (said, Role::Alert),
        };
        let said = toned(said, palette.style(role));
        hang(&mut rows, "", said, inner, palette);
        if let Some(entry) = entry(field).filter(|_| entries) {
            let said = format!("adds {entry} to permissions.commands in your config");
            let said = toned(&said, palette.style(Role::Dim));
            hang(&mut rows, "", said, inner, palette);
        }
        if picked {
            focus = start..rows.len();
            let (row, column) = prompt_cursor(text, field.input.cursor(), inner);
            caret = Some((start + row, column));
        }
    }
    Foot {
        rows,
        answers: Vec::new(),
        focus,
        caret,
    }
}

/// The entry `field` becomes in the user config, spelled as the file holds it.
fn entry(field: &Field) -> Option<String> {
    let glob = serde_json::Value::String(field.pattern()?.pattern);
    Some(format!("{glob}: \"allow\""))
}

/// The answers and the reason for a refusal. Until the line has been read only the
/// first answer is there, and the rows of the others say why.
fn answers(ask: &Ask, inner: usize, palette: &Palette, air: usize, whole: bool) -> Foot {
    let reasoning = ask.stage == Stage::Reasoning;
    let dim = palette.style(Role::Dim);
    let mut rows = Vec::new();
    if air > 1 {
        rows.push(Row::new());
    }
    let mut focus = 0..0;
    let mut answers = Vec::new();
    let starts = ask.begins();
    let whole = whole || starts;
    for (index, answer) in ask.answers.iter().enumerate() {
        if !whole && index > 0 {
            let said = match index {
                1 => clip("Read the whole command to see every answer", inner),
                _ => String::new(),
            };
            rows.push(vec![Span::styled(said, dim)]);
            continue;
        }
        answers.push((rows.len(), index));
        let picked = index == ask.pick && !reasoning;
        if picked {
            focus = rows.len()..rows.len() + 1;
        }
        rows.push(vec![Span::styled(
            clip(label(*answer, starts, ask.is_of_a_program()), inner),
            palette.style(Role::Prose),
        )]);
    }
    let mut caret = None;
    let reason = ask.reason.text();
    if reasoning || !reason.is_empty() || air > 0 {
        if air > 2 {
            rows.push(Row::new());
        }
        let start = rows.len();
        if reason.is_empty() {
            let said = match reasoning {
                true => "Type a reason for the model.",
                false => "Tab to give the model a reason.",
            };
            rows.push(vec![Span::styled(clip(said, inner), dim)]);
        } else {
            rows.extend(
                prompt_lines(reason, inner)
                    .into_iter()
                    .map(|row| vec![Span::raw(row)]),
            );
        }
        if reasoning {
            let (row, column) = prompt_cursor(reason, ask.reason.cursor(), inner);
            caret = Some((start + row, column));
            focus = start + row..start + row + 1;
        }
    }
    Foot {
        rows,
        answers,
        focus,
        caret,
    }
}

fn label(answer: PermissionDecision, starts: bool, is_of_a_program: bool) -> &'static str {
    match answer {
        PermissionDecision::Once if is_of_a_program => "Allow once",
        PermissionDecision::Deny if is_of_a_program => "No, and say why",
        PermissionDecision::Once if starts => "Start",
        PermissionDecision::Always if starts => {
            "Start, and always allow Servo to run this workflow"
        }
        PermissionDecision::Deny if starts => "Cancel",
        PermissionDecision::Once => "Once",
        PermissionDecision::Session => "This session",
        PermissionDecision::Always => "Always",
        _ => "No",
    }
}

#[cfg(test)]
mod tests;
