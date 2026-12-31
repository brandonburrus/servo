//! What a person can do on a page, beyond looking at it.
//!
//! A command shows a page with
//! [`FrontendServices::open_page`](crate::FrontendServices::open_page) and goes on running
//! while it is up. The page names what can be done on it as [`PageAction`]s, the surface
//! teaches their keys, and the command hears which one was taken through [`OpenPage`]. It
//! can ask something on the page, and show it anew when what it is about has changed.
//!
//! What keys move, open, and go back belongs to the surface. Everything here is plain data
//! but for a [`PagePreview`], so a surface in another process does the same.

use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::browser::BrowserCell;
use crate::frontend::{Page, PagePart, PromptAdornmentSpan};
use crate::protocol::QuestionPage;
use crate::theme::Role;

/// One thing that can be done to a row, or on a page.
///
/// Those of a page are in [`Browser::actions`](crate::Browser::actions) and those of a row
/// in [`BrowserRow::actions`](crate::BrowserRow::actions).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PageAction {
    /// What [`PageAct::action`] calls it.
    pub id: String,
    /// The key that does it. One without a key is only in the list of all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<PageKey>,
    /// What it does, in a word or two, such as `Stop`.
    pub label: String,
    /// Whether it says yes to what the row's details say, so that the surface does it only
    /// while the end of them is on screen.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_first: bool,
    /// Whether it lets something in or run, so that its key has to be pressed: a click on
    /// the word for it does nothing. With `read_first` that is so anyway.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub key_only: bool,
}

impl PageAction {
    #[must_use]
    pub fn new(id: impl Into<String>, key: Option<PageKey>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            key,
            label: label.into(),
            read_first: false,
            key_only: false,
        }
    }

    with_fields!(with_read_first => read_first: bool, with_key_only => key_only: bool);
}

/// A key that does a [`PageAction`].
///
/// A row's action comes before one of the page with the same key, and either comes before
/// what the surface does with a letter. The surface keeps `j`, `k`, `g` and `/`, and
/// `Ctrl` with `C` and `K`: an action that asks for one of those has no key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PageKey {
    /// Where there is no room for a row's details beside it, the first press shows them
    /// and the next one does this. A row that others are within is gone into instead.
    Enter,
    /// The letter itself, without `Ctrl`.
    Letter(char),
    /// The letter with `Ctrl`.
    Ctrl(char),
}

/// What a person did on a page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PageAct {
    /// The [`PageAction::id`].
    pub action: String,
    /// The [`BrowserRow::id`](crate::BrowserRow::id) of each row it is done to. For an
    /// action of the page it is the row the person was on, if any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<String>,
    /// What they wrote, on a page that has a box for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl PageAct {
    #[must_use]
    pub fn new(action: impl Into<String>, rows: Vec<String>) -> Self {
        Self {
            action: action.into(),
            rows,
            text: None,
        }
    }

    with_fields!(with_text => text: Option<String>);

    /// The first row it is done to.
    #[must_use]
    pub fn row(&self) -> Option<&str> {
        self.rows.first().map(String::as_str)
    }
}

/// Something to ask on a page.
///
/// With no title it is a small list beside the row the person is on, with one it is a box
/// over the page, and with a [`path`](Self::path) it has the whole page, as one step of
/// several. It has a field to type in, choices, or both, which answer it either way. With
/// a [`form`](Self::form) it has that instead.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PageQuestion {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// What there is to know before answering.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub text: Vec<PagePart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<PageField>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<PageChoice>,
    /// The choice it opens on.
    #[serde(default)]
    pub start: usize,
    /// The way to this step, such as `Permissions`, `Rules`, `Add a rule`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path: Vec<String>,
    /// Why the last answer was not taken. To refuse one is to ask again with this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// What answering does, in a word, such as `Save`. The surface has its own when there
    /// is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verb: Option<String>,
    /// Several things to set at once, which [`PageAnswer::Filled`] answers. It has the whole
    /// page, so the question has a [`path`](Self::path).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<PageForm>,
    /// What has to be read first. The question is then this with its choices, the last of
    /// which changes nothing, and it uses none of the other fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Box<QuestionPage>>,
    /// A code that the person takes somewhere else, under the text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<PageCode>,
    /// What goes on while the question is up and can end it, in a line under the choices.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waits: Vec<PromptAdornmentSpan>,
}

