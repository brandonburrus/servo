//! Reads what a widget prints into rows that can be drawn, within the limits.

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{
    WIDGET_PIECES_MOST, WIDGET_ROWS_MOST, WIDGET_TEXT_MOST, WidgetColor, WidgetPage, WidgetPageRow,
    WidgetPiece, WidgetPress, WidgetRow, without_escapes,
};

/// The most rows of a page, and of what is behind one of them.
const PAGE_ROWS_MOST: usize = 500;
const DETAIL_ROWS_MOST: usize = 200;
/// The widest bar, in cells.
const BAR_MOST: u64 = 60;
const BAR_USUAL: u16 = 10;
/// The longest text that a button puts in the message field.
const FILL_MOST: usize = 8 * 1024;

/// What a page of a widget holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Sheet {
    pub(crate) summary: String,
    pub(crate) rows: Vec<SheetRow>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SheetRow {
    pub(crate) id: String,
    pub(crate) row: WidgetRow,
    pub(crate) detail: Vec<WidgetRow>,
    pub(crate) button: Option<(String, WidgetPress)>,
}

impl From<Sheet> for WidgetPage {
    fn from(sheet: Sheet) -> Self {
        let rows = sheet.rows.into_iter().map(|row| {
            let button = row.button;
            let button = button.map(|(label, does)| WidgetPiece::Button { label, does });
            WidgetPageRow::new(row.id, row.row)
                .with_detail(row.detail)
                .with_button(button)
        });
        Self::new(sheet.summary, rows.collect())
    }
}

/// What a widget shows. It keeps what a call to `show` leaves out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Shows {
    pub(crate) line: Vec<WidgetRow>,
    pub(crate) entry: WidgetRow,
    pub(crate) page: Sheet,
}

impl Shows {
    /// Take over the `params` of a call to `show`, all of them or none.
    pub(crate) fn take(&mut self, params: &Value) -> Result<(), String> {
        let params = object(params, "`params` of show")?;
        only(params, &["line", "entry", "page"], "show")?;
        let mut new = self.clone();
        if let Some(line) = params.get("line") {
            new.line = match line {
                Value::Null => Vec::new(),
                line => rows(line, WIDGET_ROWS_MOST, "line")?,
            };
        }
        if let Some(entry) = params.get("entry") {
            new.entry = match entry {
                Value::Null => Vec::new(),
                entry => row(entry, "entry")?,
            };
        }
        if let Some(page) = params.get("page") {
            new.page = match page {
                Value::Null => Sheet::default(),
                page => sheet(page)?,
            };
        }
        *self = new;
        Ok(())
    }
}

fn sheet(page: &Value) -> Result<Sheet, String> {
    let page = object(page, "page")?;
    only(page, &["summary", "rows"], "page")?;
    let summary = match page.get("summary") {
        Some(summary) => text(summary, WIDGET_TEXT_MOST, "`summary`")?,
        None => String::new(),
    };
    let listed = page.get("rows").unwrap_or(&Value::Null);
    let listed = listed.as_array().ok_or("`rows` of page is a list")?;
    if listed.len() > PAGE_ROWS_MOST {
        return Err(format!("a page has at most {PAGE_ROWS_MOST} rows"));
    }
    let mut rows_read = Vec::with_capacity(listed.len());
    for (at, listed) in listed.iter().enumerate() {
        let listed = object(listed, "a row of page")?;
        only(listed, &["id", "row", "detail", "button"], "a row of page")?;
        let id = match listed.get("id") {
            Some(id) => text(id, 200, "`id` of a row")?,
            None => at.to_string(),
        };
        if rows_read.iter().any(|row: &SheetRow| row.id == id) {
            return Err(format!("two rows of page have the id {id:?}"));
        }
        let shown = listed.get("row").ok_or("a row of page needs `row`")?;
        rows_read.push(SheetRow {
            id,
            row: row(shown, "`row`")?,
            detail: match listed.get("detail") {
                None | Some(Value::Null) => Vec::new(),
                Some(detail) => rows(detail, DETAIL_ROWS_MOST, "`detail`")?,
            },
            button: match listed.get("button") {
                None | Some(Value::Null) => None,
                Some(button) => match piece(button)? {
                    WidgetPiece::Button { label, does } => Some((label, does)),
                    _ => return Err("`button` of a row takes a button".to_owned()),
                },
            },
        });
    }
    Ok(Sheet {
        summary,
        rows: rows_read,
    })
}

fn rows(value: &Value, most: usize, what: &str) -> Result<Vec<WidgetRow>, String> {
    let list = value
        .as_array()
        .ok_or_else(|| format!("{what} is a list of rows, and a row is a list of pieces"))?;
    // One row by itself, which is easily written.
    if list.iter().any(|item| !item.is_array()) {
        if list.iter().any(Value::is_array) {
            return Err(format!("{what} has rows and pieces beside each other"));
        }
        return Ok(vec![row(value, what)?]);
    }
    if list.len() > most {
        return Err(format!(
            "{what} has {} rows, and {most} is the most",
            list.len()
        ));
    }
    list.iter().map(|item| row(item, what)).collect()
}

