//! What the box of a question has beside the question itself: the row of titles when it asks
//! several, the summary after the last one, and the preview of the choice that is selected.

use super::*;

/// The width from which on a preview stands beside the choices.
const BESIDE: usize = 100;
/// The most of it that the choices take there.
const CHOICES: usize = 46;
/// The most rows of a preview that are in view, beside the choices and below them.
const TALL: usize = 14;
const LOW: usize = 7;
/// The fewest that are worth showing.
const LEAST: usize = 3;

/// How the rows and columns of the box are shared out.
pub(super) struct Shares {
    /// The rows of the titles, with the gap under them.
    pub(super) head: usize,
    /// The rows of the question or the summary.
    pub(super) main: usize,
    /// The width of its text.
    pub(super) inner: usize,
    /// The width of a preview that stands beside it.
    pub(super) beside: Option<usize>,
    /// The rows of one that stands below it, with the gap over it and its label.
    pub(super) below: usize,
    /// The rows of the line that asks for a second key, with the gap over it.
    pub(super) note: usize,
}

impl Shares {
    /// Share out `rows` of a box that is `width` wide. `needs` says how many the question takes
    /// at a width.
    pub(super) fn of(
        question: &Question,
        width: usize,
        rows: usize,
        needs: impl Fn(usize) -> usize,
    ) -> Self {
        let whole = question_inner(width);
        let is_beside = question.has_preview() && width >= BESIDE;
        let inner = match is_beside {
            true => CHOICES,
            false => whole,
        };
        let wanted = needs(inner);
        let mut left = rows;
        let mut take = |want: usize, keep: usize| {
            let taken = if left >= want + keep { want } else { 0 };
            left -= taken;
            taken
        };
        let is_sure = question
            .several
            .as_ref()
            .is_some_and(|it| it.sure.is_some());
        let note = match is_sure {
            true => Some(take(2, LEAST)).filter(|it| *it > 0),
            false => Some(0),
        };
        let note = note.unwrap_or_else(|| take(1, 1));
        let head = take(2 * usize::from(question.several.is_some()), LEAST);
        let below = match question.has_preview() && !is_beside {
            true => 2 + tallest(question).min(LOW),
            false => 0,
        };
        let below = match left >= wanted + below {
            true => below,
            false => Some(below.min(left / 2))
                .filter(|it| *it >= 2 + LEAST)
                .unwrap_or(0),
        };
        Self {
            head,
            main: left - below,
            inner,
            beside: is_beside.then(|| whole - CHOICES - GAP),
            below,
            note,
        }
    }

    /// How many rows the box would take with all the room there is.
    pub(super) fn wanted(
        question: &Question,
        width: usize,
        needs: impl Fn(usize) -> usize,
    ) -> usize {
        let shares = Self::of(question, width, usize::MAX / 4, &needs);
        let beside = match shares.beside {
            Some(_) => 1 + tallest(question).min(TALL),
            None => 0,
        };
        let main = needs(shares.inner).max(beside);
        shares.head + main + shares.below + shares.note
    }
}

/// How many lines the longest preview has.
fn tallest(question: &Question) -> usize {
    let previews = question.look.previews.iter();
    let lines = previews.map(|it| servo_agent_plugin_sdk::preview_of(it).0.lines().count());
    lines.max().unwrap_or_default()
}