impl PageQuestion {
    /// A question called `title`, which may be empty.
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_text => text: Vec<PagePart>,
        with_field => field: Option<PageField>,
        with_choices => choices: Vec<PageChoice>,
        with_start => start: usize,
        with_path => path: Vec<String>,
        with_error => error: Option<String>,
        with_verb => verb: Option<String>,
        with_form => form: Option<PageForm>,
        with_page => page: Option<Box<QuestionPage>>,
        with_code => code: Option<PageCode>,
        with_waits => waits: Vec<PromptAdornmentSpan>,
    );
}

/// A code for the person to enter somewhere else, such as on a web page.
///
/// The surface puts it on the clipboard once it shows it, says so beside it, and does it
/// again when the person clicks on it. So it is never a secret.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PageCode {
    pub text: String,
    /// What there is to know of it, under it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub under: Vec<PagePart>,
}

impl PageCode {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            under: Vec::new(),
        }
    }

    with_fields!(with_under => under: Vec<PagePart>);
}

/// Things to pick, and settings: lines to type in, some to turn on or off, and one with
/// several values.
///
/// With both, the settings stand beside what is picked, or behind it where there is no room.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PageForm {
    /// What can be picked, any number of them but one at least. Empty for settings alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<FormItem>,
    /// Lines to type in, which stand before the other settings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FormField>,
    /// The line it opens on, by its place in `fields`. An [`error`](PageQuestion::error) of
    /// the question is said under it.
    #[serde(default)]
    pub field: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub switches: Vec<FormSwitch>,
    /// What the values of [`levels`](Self::levels) are of, such as `Merge`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub level_name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub levels: Vec<FormLevel>,
    /// The value it opens on, by its place in `levels`.
    #[serde(default)]
    pub level: usize,
    /// What there is to know of the settings, when they are beside something to pick.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

impl PageForm {
    /// A form of settings.
    #[must_use]
    pub fn new(switches: Vec<FormSwitch>) -> Self {
        Self {
            switches,
            ..Self::default()
        }
    }

    /// Have one more setting, called `name`, with these values, and start on `level`.
    #[must_use]
    pub fn with_levels(
        mut self,
        name: impl Into<String>,
        levels: Vec<FormLevel>,
        level: usize,
    ) -> Self {
        self.level_name = name.into();
        self.levels = levels;
        self.level = level;
        self
    }

    with_fields!(
        with_items => items: Vec<FormItem>,
        with_fields => fields: Vec<FormField>,
        with_field => field: usize,
        with_note => note: String,
    );
}

/// One of several lines to type in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FormField {
    pub name: String,
    /// What it holds to begin with.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// What there is to know of it, while the person is on it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
    /// What could be typed, shown while it is empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub example: String,
    /// Whether something has to be typed, which it says while it is empty.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needed: bool,
}

impl FormField {
    #[must_use]
    pub fn new(name: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            text: text.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_hint => hint: String,
        with_example => example: String,
        with_needed => needed: bool,
    );
}

/// One thing to pick.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FormItem {
    /// What it is called for short, such as `#312`.
    pub name: BrowserCell,
    pub text: String,
    /// What else there is to know, at the end of its line where there is room.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub picked: bool,
}

impl FormItem {
    #[must_use]
    pub fn new(name: BrowserCell, text: impl Into<String>) -> Self {
        Self {
            name,
            text: text.into(),
            note: String::new(),
            picked: false,
        }
    }

    with_fields!(
        with_note => note: String,
        with_picked => picked: bool,
    );
}

/// A setting that is on or off.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FormSwitch {
    pub label: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on: bool,
    /// The switch before it that it is part of, by its place. It does nothing while that
    /// one is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub under: Option<usize>,
}

impl FormSwitch {
    #[must_use]
    pub fn new(label: impl Into<String>, on: bool) -> Self {
        Self {
            label: label.into(),
            on,
            under: None,
        }
    }

    with_fields!(with_under => under: Option<usize>);
}

/// One value of a setting that has several.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FormLevel {
    pub label: String,
    pub tone: Role,
    /// What it means.
    pub note: String,
    /// What is said after that while the switches at `while_on` are on.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub also: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub while_on: Vec<usize>,
}

impl FormLevel {
    #[must_use]
    pub fn new(label: impl Into<String>, tone: Role, note: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            tone,
            note: note.into(),
            also: String::new(),
            while_on: Vec::new(),
        }
    }

    /// Say `also` after the note while the switches at `while_on` are on.
    #[must_use]
    pub fn with_also(mut self, also: impl Into<String>, while_on: Vec<usize>) -> Self {
        self.also = also.into();
        self.while_on = while_on;
        self
    }
}

