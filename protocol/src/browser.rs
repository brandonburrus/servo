//! A page a person looks through: a list of rows in several views, with what is behind
//! the row they are on beside it.
//!
//! A command describes one with [`Browser`] and answers what is behind each row through
//! [`BrowserSource`], only when somebody looks. The description is plain data, so a
//! surface in another process draws the same page.

use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::frontend::PagePart;
use crate::page_actions::PageAction;
use crate::theme::Role;

/// What a [`PageContent::Browser`](crate::PageContent::Browser) lists.
///
/// Rows are named by their place in `rows` everywhere: in [`BrowserRow::under`], in
/// [`BrowserRow::within`], in a link, and to [`BrowserSource`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Browser {
    /// The ways to look at the rows. The person goes from one to the next, and starts on
    /// `view`.
    pub views: Vec<BrowserView>,
    /// What the cells of a row are, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<BrowserColumn>,
    pub rows: Vec<BrowserRow>,
    /// The row the page opens on.
    #[serde(default)]
    pub start: usize,
    /// The view the page opens on, by its place in `views`.
    #[serde(default)]
    pub view: usize,
    /// Whether it opens with what is behind that row on the whole page. When there is no other
    /// row, there is no list to go back to either.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open: bool,
    /// The workflow that the title of the page begins with, whose name is drawn in its color.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    /// What can be done on the page whatever row the person is on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PageAction>,
    /// What the page says while it has no rows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub empty: Vec<PagePart>,
    /// What the top edge says at its right while no row is open.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facts: Vec<BrowserCell>,
    /// Whether it is there only to ask on, and shows nothing itself. What was on screen
    /// before stays around what is asked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bare: bool,
}

impl Browser {
    #[must_use]
    pub fn new(
        views: Vec<BrowserView>,
        columns: Vec<BrowserColumn>,
        rows: Vec<BrowserRow>,
    ) -> Self {
        Self {
            views,
            columns,
            rows,
            start: 0,
            view: 0,
            open: false,
            workflow: None,
            actions: Vec::new(),
            empty: Vec::new(),
            facts: Vec::new(),
            bare: false,
        }
    }

    with_fields!(
        with_start => start: usize,
        with_view => view: usize,
        with_open => open: bool,
        with_workflow => workflow: Option<String>,
        with_actions => actions: Vec<PageAction>,
        with_empty => empty: Vec<PagePart>,
        with_facts => facts: Vec<BrowserCell>,
        with_bare => bare: bool,
    );
}

/// One way to look at the rows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BrowserView {
    pub name: String,
    /// The columns it shows, by their place in [`Browser::columns`]. A cell that is empty
    /// takes no room unless `headings` is set.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<usize>,
    /// Whether the columns stand under their names, each as wide as its widest cell.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub headings: bool,
    /// What the text of the rows is under, when they are a table that has the whole page.
    /// The cells then begin where their headings do, and what is behind a row takes the place
    /// of the table when the row is opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
    /// Whether it also lists the rows within other rows.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub within: bool,
    /// Whether a row says its [`BrowserRow::other`] text here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub other: bool,
}

impl BrowserView {
    /// The view `name`, which shows `columns`.
    #[must_use]
    pub fn new(name: impl Into<String>, columns: Vec<usize>) -> Self {
        Self {
            name: name.into(),
            columns,
            headings: false,
            table: None,
            within: false,
            other: false,
        }
    }

    with_fields!(
        with_headings => headings: bool,
        with_table => table: Option<String>,
        with_within => within: bool,
        with_other => other: bool,
    );
}

/// What one cell of each row is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BrowserColumn {
    pub name: String,
    /// What the rows are said to be when the person puts the highest
    /// [`BrowserCell::value`] of this column first, such as `Slowest`. They cannot when
    /// there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sorted: Option<String>,
    /// Whether a table goes without it when there is no room for all of them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
}

impl BrowserColumn {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            sorted: None,
            optional: false,
        }
    }

    with_fields!(
        with_sorted => sorted: Option<String>,
        with_optional => optional: bool,
    );
}

/// A few words in one colour.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BrowserCell {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    pub tone: Role,
    /// What the row is sorted by in this column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<u64>,
}

impl BrowserCell {
    #[must_use]
    pub fn new(text: impl Into<String>, tone: Role) -> Self {
        Self {
            text: text.into(),
            tone,
            value: None,
        }
    }

    with_fields!(with_value => value: Option<u64>);
}

/// A cell that says nothing.
impl Default for BrowserCell {
    fn default() -> Self {
        Self::new("", Role::Faint)
    }
}

/// How a row stands in the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BrowserRowKind {
    /// It stands for everything listed with it, such as a whole session. Not counted.
    Whole,
    /// The rows [`under`](BrowserRow::under) it belong to it. Not counted.
    Head,
    /// The name of the group of rows [`under`](BrowserRow::under) it, which is there while
    /// any of them is. The person goes past it, and it is not counted.
    Label,
    #[default]
    Item,
}

