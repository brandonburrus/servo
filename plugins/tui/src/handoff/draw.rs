//! How a handoff looks: what stands where the conversation was, the line above the field, and
//! the list of who can get it.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_plugin_sdk::palette::{Palette, Role};

use super::{At, Effort, Screen, To, plain, workflow_name};
use crate::list;
use crate::palette_style::PaletteStyle;
use crate::picker;

/// The mark of a message that comes from another session.
const HANDOFF: char = '↪';

/// The rows under the list: the rule, and what is known of the row the cursor is on.
const DETAIL: usize = 4;

/// Where the column begins that says more about each.
fn column(inner: usize) -> usize {
    (inner / 2).clamp(20, 48)
}

/// What stands in place of the conversation.
pub(crate) fn header(screen: &Screen, width: usize, palette: &Palette) -> Vec<Line<'static>> {
    let dim = palette.style(Role::Dim);
    let from = match &screen.title {
        Some(title) => format!("Handoff from \"{title}\""),
        None => "Handoff from this session".to_owned(),
    };
    let mut lines = vec![Line::from(list::fit_spans(
        vec![
            Span::styled(format!("{HANDOFF} "), palette.style(Role::Accent)),
            Span::styled(from, palette.style(Role::Prose)),
            Span::styled("  Read it, change it, then send it", dim),
        ],
        width,
    ))];
    let mut say = |text: String, role: Role| {
        for line in crate::form::wrap(&text, width.saturating_sub(2).max(1)) {
            let text = Span::styled(line, palette.style(role));
            lines.push(Line::from(vec![Span::raw("  "), text]));
        }
    };
    if screen.cut_off {
        let text = "The model reached its limit, so the end of the message is missing.";
        say(text.to_owned(), Role::Warn);
    }
    if let Some(stays) = screen.going.stays() {
        say(stays, Role::Dim);
    }
    if let Some(problem) = &screen.problem {
        say(format!("It was not sent: {problem}"), Role::Warn);
    }
    lines
}

/// Who gets the message, over the field.
pub(crate) fn line_above(screen: &Screen, palette: &Palette) -> Vec<Span<'static>> {
    let dim = palette.style(Role::Dim);
    let choices = &screen.choices;
    let mut spans = vec![Span::styled("To ", dim)];
    let effort = |effort: &Effort| {
        let said = effort.chosen.as_ref().map(|effort| format!(" {effort}"));
        said.map(|said| Span::styled(said, dim))
    };
    match screen.to {
        To::Session(at) => {
            let model = &choices.models[at];
            let said = format!("a new session on {}", model.called);
            spans.push(Span::styled(said, palette.style(Role::Prose)));
            spans.extend(effort(&model.effort));
        }
        To::Agent(at) => {
            let agent = &choices.agents[at];
            let name = format!("@{}", agent.name);
            spans.push(Span::styled(
                name,
                palette.style(Role::of_agent(&agent.name)),
            ));
            spans.extend(effort(&agent.effort));
            spans.push(Span::styled("  reports back here", dim));
        }
        To::Workflow(at) => {
            let name = workflow_name(&choices.workflows[at].name);
            spans.push(Span::styled(name, palette.style(Role::Workflow)));
        }
    }
    spans
}

enum Row<'a> {
    Blank,
    Head(&'a str),
    Stop(At),
}

fn rows(screen: &Screen) -> Vec<Row<'_>> {
    let choices = &screen.choices;
    let mut rows = vec![Row::Head("A new session")];
    let stops = choices.stops();
    let mut last = None;
    for at in stops {
        let head = match at {
            At::To(To::Agent(at)) if !choices.agents[at].group.is_empty() => {
                Some(choices.agents[at].group.as_str())
            }
            At::To(To::Agent(_)) => Some("An agent, which reports back here"),
            At::To(To::Workflow(_)) => Some("A workflow"),
            At::To(To::Session(_)) | At::More => None,
        };
        if head.is_some() && head != last {
            rows.push(Row::Blank);
            rows.extend(head.map(Row::Head));
        }
        last = head;
        rows.push(Row::Stop(at));
    }
    rows
}