fn row(value: &Value, what: &str) -> Result<WidgetRow, String> {
    let list = match value {
        Value::Array(list) => list.as_slice(),
        Value::String(_) | Value::Object(_) => std::slice::from_ref(value),
        _ => return Err(format!("{what} is a list of pieces")),
    };
    if list.len() > WIDGET_PIECES_MOST {
        return Err(format!("a row has at most {WIDGET_PIECES_MOST} pieces"));
    }
    list.iter().map(piece).collect()
}

fn piece(value: &Value) -> Result<WidgetPiece, String> {
    if value.is_string() {
        return Ok(WidgetPiece::text(
            text(value, WIDGET_TEXT_MOST, "a piece")?,
            None,
        ));
    }
    let piece = object(value, "a piece")?;
    let color = match piece.get("color") {
        None | Some(Value::Null) => None,
        Some(color) => Some(
            serde_json::from_value::<WidgetColor>(color.clone())
                .map_err(|_| format!("{color} is no color"))?,
        ),
    };
    if let Some(said) = piece.get("text") {
        only(piece, &["text", "color"], "a piece of text")?;
        return Ok(WidgetPiece::text(
            text(said, WIDGET_TEXT_MOST, "`text`")?,
            color,
        ));
    }
    if let Some(full) = piece.get("bar") {
        only(piece, &["bar", "width", "color"], "a bar")?;
        let full = full.as_f64().filter(|full| full.is_finite());
        let full = full.ok_or("`bar` is a number from 0 to 1")?;
        let width = match piece.get("width") {
            None => BAR_USUAL,
            Some(width) => {
                let width = width
                    .as_u64()
                    .filter(|width| (1..=BAR_MOST).contains(width));
                width.ok_or_else(|| format!("`width` is from 1 to {BAR_MOST}"))? as u16
            }
        };
        return Ok(WidgetPiece::Bar {
            permille: (full.clamp(0.0, 1.0) * 1000.0).round() as u16,
            width,
            color,
        });
    }
    if piece.contains_key("spinner") {
        only(piece, &["spinner", "color"], "a spinner")?;
        return Ok(WidgetPiece::Spinner { color });
    }
    if let Some(label) = piece.get("button") {
        only(piece, &["button", "fill", "press"], "a button")?;
        let label = text(label, 60, "`button`")?;
        if label.trim().is_empty() {
            return Err("a button needs a word on it".to_owned());
        }
        let does = match (piece.get("fill"), piece.get("press")) {
            (Some(fill), None) => WidgetPress::Fill { text: fills(fill)? },
            (None, Some(id)) => WidgetPress::Press {
                id: text(id, 200, "`press`")?,
            },
            _ => return Err("a button has either `fill` or `press`".to_owned()),
        };
        return Ok(WidgetPiece::Button { label, does });
    }
    Err("a piece has `text`, `bar`, `spinner`, or `button`".to_owned())
}

/// Text on one line, without what a terminal would obey.
fn text(value: &Value, most: usize, what: &str) -> Result<String, String> {
    let said = value.as_str().ok_or_else(|| format!("{what} takes text"))?;
    let said = without_escapes(said);
    let said = said.chars().map(|c| if c.is_control() { ' ' } else { c });
    Ok(said.take(most).collect())
}

/// What goes in the message field, which can have several lines.
pub(crate) fn fills(value: &Value) -> Result<String, String> {
    let said = value.as_str().ok_or("`fill` takes text")?;
    if said.len() > FILL_MOST {
        return Err(format!("`fill` is longer than {} KiB", FILL_MOST / 1024));
    }
    let said = without_escapes(said);
    let kept = said.chars().filter(|c| !c.is_control() || *c == '\n');
    Ok(kept.collect())
}

/// The answer to a press or to its slash command.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Answer {
    pub(crate) text: Option<String>,
    pub(crate) fill: Option<String>,
}

impl Answer {
    pub(crate) fn read(result: &Value) -> Result<Self, String> {
        if result.is_null() {
            return Ok(Self::default());
        }
        let result = object(result, "`result`")?;
        only(result, &["text", "fill"], "`result`")?;
        let some = |key: &str| result.get(key).filter(|value| !value.is_null());
        Ok(Self {
            text: some("text")
                .map(|said| text(said, WIDGET_TEXT_MOST, "`text`"))
                .transpose()?,
            fill: some("fill").map(fills).transpose()?,
        })
    }
}

fn object<'a>(value: &'a Value, what: &str) -> Result<&'a Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| format!("{what} is an object"))
}

/// Say what is not known, so that a word that was misspelled does not go unnoticed.
fn only(object: &Map<String, Value>, known: &[&str], what: &str) -> Result<(), String> {
    match object.keys().find(|key| !known.contains(&key.as_str())) {
        Some(key) => Err(format!("{what} has no `{key}`")),
        None => Ok(()),
    }
}

