//! Something long that the owner reads on the whole screen, writes notes on, and answers.

use serde::{Deserialize, Serialize};

use crate::protocol::{PlanItem, TaskChange};

/// What the owner reads, in tabs, with a box for their notes under it.
///
/// The notes are kept while they go from tab to tab. `Enter` turns the box into the answers,
/// with the notes below them. Without answers it sends the notes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
#[non_exhaustive]
pub struct QuestionReview {
    pub tabs: Vec<ReviewTab>,
    /// The tab that it opens on, counted from 0.
    #[serde(skip_serializing_if = "is_zero")]
    pub start: usize,
    /// What they wrote before and did not send.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub notes: String,
    /// What the empty notes box says.
    pub hint: String,
    /// What it says once they chose an answer that needs notes.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub wanted: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<ReviewChoice>,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(at: &usize) -> bool {
    *at == 0
}

impl QuestionReview {
    #[must_use]
    pub fn new(tabs: Vec<ReviewTab>, hint: impl Into<String>) -> Self {
        Self {
            tabs,
            hint: hint.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_start => start: usize,
        with_notes => notes: String,
        with_wanted => wanted: String,
        with_answers => answers: Vec<ReviewChoice>,
    );

    /// Every text in it, for what has to change each of them.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let Self {
            tabs,
            start: _,
            notes,
            hint,
            wanted,
            answers,
        } = self;
        [notes, hint, wanted]
            .into_iter()
            .chain(tabs.iter_mut().flat_map(ReviewTab::texts_mut))
            .chain(answers.iter_mut().flat_map(ReviewChoice::texts_mut))
    }
}

/// One part of a [`QuestionReview`], which keeps its place while another is shown.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReviewTab {
    /// Its name. For a file it is the name that links in other tabs have.
    pub name: String,
    /// What is said beside the name, dimmed, such as how many tasks there are.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// The end of that which deserves a second look.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub warns: String,
    pub parts: Vec<ReviewPart>,
}

impl ReviewTab {
    #[must_use]
    pub fn new(name: impl Into<String>, parts: Vec<ReviewPart>) -> Self {
        Self {
            name: name.into(),
            parts,
            ..Self::default()
        }
    }

    with_fields!(with_note => note: String, with_warns => warns: String);

    fn texts_mut(&mut self) -> Vec<&mut String> {
        let mut texts = vec![&mut self.name, &mut self.note, &mut self.warns];
        for part in &mut self.parts {
            part.texts_mut(&mut texts);
        }
        texts
    }
}

/// A part of what the owner reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ReviewPart {
    /// Markdown, drawn as a reply is. An image or a link that names another tab leads there.
    Markdown {
        text: String,
        /// Whether it is new or gone since the owner last answered.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        change: Option<TaskChange>,
    },
    /// Words of the owner or the model about the rest, under a title that stands out.
    Said {
        title: String,
        text: String,
    },
    /// A label for what follows, with what stands out at its end.
    Label {
        text: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        note: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        warns: String,
    },
    Tasks {
        tasks: Vec<PlanItem>,
    },
    /// Text exactly as it is.
    Code {
        text: String,
        /// The language that it is in, such as `sql`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
    },
    Picture {
        name: String,
        /// Where a surface on the same machine reads it. No command can change this file.
        path: std::path::PathBuf,
        /// In pixels, and 0 when that is not known.
        width: u32,
        height: u32,
        bytes: u64,
    },
    /// A dim line across.
    Rule,
    /// One that this build does not know.
    #[serde(other)]
    Unknown,
}

impl ReviewPart {
    #[must_use]
    pub fn markdown(text: impl Into<String>) -> Self {
        Self::Markdown {
            text: text.into(),
            change: None,
        }
    }

    fn texts_mut<'a>(&'a mut self, into: &mut Vec<&'a mut String>) {
        match self {
            Self::Markdown { text, .. } => into.push(text),
            Self::Said { title, text } => into.extend([title, text]),
            Self::Label { text, note, warns } => into.extend([text, note, warns]),
            Self::Tasks { tasks } => {
                for item in tasks {
                    item.texts_mut(into);
                }
            }
            Self::Code { text, language } => {
                into.push(text);
                into.extend(language);
            }
            Self::Picture { name, .. } => into.push(name),
            Self::Rule | Self::Unknown => {}
        }
    }
}

/// One way to answer a [`QuestionReview`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReviewChoice {
    /// What [`ReviewReply::answer`] calls it.
    pub id: String,
    pub label: String,
    /// What it does, while the owner is on it. `{x}` stands for what the [`ReviewField`] `x`
    /// comes to.
    pub says: String,
    /// Both of these once there are notes. The ones above when it says nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with_notes: Option<ReviewWords>,
    /// Whether it is no answer without notes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_notes: bool,
    /// What can be said about it first, which `Tab` opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more: Option<ReviewMore>,
    /// A line with a slash command that the surface runs once it gave this answer, for what
    /// takes a surface, such as opening a session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub then: Option<String>,
}

/// The words of a [`ReviewChoice`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReviewWords {
    pub label: String,
    pub says: String,
}