/// The titles of the questions in one row of `inner` cells, and where each stands in it.
pub(super) fn titles(
    question: &Question,
    inner: usize,
    palette: &Palette,
) -> (Piece, Vec<(usize, usize)>) {
    let titles = question.titles();
    let room = (inner + GAP + 1) / titles.len().max(1);
    let room = match titles
        .iter()
        .map(|(it, _)| cells(it) + 3 + GAP)
        .sum::<usize>()
        <= inner + GAP + 1
    {
        true => usize::MAX,
        // The mark, the space behind it, and the gap to the next.
        false => room.saturating_sub(3 + GAP).max(1),
    };
    let mut row = Piece::new();
    let mut spots = Vec::with_capacity(titles.len());
    let mut at = 0;
    for (index, (title, is_answered)) in titles.into_iter().enumerate() {
        let is_current = !question.in_summary() && index == question.step();
        let mark = match (is_answered, is_current) {
            (true, _) => "✓ ",
            (false, true) => "● ",
            (false, false) => "○ ",
        };
        let style = match is_current {
            true => palette.style(Role::Prose).add_modifier(Modifier::BOLD),
            false => palette.style(Role::Dim),
        };
        if index > 0 {
            row.push(Span::raw(" ".repeat(GAP + 1)));
            at += GAP + 1;
        }
        let title = clip(title, room);
        let width = 2 + cells(&title);
        row.push(Span::styled(mark, palette.style(Role::Accent)));
        row.push(Span::styled(title, style));
        spots.push((at, width));
        at += width;
    }
    (cut_spans(row, inner), spots)
}

/// The rows of the summary: each title with its answer.
pub(super) fn summary(question: &Question, inner: usize, palette: &Palette) -> Vec<Piece> {
    let lines = question.summary();
    let widest = lines.iter().map(|(title, _)| cells(title)).max();
    let column = (widest.unwrap_or_default() + GAP + 1).min(inner / 2);
    let mut rows: Vec<Piece> = lines
        .into_iter()
        .map(|(title, answer)| {
            let title = clip(&title, column.saturating_sub(GAP));
            let pad = " ".repeat(column.saturating_sub(cells(&title)));
            let (said, role) = match answer {
                Some(answer) => (answer, Role::Prose),
                None => ("Not answered".to_owned(), Role::Warn),
            };
            vec![
                Span::styled(title + &pad, palette.style(Role::Dim)),
                Span::styled(clip(&said, inner - column), palette.style(role)),
            ]
        })
        .collect();
    if question.answered() == 0 {
        rows.push(Piece::new());
        let said = "Nothing is answered yet. Go back, or decline.";
        let said = question_words(said, inner).into_iter();
        rows.extend(said.map(|row| vec![Span::styled(row, palette.style(Role::Warn))]));
    }
    rows
}

/// The line that asks for a second key before answers are thrown away.
pub(super) fn sure(question: &Question, inner: usize, palette: &Palette) -> Option<Piece> {
    let key = question.several.as_ref()?.sure.as_ref()?;
    let said = format!(
        "Press {key} again to decline all {} questions.",
        question.count()
    );
    Some(vec![Span::styled(
        clip(&said, inner),
        palette.style(Role::Alert),
    )])
}

/// The preview of the selected choice in `rows` rows under its label, drawn at `area`. The
/// rows are there for a choice without one too, so that the box keeps its size.
pub(super) fn preview(
    question: &Question,
    width: usize,
    rows: usize,
    area: Rect,
    palette: &Palette,
) -> Vec<Piece> {
    let mut drawn = Vec::with_capacity(rows);
    let shown = rows.saturating_sub(1);
    let text = question.look.previews.get(question.pick);
    let lines = text.map_or(0, |it| {
        servo_agent_plugin_sdk::preview_of(it).0.lines().count()
    });
    let first = question
        .preview
        .first(question.pick, lines.saturating_sub(shown), area);
    let mut label = vec![Span::styled("Preview", palette.style(Role::Dim))];
    if lines > shown {
        let where_at = format!("  {} to {} of {lines}", first + 1, first + shown);
        label.push(Span::styled(where_at, palette.style(Role::Dim)));
    }
    drawn.push(cut_spans(label, width));
    if let Some(text) = text {
        let chrome = crate::markdown::Chrome::new(palette);
        let colored = question.preview.colored(question.pick, text);
        let shown = colored.iter().skip(first).take(shown);
        drawn.extend(shown.map(|line| {
            let spans = match line {
                Ok(tokens) => crate::markdown::styled_spans(tokens, chrome),
                Err(plain) => vec![Span::styled(plain.clone(), palette.style(Role::Prose))],
            };
            let is_long = spans.iter().map(Span::width).sum::<usize>() > width;
            match is_long {
                true => {
                    let mut cut = cut_spans(spans, width.saturating_sub(1));
                    cut.push(Span::styled("…", palette.style(Role::Dim)));
                    cut
                }
                false => spans,
            }
        }));
    }
    drawn.resize(rows, Piece::new());
    drawn
}

