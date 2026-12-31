//! What a widget shows, as every surface is told it.
//!
//! A widget describes rows and never draws, so one looks right in every surface and theme.

use serde::{Deserialize, Serialize};

#[cfg(feature = "plugin")]
use crate::Role;

/// The most rows in the line of one widget.
pub const WIDGET_ROWS_MOST: usize = 4;

/// The most pieces in a row.
pub const WIDGET_PIECES_MOST: usize = 64;

/// The most characters in one piece.
pub const WIDGET_TEXT_MOST: usize = 1_000;

/// Where a widget's line stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WidgetPlace {
    /// Above the title line.
    Top,
    /// Between the title line and the conversation.
    BelowTitle,
    AboveField,
    BelowField,
    /// Below the status line.
    Bottom,
}

impl WidgetPlace {
    /// All of them, from the top of the screen down.
    pub const ALL: [Self; 5] = [
        Self::Top,
        Self::BelowTitle,
        Self::AboveField,
        Self::BelowField,
        Self::Bottom,
    ];

    /// What a person reads for it.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Top => "Very top",
            Self::BelowTitle => "Below the title line",
            Self::AboveField => "Above the message field",
            Self::BelowField => "Below the message field",
            Self::Bottom => "Very bottom",
        }
    }
}

/// The color of a piece, which the theme decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WidgetColor {
    Bright,
    Dim,
    Faint,
    Green,
    Red,
    Amber,
    Blue,
    Cyan,
}

#[cfg(feature = "plugin")]
impl WidgetColor {
    /// The role it is drawn in, the same as in the templates of the title and status lines.
    #[must_use]
    pub const fn role(self) -> Role {
        match self {
            Self::Bright => Role::Prose,
            Self::Dim => Role::Dim,
            Self::Faint => Role::Faint,
            Self::Green => Role::User,
            Self::Red => Role::Alert,
            Self::Amber => Role::Warn,
            Self::Blue => Role::Steer,
            Self::Cyan => Role::Accent,
        }
    }
}

/// A row, from left to right.
pub type WidgetRow = Vec<WidgetPiece>;

/// A part of a row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WidgetPiece {
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<WidgetColor>,
    },
    Bar {
        /// How much of it is full, from 0 to 1000.
        permille: u16,
        /// How many cells wide it is.
        width: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<WidgetColor>,
    },
    /// Something that turns while the widget waits for what it shows. The surface animates it.
    Spinner {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<WidgetColor>,
    },
    Button {
        label: String,
        does: WidgetPress,
    },
    /// Something that this version does not know.
    #[serde(other)]
    Unknown,
}

impl WidgetPiece {
    #[must_use]
    pub fn text(text: impl Into<String>, color: Option<WidgetColor>) -> Self {
        Self::Text {
            text: text.into(),
            color,
        }
    }

    /// Every text in it, for what has to change each of them.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let texts = match self {
            Self::Text { text, .. } => [Some(text), None],
            Self::Button {
                label,
                does: WidgetPress::Fill { text },
            } => [Some(label), Some(text)],
            Self::Button { label, .. } => [Some(label), None],
            Self::Bar { .. } | Self::Spinner { .. } | Self::Unknown => [None, None],
        };
        texts.into_iter().flatten()
    }
}

/// What a button does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WidgetPress {
    /// Puts `text` in the message field, as if it had been pasted.
    Fill { text: String },
    /// Asks the widget, with [`PressWidget`](super::connection::PressWidget).
    Press { id: String },
    /// Something that this version does not know.
    #[serde(other)]
    Unknown,
}

/// What a widget shows now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ShownWidget {
    /// Its name, which stands at the right end of its line.
    pub name: String,
    /// Where its line stands. Lines in the same place stand in the order of the list.
    pub place: WidgetPlace,
    /// The rows of its line. Empty for a widget that shows none now.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub line: Vec<WidgetRow>,
    /// What it shows beside the model. Empty for one that shows nothing there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entry: WidgetRow,
    /// Its page, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<WidgetTab>,
}

/// The page of a widget, for a surface that has it beside the conversation. What is on it is
/// read with [`ReadWidgetPage`](super::connection::ReadWidgetPage).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WidgetTab {
    pub title: String,
    /// The slash command that opens it.
    pub command: String,
    /// Another number whenever something else is on it.
    pub version: u64,
}