impl ReviewChoice {
    #[must_use]
    pub fn new(id: impl Into<String>, label: impl Into<String>, says: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            says: says.into(),
            ..Self::default()
        }
    }

    /// Say `label` and `says` once there are notes.
    #[must_use]
    pub fn once_noted(mut self, label: impl Into<String>, says: impl Into<String>) -> Self {
        self.with_notes = Some(ReviewWords {
            label: label.into(),
            says: says.into(),
        });
        self
    }

    with_fields!(
        with_needs_notes => needs_notes: bool,
        with_more => more: Option<ReviewMore>,
        with_then => then: Option<String>,
    );

    /// Its label and what it does, with notes or without, and with `given` for its fields.
    #[must_use]
    pub fn words(&self, noted: bool, given: &[(String, String)]) -> (&str, String) {
        let (label, says) = match self.with_notes.as_ref().filter(|_| noted) {
            Some(words) => (&words.label, &words.says),
            None => (&self.label, &self.says),
        };
        let mut says = says.clone();
        for field in self.more.iter().flat_map(|more| &more.fields) {
            let given = given.iter().find(|(id, _)| *id == field.id);
            let value = given.map_or(&field.value, |(_, value)| value).trim();
            // What stands apart in a list, such as a model and its effort.
            let value = &value.replace("  ", ", ");
            let becomes = match (&field.said, value.is_empty()) {
                (_, true) => String::new(),
                (Some(said), false) => said.replace("{}", value),
                (None, false) => value.to_owned(),
            };
            says = says.replace(&format!("{{{}}}", field.id), &becomes);
        }
        (label, says)
    }

    fn texts_mut(&mut self) -> Vec<&mut String> {
        let mut texts = vec![&mut self.label, &mut self.says];
        if let Some(words) = &mut self.with_notes {
            texts.extend([&mut words.label, &mut words.says]);
        }
        if let Some(more) = &mut self.more {
            texts.extend([&mut more.label, &mut more.title, &mut more.asks]);
            for field in &mut more.fields {
                texts.extend([&mut field.label, &mut field.value, &mut field.hint]);
                texts.extend(&mut field.said);
                texts.extend(&mut field.choices);
            }
        }
        texts
    }
}

/// What can be said about an answer before it is given.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReviewMore {
    /// What the key for it is called, such as `Model`.
    pub label: String,
    /// What it is titled once it is open.
    pub title: String,
    /// What is asked over its fields, when they don't say it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub asks: String,
    pub fields: Vec<ReviewField>,
}

impl ReviewMore {
    #[must_use]
    pub fn new(
        label: impl Into<String>,
        title: impl Into<String>,
        asks: impl Into<String>,
        fields: Vec<ReviewField>,
    ) -> Self {
        Self {
            label: label.into(),
            title: title.into(),
            asks: asks.into(),
            fields,
        }
    }
}

/// One thing to fill in, or to choose from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReviewField {
    /// What [`ReviewReply::given`] calls it.
    pub id: String,
    pub label: String,
    /// What it has when nothing is changed.
    pub value: String,
    /// What it says while it is empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
    /// How the answer's words name it, with `{}` for the value. The value alone without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
    /// The values that there are, when it is not typed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
}

impl ReviewField {
    #[must_use]
    pub fn new(id: impl Into<String>, label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            value: value.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_hint => hint: String,
        with_said => said: Option<String>,
        with_choices => choices: Vec<String>,
    );
}

/// What became of a [`QuestionReview`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReviewReply {
    /// The [`ReviewChoice::id`]. `None` when the owner closed it to answer later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// What they wrote, which is kept for the next time when there is no answer.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    /// The [`ReviewField`]s of the answer that they changed, each with its value.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub given: Vec<(String, String)>,
}

impl ReviewReply {
    /// Closed without an answer.
    #[must_use]
    pub fn later(notes: impl Into<String>) -> Self {
        Self {
            notes: notes.into(),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn new(answer: impl Into<String>, notes: impl Into<String>) -> Self {
        Self {
            answer: Some(answer.into()),
            ..Self::later(notes)
        }
    }

    with_fields!(with_given => given: Vec<(String, String)>);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_of_an_answer_follow_the_notes_and_its_fields() {
        let field = |id: &str, value: &str| ReviewField::new(id, id, value);
        let check = field("check", "").with_said(Some(", and until your check passes".to_owned()));
        let more = ReviewMore::new("Limits", "", "", vec![field("cost", "5.00"), check]);
        let answer = ReviewChoice::new("goal", "Run", "For ${cost}{check}.")
            .once_noted("Run with notes", "Reads them. For ${cost}{check}.")
            .with_more(Some(more));
        assert_eq!(answer.words(false, &[]), ("Run", "For $5.00.".to_owned()));
        let given =
            [("check", "make"), ("cost", "9")].map(|(id, value)| (id.to_owned(), value.to_owned()));
        assert_eq!(
            answer.words(true, &given),
            (
                "Run with notes",
                "Reads them. For $9, and until your check passes.".to_owned()
            )
        );
    }

    #[test]
    fn every_text_of_it_can_be_changed() {
        let secret = || "hunter2".to_owned();
        let task = crate::protocol::PlanTask::new("1", secret(), Default::default())
            .with_why(Some(secret()));
        let parts = vec![
            ReviewPart::markdown(secret()),
            ReviewPart::Tasks {
                tasks: vec![PlanItem::AnyOrder { tasks: vec![task] }],
            },
            ReviewPart::Code {
                text: secret(),
                language: None,
            },
        ];
        let field = ReviewField::new("x", secret(), secret()).with_choices(vec![secret()]);
        let more = ReviewMore::new(secret(), secret(), secret(), vec![field]);
        let answer = ReviewChoice::new("x", secret(), secret())
            .once_noted(secret(), secret())
            .with_more(Some(more));
        let mut review = QuestionReview::new(vec![ReviewTab::new(secret(), parts)], secret())
            .with_notes(secret())
            .with_answers(vec![answer]);
        review.texts_mut().for_each(String::clear);
        let left = serde_json::to_string(&review).unwrap();
        assert!(!left.contains("hunter2"), "{left}");
        let read: QuestionReview = serde_json::from_str(&left).unwrap();
        assert_eq!(read, review);
    }
}