/// The keys of a box with several questions, of one that waits, or of a plain one.
pub(super) fn hints(view: &View<'_>, question: &Question) -> Vec<Hint> {
    let bound = |action: KeyAction, verb: Cow<'static, str>| {
        view.keys.first(action).map(|key| Hint {
            keys: key.caps(),
            verb,
        })
    };
    let fixed = |key: &str, verb: &'static str| {
        Some(Hint {
            keys: vec![key.to_owned()],
            verb: verb.into(),
        })
    };
    let is_several = question.several.is_some();
    let step = question.step();
    let mut hints: Vec<Option<Hint>> = Vec::new();
    if question.in_summary() {
        let (answered, count) = (question.answered(), question.count());
        let send: Cow<'static, str> = match answered == count {
            true => "Send".into(),
            false => format!("Send {answered} of {count}").into(),
        };
        hints.push(bound(KeyAction::QuestionSubmit, send).filter(|_| answered > 0));
        hints.push(fixed("←", "Back"));
    } else {
        let picks = question.is_choice() && !question.context_focused;
        if picks {
            hints.push(fixed("↑↓", "Move"));
        }
        if picks && question.multiple {
            hints.push(fixed("Space", "Toggle"));
        }
        let submit = match (is_several, picks && !question.multiple) {
            (true, _) => "Next",
            (false, true) => "Choose",
            (false, false) => "Submit",
        };
        hints.push(bound(KeyAction::QuestionSubmit, submit.into()));
        if question.is_choice() && !question.look.only_choices {
            hints.push(fixed("Tab", if picks { "Context" } else { "Choices" }));
        }
        if is_several {
            hints.push(fixed("←", "Back").filter(|_| step > 0));
            let is_answered = question.titles().get(step).is_some_and(|it| it.1);
            hints.push(fixed("→", if is_answered { "Next" } else { "Skip" }));
        }
    }
    if question.later {
        hints.push(bound(KeyAction::QuestionRefuse, "Decline".into()));
    }
    let leave = match question.later {
        true => "Later",
        false => "Decline",
    };
    hints.push(bound(KeyAction::QuestionDecline, leave.into()));
    hints.into_iter().flatten().collect()
}

/// The line above the prompt field that says what waits for an answer.
pub(super) fn draw_waiting(frame: &mut Frame<'_>, area: Rect, view: &View<'_>, said: &str) {
    let key = view.keys.first(KeyAction::AnswerAgent);
    let hint = key.map(|key| Hint {
        keys: key.caps(),
        verb: "Answer".into(),
    });
    let hint = hint.map(|hint| hint_piece(view.palette, &hint));
    let taken = hint
        .iter()
        .flatten()
        .map(|span| span.width())
        .sum::<usize>();
    let area = inset(area);
    // Under the words of the row above it.
    let room = (area.width as usize).saturating_sub(1 + GAP + taken);
    let mut line = vec![
        Span::raw(" "),
        Span::styled(clip(said, room), view.palette.style(Role::Warn)),
        Span::raw(" ".repeat(GAP)),
    ];
    line.extend(hint.into_iter().flatten());
    frame.render_widget(Paragraph::new(Line::from(line)), area);
    if let Some(key) = key {
        view.press(area, 0, Press::Key(key.event()));
    }
}