/// One row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BrowserRow {
    /// What stays the same when the page is shown anew and the row is somewhere else, and
    /// what [`PageAct::rows`](crate::PageAct::rows) calls it. No two rows share one, but
    /// any number can have none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(default)]
    pub kind: BrowserRowKind,
    /// What it says, on one line.
    pub text: String,
    /// The tone of `text`, here and wherever it is a title, for a name that is known by its
    /// color.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<Role>,
    /// Whether `text` ends in a number of its own, as `Test #2` does. Its `#` is drawn dim.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub numbered: bool,
    /// What it says in a view with [`BrowserView::other`], when that is something else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other: Option<String>,
    /// What it is called in the path to where the person is, when `text` is not it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What stands over the row's details, when `text` is not it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The sign in front of it, one cell wide.
    pub mark: BrowserCell,
    /// Whether what it says is in the background.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    /// Whether it is a thing of the past, such as a step the model is no longer sent. The
    /// text is in the background, and a line beside it joins it to the others like it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub faded: bool,
    /// When it was, as text beside its title.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub at: String,
    /// One per column. What is left out is empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cells: Vec<BrowserCell>,
    /// The views that list it.
    pub views: Vec<usize>,
    /// The [`Head`](BrowserRowKind::Head) or [`Label`](BrowserRowKind::Label) row it
    /// belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub under: Option<usize>,
    /// The row that is opened to see this one. Rows that are within none are what the page
    /// starts with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<usize>,
    /// What there is to read of it, the details first.
    pub sheets: Vec<Sheet>,
    /// For a [`Whole`](BrowserRowKind::Whole) row, what the top edge says beside the title.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facts: Vec<BrowserCell>,
    /// What can be done to it, the most likely first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PageAction>,
    /// Whether what is behind it grows, such as the output of what still runs. It opens at
    /// the end, and stays there when it is shown anew.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follow: bool,
}

impl BrowserRow {
    /// A row that says `text` behind `mark`, listed in `views`, with details to read.
    #[must_use]
    pub fn new(text: impl Into<String>, mark: BrowserCell, views: Vec<usize>) -> Self {
        Self {
            id: String::new(),
            kind: BrowserRowKind::Item,
            text: text.into(),
            tone: None,
            numbered: false,
            other: None,
            name: None,
            title: None,
            mark,
            quiet: false,
            faded: false,
            at: String::new(),
            cells: Vec::new(),
            views,
            under: None,
            within: None,
            sheets: vec![Sheet::Details],
            facts: Vec::new(),
            actions: Vec::new(),
            follow: false,
        }
    }

    with_fields!(
        with_id => id: String,
        with_kind => kind: BrowserRowKind,
        with_tone => tone: Option<Role>,
        with_numbered => numbered: bool,
        with_other => other: Option<String>,
        with_name => name: Option<String>,
        with_title => title: Option<String>,
        with_quiet => quiet: bool,
        with_faded => faded: bool,
        with_at => at: String,
        with_cells => cells: Vec<BrowserCell>,
        with_under => under: Option<usize>,
        with_within => within: Option<usize>,
        with_sheets => sheets: Vec<Sheet>,
        with_facts => facts: Vec<BrowserCell>,
        with_actions => actions: Vec<PageAction>,
        with_follow => follow: bool,
    );
}

/// One of the things there is to read of a row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Sheet {
    /// What it is, in words.
    #[default]
    Details,
    /// The records it was read from, as [`PagePart::Record`]s.
    Records,
    /// The request that went to the model for it.
    Request,
    /// The body of that request, exactly as it was sent.
    RequestBody,
    /// What a reviewer was sent about it.
    Review,
    /// The same, exactly as it is kept.
    ReviewBody,
    /// What has the whole page once the row is opened, when that is more than its details.
    Whole,
}

/// What answers for the rows of a [`Browser`].
///
/// Both can take as long as reading a file does, so a frontend asks away from the thread
/// that draws.
pub trait BrowserSource: Send + Sync + 'static {
    /// What `sheet` of `row` says.
    fn read(&self, row: usize, sheet: Sheet) -> Vec<PagePart>;

    /// The rows that say `text` anywhere, whatever its case, in ascending order.
    fn find(&self, text: &str) -> Vec<usize>;
}

/// The [`BrowserSource`] of one page.
#[derive(Clone)]
pub struct BrowserSheets {
    source: Arc<dyn BrowserSource>,
}

impl BrowserSheets {
    #[must_use]
    pub fn new(source: impl BrowserSource) -> Self {
        Self {
            source: Arc::new(source),
        }
    }

    #[must_use]
    pub fn read(&self, row: usize, sheet: Sheet) -> Vec<PagePart> {
        self.source.read(row, sheet)
    }

    #[must_use]
    pub fn find(&self, text: &str) -> Vec<usize> {
        self.source.find(text)
    }
}

impl fmt::Debug for BrowserSheets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BrowserSheets")
    }
}

/// The same source, and not only one that would answer the same.
impl PartialEq for BrowserSheets {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.source, &other.source)
    }
}

impl Eq for BrowserSheets {}