/// What a [`PageForm`] was left with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PageFilled {
    /// The items that are picked, by their places.
    #[serde(default)]
    pub picked: Vec<usize>,
    /// Whether each switch is on. One whose own switch is off is off.
    #[serde(default)]
    pub on: Vec<bool>,
    /// The value that is chosen, by its place.
    #[serde(default)]
    pub level: usize,
    /// What each line holds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub typed: Vec<String>,
}

impl PageFilled {
    #[must_use]
    pub fn new(picked: Vec<usize>, on: Vec<bool>, level: usize) -> Self {
        Self {
            picked,
            on,
            level,
            typed: Vec::new(),
        }
    }

    with_fields!(with_typed => typed: Vec<String>);
}

/// A place to type in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PageField {
    /// What it holds to begin with.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// What it says while it is empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
    /// Whether what is typed is not to be shown.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
    /// Whether it takes several lines. A terminal opens the person's own editor on it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lines: bool,
    /// What to show under it as it is typed in.
    #[serde(skip)]
    pub preview: Option<PagePreview>,
}

impl PageField {
    /// A field that holds `text`.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_hint => hint: String,
        with_secret => secret: bool,
        with_lines => lines: bool,
        with_preview => preview: Option<PagePreview>,
    );
}

/// Says what a typed text comes to, before it is an answer.
///
/// It can take as long as reading a file does, so a surface asks away from the thread that
/// draws, and may skip a text that another was typed after.
#[derive(Clone)]
pub struct PagePreview {
    says: Arc<Says>,
}

type Says = dyn Fn(&str) -> Vec<PagePart> + Send + Sync;

impl PagePreview {
    #[must_use]
    pub fn new(says: impl Fn(&str) -> Vec<PagePart> + Send + Sync + 'static) -> Self {
        Self {
            says: Arc::new(says),
        }
    }

    /// What `text` comes to.
    #[must_use]
    pub fn read(&self, text: &str) -> Vec<PagePart> {
        (self.says)(text)
    }
}

impl fmt::Debug for PagePreview {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PagePreview")
    }
}

/// The same preview, and not only one that would say the same.
impl PartialEq for PagePreview {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.says, &other.says)
    }
}

impl Eq for PagePreview {}

/// One answer to choose.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PageChoice {
    /// What an app knows this answer by, for one that it gives itself. The label is only for a person.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub label: String,
    /// What there is to know of it, beside it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// The `https` address that choosing it opens in the browser. The question stays up then,
    /// and the command hears nothing of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opens: Option<String>,
}

impl PageChoice {
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            id: String::new(),
            label: label.into(),
            note: String::new(),
            opens: None,
        }
    }

    with_fields!(
        with_id => id: String,
        with_note => note: String,
        with_opens => opens: Option<String>,
    );
}

/// The answer to a [`PageQuestion`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PageAnswer {
    /// The choice, by its place.
    Chosen(usize),
    /// What the field held, as typed. It can be empty.
    Typed(String),
    /// What the form was left with.
    Filled(PageFilled),
}

/// What was typed can be a key, so it is not printed.
impl fmt::Debug for PageAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Chosen(choice) => f.debug_tuple("Chosen").field(choice).finish(),
            Self::Typed(_) => f.write_str("Typed(..)"),
            Self::Filled(filled) => f.debug_tuple("Filled").field(filled).finish(),
        }
    }
}

/// A page that is up, for the command that shows it.
///
/// Dropping it closes the page. A second page opens on top of the first, which is there
/// again once the second is closed.
#[async_trait]
pub trait OpenPage: Send + Sync {
    /// The next thing the person does, or `None` once they have closed the page.
    ///
    /// The page takes no other action until this is called again, so that one that takes
    /// a while is not done twice. Nothing is lost when the future is dropped before it is
    /// done, so it can be raced with what the page is about.
    async fn next(&self) -> Option<PageAct>;

    /// Ask something on the page. `None` when the person went back, or closed the page.
    ///
    /// Asking again takes the place of a question that is still up.
    async fn ask(&self, question: PageQuestion) -> Option<PageAnswer>;

    /// Show `page` in place of what is up.
    ///
    /// The person stays on the row they were on, by [`BrowserRow::id`], wherever it is
    /// now, unless [`Browser::start`] names another than the first.
    ///
    /// [`BrowserRow::id`]: crate::BrowserRow::id
    /// [`Browser::start`]: crate::Browser::start
    fn show(&self, page: Page);

    /// Say `text` on the page, on one line, until the next key.
    fn say(&self, text: &str);
}

impl fmt::Debug for dyn OpenPage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenPage").finish_non_exhaustive()
    }
}