impl WidgetTab {
    #[must_use]
    pub fn new(title: impl Into<String>, command: impl Into<String>, version: u64) -> Self {
        Self {
            title: title.into(),
            command: command.into(),
            version,
        }
    }
}

/// What is on the page of a widget.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WidgetPage {
    /// One line about all of it. It can be empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    pub rows: Vec<WidgetPageRow>,
}

impl WidgetPage {
    #[must_use]
    pub fn new(summary: impl Into<String>, rows: Vec<WidgetPageRow>) -> Self {
        Self {
            summary: summary.into(),
            rows,
        }
    }

    /// Every text on it that the widget wrote.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let pieces = self.rows.iter_mut().flat_map(|row| {
            let rows = row.row.iter_mut().chain(row.detail.iter_mut().flatten());
            rows.chain(&mut row.button)
        });
        [&mut self.summary]
            .into_iter()
            .chain(pieces.flat_map(WidgetPiece::texts_mut))
    }
}

/// A row of a widget's page that can be selected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WidgetPageRow {
    pub id: String,
    pub row: WidgetRow,
    /// What there is to read while it is selected.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detail: Vec<WidgetRow>,
    /// The button that belongs to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button: Option<WidgetPiece>,
}

impl WidgetPageRow {
    #[must_use]
    pub fn new(id: impl Into<String>, row: WidgetRow) -> Self {
        Self {
            id: id.into(),
            row,
            detail: Vec::new(),
            button: None,
        }
    }

    with_fields!(
        with_detail => detail: Vec<WidgetRow>,
        with_button => button: Option<WidgetPiece>,
    );
}

impl ShownWidget {
    #[must_use]
    pub fn new(name: impl Into<String>, place: WidgetPlace) -> Self {
        Self {
            name: name.into(),
            place,
            line: Vec::new(),
            entry: Vec::new(),
            page: None,
        }
    }

    with_fields!(
        with_line => line: Vec<WidgetRow>,
        with_entry => entry: WidgetRow,
        with_page => page: Option<WidgetTab>,
    );

    /// Every text in it that the widget wrote.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let pieces = self.line.iter_mut().flatten().chain(&mut self.entry);
        pieces.flat_map(WidgetPiece::texts_mut)
    }
}

/// What a widget answers when its button was pressed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WidgetAnswer {
    /// What to tell the person, on one line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// What to put in the message field, as if it had been pasted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
}

impl WidgetAnswer {
    with_fields!(
        with_text => text: Option<String>,
        with_fill => fill: Option<String>,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_piece_that_is_not_known_is_kept_out_of_the_way() {
        let row = r#"[{"kind":"hologram","depth":3},{"kind":"text","text":"up","color":"green"}]"#;
        let row: WidgetRow = serde_json::from_str(row).unwrap();
        assert_eq!(
            row,
            [
                WidgetPiece::Unknown,
                WidgetPiece::text("up", Some(WidgetColor::Green))
            ]
        );
    }

    #[test]
    fn every_text_that_a_widget_wrote_is_reached() {
        let button = |does| WidgetPiece::Button {
            label: "x".to_owned(),
            does,
        };
        let fill = WidgetPress::Fill {
            text: "x".to_owned(),
        };
        let press = WidgetPress::Press { id: "x".to_owned() };
        let mut shown = ShownWidget::new("x", WidgetPlace::Top)
            .with_line(vec![vec![WidgetPiece::text("x", None), button(fill)]])
            .with_entry(vec![button(press)]);
        for text in shown.texts_mut() {
            *text = "-".to_owned();
        }
        let said = serde_json::to_string(&shown).unwrap();
        // The name of the widget and the id of a button are what they are found by.
        assert_eq!(said.matches("\"x\"").count(), 2, "{said}");
        assert_eq!(said.matches("\"-\"").count(), 4, "{said}");

        let row = WidgetPageRow::new("id", vec![WidgetPiece::text("x", None)])
            .with_detail(vec![vec![WidgetPiece::text("x", None)]])
            .with_button(Some(WidgetPiece::text("x", None)));
        let mut page = WidgetPage::new("x", vec![row]);
        for text in page.texts_mut() {
            *text = "-".to_owned();
        }
        let said = serde_json::to_string(&page).unwrap();
        assert_eq!(said.matches("\"-\"").count(), 4, "{said}");
    }
}