/// What the row `at` reads, and what is said of it beside that.
pub(super) fn cells_of(screen: &Screen, at: At, palette: &Palette) -> (Span<'static>, String) {
    let choices = &screen.choices;
    let prose = palette.style(Role::Prose);
    match at {
        At::More => {
            let more = match choices.more {
                1 => "1 more model".to_owned(),
                more => format!("{more} more models"),
            };
            (Span::styled(more, prose), "Enter lists them all".to_owned())
        }
        At::To(To::Session(at)) => {
            let model = &choices.models[at];
            (
                Span::styled(model.called.clone(), prose),
                model.about.clone(),
            )
        }
        At::To(To::Agent(at)) => {
            let agent = &choices.agents[at];
            let name = Span::styled(
                format!("@{}", agent.name),
                palette.style(Role::of_agent(&agent.name)),
            );
            (name, agent.about.clone())
        }
        At::To(to @ To::Workflow(at)) => {
            let workflow = &choices.workflows[at];
            let role = match choices.takes(to) {
                true => Role::Workflow,
                false => Role::Dim,
            };
            let name = Span::styled(workflow_name(&workflow.name), palette.style(role));
            (name, workflow.about.clone())
        }
    }
}

/// What choosing the row `at` comes to.
fn said_of(screen: &Screen, at: At) -> String {
    let choices = &screen.choices;
    match at {
        At::More => "The same list as in /model.".to_owned(),
        At::To(To::Session(_)) => {
            "You carry on in the new session. This one stays in /sessions.".to_owned()
        }
        At::To(To::Agent(at)) => {
            let agent = &choices.agents[at];
            let runs = agent.takes.runs.as_deref();
            runs.map_or_else(|| agent.summary.clone(), plain)
        }
        At::To(To::Workflow(at)) => match &choices.workflows[at].takes.inputs[..] {
            [] => "It has no text input, so it can't take a message.".to_owned(),
            [input] => format!("The message becomes its input \"{input}\"."),
            inputs => format!(
                "The message becomes one of its inputs, and you say which: {}.",
                inputs.join(", ")
            ),
        },
    }
}

/// `said`, with a command that it names in the color of one.
fn names_a_command(said: &str, palette: &Palette) -> Vec<Span<'static>> {
    let (prose, accent) = (palette.style(Role::Prose), palette.style(Role::Accent));
    let named = ["/sessions", "/model"].into_iter().find_map(|name| {
        let (before, after) = said.split_once(name)?;
        Some(vec![
            Span::styled(before.to_owned(), prose),
            Span::styled(name, accent),
            Span::styled(after.to_owned(), prose),
        ])
    });
    named.unwrap_or_else(|| vec![Span::styled(said.to_owned(), prose)])
}

fn effort_line(effort: &Effort, of_agent: bool, palette: &Palette) -> Vec<Span<'static>> {
    let (dim, prose) = (palette.style(Role::Dim), palette.style(Role::Prose));
    let mut spans = vec![Span::styled("Effort  ", prose)];
    for level in &effort.levels {
        let said = level.clone().unwrap_or_else(|| {
            let own = if of_agent {
                "its own"
            } else {
                "model's choice"
            };
            own.to_owned()
        });
        // The brackets say which is chosen where the terminal shows no colour.
        spans.push(match *level == effort.chosen {
            true => Span::styled(
                format!("[{said}]"),
                prose.patch(palette.style(Role::Selected)),
            ),
            false => Span::styled(format!(" {said} "), dim),
        });
    }
    spans
}