/// `row` as plain text, for where nothing can be drawn.
pub(crate) fn plain(row: &WidgetRow) -> String {
    let mut said = String::new();
    for piece in row {
        match piece {
            WidgetPiece::Text { text, .. } => said.push_str(text),
            WidgetPiece::Bar {
                permille, width, ..
            } => {
                let full = usize::from(*width) * usize::from(*permille) / 1000;
                said.push_str(&"█".repeat(full));
                said.push_str(&"░".repeat(usize::from(*width) - full));
            }
            WidgetPiece::Spinner { .. } => said.push('◌'),
            WidgetPiece::Button { label, .. } => said.push_str(&format!("[{label}]")),
            _ => {}
        }
    }
    said
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn shown(params: &Value) -> Result<Shows, String> {
        let mut shows = Shows::default();
        shows.take(params).map(|()| shows)
    }

    #[test]
    fn every_kind_of_piece_is_read() {
        let shows = shown(&json!({
            "line": [[
                "up ",
                {"text": "3 failed", "color": "red"},
                {"bar": 0.4, "width": 12, "color": "green"},
                {"spinner": true},
                {"button": "Ask why", "fill": "Why?\nTell me"},
                {"button": "Skip", "press": "skip"},
            ]],
            "entry": "$9.20 this week",
        }))
        .unwrap();
        assert_eq!(
            shows.line,
            [vec![
                WidgetPiece::text("up ", None),
                WidgetPiece::text("3 failed", Some(WidgetColor::Red)),
                WidgetPiece::Bar {
                    permille: 400,
                    width: 12,
                    color: Some(WidgetColor::Green)
                },
                WidgetPiece::Spinner { color: None },
                WidgetPiece::Button {
                    label: "Ask why".to_owned(),
                    does: WidgetPress::Fill {
                        text: "Why?\nTell me".to_owned()
                    }
                },
                WidgetPiece::Button {
                    label: "Skip".to_owned(),
                    does: WidgetPress::Press {
                        id: "skip".to_owned()
                    }
                },
            ]]
        );
        assert_eq!(plain(&shows.entry), "$9.20 this week");
        assert_eq!(
            plain(&shows.line[0]),
            "up 3 failed████░░░░░░░░◌[Ask why][Skip]"
        );
    }

    #[test]
    fn what_is_left_out_stays_and_null_takes_away() {
        let mut shows = shown(&json!({"line": ["a"], "entry": ["b"]})).unwrap();
        shows.take(&json!({"line": [["c"], ["d"]]})).unwrap();
        assert_eq!(shows.line.len(), 2);
        assert_eq!(plain(&shows.entry), "b");
        shows.take(&json!({"line": null})).unwrap();
        assert!(shows.line.is_empty());
        // Half of a call that is wrong is not taken over.
        let before = shows.clone();
        assert!(shows.take(&json!({"entry": "x", "line": 3})).is_err());
        assert_eq!(shows, before);
    }

    #[test]
    fn nothing_that_a_terminal_would_obey_comes_through() {
        let shows = shown(&json!({
            "line": [["\u{1b}[31mred\u{1b}[0m\nnext\u{7}", {"button": "Go", "fill": "\u{1b}]0;x\u{7}hi\r"}]],
        }))
        .unwrap();
        let said = format!("{:?}", shows.line);
        assert!(
            !said.contains("\\u{1b}") && !said.contains("\\u{7}"),
            "{said}"
        );
        assert!(plain(&shows.line[0]).starts_with("red next"));
    }

    #[test]
    fn more_than_the_limits_is_refused() {
        let five = json!({"line": [["1"], ["2"], ["3"], ["4"], ["5"]]});
        assert!(shown(&five).unwrap_err().contains("4 is the most"));
        for (params, says) in [
            (json!({"lines": []}), "no `lines`"),
            (json!({"line": [{"txt": "x"}]}), "a piece has"),
            (
                json!({"line": [{"text": "x", "color": "pink"}]}),
                "no color",
            ),
            (json!({"line": [["x"], "y"]}), "beside each other"),
            (json!({"entry": {"bar": "x"}}), "from 0 to 1"),
            (json!({"entry": {"bar": 1, "width": 900}}), "`width`"),
            (json!({"entry": {"button": "x"}}), "`fill` or `press`"),
            (
                json!({"page": {"rows": [{"row": "a", "id": "1"}, {"row": "b", "id": "1"}]}}),
                "two rows",
            ),
            (json!([]), "is an object"),
        ] {
            let why = shown(&params).unwrap_err();
            assert!(why.contains(says), "{params}: {why}");
        }
        let long = shown(&json!({"entry": "x".repeat(5_000)})).unwrap();
        assert_eq!(plain(&long.entry).len(), WIDGET_TEXT_MOST);
    }

    #[test]
    fn an_answer_can_say_something_and_fill_the_field() {
        let read = Answer::read(&json!({"text": "Skipped", "fill": null})).unwrap();
        assert_eq!(read.text.as_deref(), Some("Skipped"));
        assert_eq!(read.fill, None);
        assert_eq!(Answer::read(&json!({})).unwrap(), Answer::default());
        assert!(
            Answer::read(&json!({"txt": "x"}))
                .unwrap_err()
                .contains("txt")
        );
        assert!(Answer::read(&json!(3)).is_err());
    }
}