/// Draw the list over `area`: the band between the title and the status row.
///
/// Returns where the caret of a search goes, while it has the keyboard.
pub(crate) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    screen: &Screen,
    palette: &Palette,
) -> Option<(u16, u16)> {
    let list = screen.list.as_ref()?;
    if let Some(models) = &list.models {
        return crate::models::draw(frame, area, models, palette);
    }
    list.clicks.clear();
    let height = area.height as usize;
    if area.width < 12 || height < 4 {
        return None;
    }
    frame.render_widget(Clear, area);
    frame.buffer_mut().set_style(area, palette.page_style());
    let width = area.width as usize;
    let inner = width.saturating_sub(4);
    let (dim, prose) = (palette.style(Role::Dim), palette.style(Role::Prose));
    let title = vec![Span::styled(" Hand off to ", prose)];
    let mut lines = vec![picker::seam('╭', '╮', title, Vec::new(), width, palette)];

    let rows = rows(screen);
    let detailed = height >= 2 + DETAIL + DETAIL;
    let room = height - 2 - if detailed { DETAIL } else { 0 };
    let is_on = |row: &Row<'_>| matches!(row, Row::Stop(at) if *at == list.at);
    let on = rows.iter().position(is_on).unwrap_or(0);
    // The heading over the first row of a group comes along with it.
    let top = match rows.get(on.saturating_sub(1)) {
        Some(Row::Head(_)) => on - 1,
        _ => on,
    };
    let mut first = list.first.get().min(top);
    if on >= first + room {
        first = on + 1 - room;
    }
    let first = first.min(rows.len().saturating_sub(room));
    list.first.set(first);
    let column = column(inner);
    for row in rows.iter().skip(first).take(room) {
        let mut selected = false;
        let left = match row {
            Row::Blank => Vec::new(),
            Row::Head(head) => vec![Span::styled((*head).to_owned(), dim)],
            Row::Stop(at) => {
                selected = *at == list.at;
                list.clicks.add_row(area, lines.len(), *at);
                let mark = match *at == At::To(screen.to) {
                    true => Span::styled("● ", palette.style(Role::User)),
                    false => Span::raw("  "),
                };
                let (name, about) = cells_of(screen, *at, palette);
                let name = Span::styled(list::fit(&name.content, column - 4), name.style);
                let pad = column.saturating_sub(2 + name.width());
                vec![
                    mark,
                    name,
                    Span::raw(" ".repeat(pad)),
                    Span::styled(about, dim),
                ]
            }
        };
        lines.push(list::row(width, left, Vec::new(), selected, palette));
    }
    if detailed {
        lines.push(picker::seam(
            '├',
            '┤',
            Vec::new(),
            Vec::new(),
            width,
            palette,
        ));
        let said = said_of(screen, list.at);
        let mut detail = vec![
            names_a_command(&list::fit(&said, inner), palette),
            Vec::new(),
        ];
        let effort = match list.at {
            At::To(To::Session(at)) => Some((&screen.choices.models[at].effort, false)),
            At::To(To::Agent(at)) => Some((&screen.choices.agents[at].effort, true)),
            _ => None,
        };
        if let Some((effort, of_agent)) = effort.filter(|(effort, _)| !effort.levels.is_empty()) {
            detail.push(effort_line(effort, of_agent, palette));
        }
        for spans in detail {
            let spans = list::fit_spans(spans, inner);
            lines.push(list::row(width, spans, Vec::new(), false, palette));
        }
    }
    while lines.len() < height - 1 {
        lines.push(list::row(width, Vec::new(), Vec::new(), false, palette));
    }
    let behind = match rows.len() > room {
        true => {
            let last = (first + room).min(rows.len());
            let range = format!(" {}–{last} of {} ", first + 1, rows.len());
            vec![Span::styled(range, palette.style(Role::Faint))]
        }
        false => Vec::new(),
    };
    lines.push(picker::seam('╰', '╯', Vec::new(), behind, width, palette));
    frame.render_widget(Paragraph::new(lines), area);
    None
}
