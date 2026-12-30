//! The types of inputs and results, and the values that they take.

use serde::{Deserialize, Serialize};
use serde_json::Map;

use crate::words::{is_name, listed, nearest};

/// The most bytes of one text.
pub(crate) const TEXT_MAX: usize = 64 * 1024;

/// The most entries of a list, and the most bytes of all of them.
pub(crate) const LIST_MAX: usize = 1_000;
pub(crate) const LIST_BYTES: usize = 256 * 1024;

/// The most choices, and the most characters of one.
const CHOICES_MAX: usize = 20;
const CHOICE_CHARS: usize = 40;

/// What a value has to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    /// Any text.
    Text,
    /// The path of a file.
    File,
    /// The path of a PNG, JPEG, GIF, or WebP.
    Image,
    /// A finite number.
    Number,
    /// `yes` or `no`.
    YesNo,
    /// One of these, as the file writes them.
    OneOf(Vec<String>),
    /// Texts.
    List,
    /// Entries that each have these fields.
    ListOf(Vec<Field>),
}

/// A name with the type of what stands behind it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    /// What it is called.
    pub name: String,
    /// What it has to be.
    pub ty: Type,
}

/// A value that has the type it was read for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Value {
    /// A text.
    Text(String),
    /// One of the choices that the file has, as it writes them.
    Choice(String),
    /// The path of a file.
    File(String),
    /// The path of an image.
    Image(String),
    /// A number.
    Number(f64),
    /// `yes` is true.
    YesNo(bool),
    /// The entries of a list.
    List(Vec<String>),
    /// The entries of a list with fields, in the order that the type has them.
    ListOf(Vec<Vec<(String, Value)>>),
}

impl Value {
    /// The value as text, with an entry of a list on each line.
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Self::Text(text) | Self::Choice(text) | Self::File(text) | Self::Image(text) => {
                text.clone()
            }
            Self::Number(number) => number.to_string(),
            Self::YesNo(yes) => if *yes { "yes" } else { "no" }.to_owned(),
            Self::List(_) | Self::ListOf(_) => self.entries().join("\n"),
        }
    }

    /// Whether it is the path of a file or an image.
    #[must_use]
    pub fn is_file(&self) -> bool {
        matches!(self, Self::File(_) | Self::Image(_))
    }

    /// The entries of a list, and the one text of anything else. An entry with fields is a
    /// JSON object.
    #[must_use]
    pub fn entries(&self) -> Vec<String> {
        match self {
            Self::List(entries) => entries.clone(),
            Self::ListOf(entries) => entries.iter().map(|entry| object(entry)).collect(),
            one => vec![one.text()],
        }
    }

    /// The value as JSON.
    #[must_use]
    pub fn json(&self) -> serde_json::Value {
        let fields = |entry: &Vec<(String, Self)>| {
            entry
                .iter()
                .map(|(name, value)| (name.clone(), value.json()))
                .collect::<Map<_, _>>()
        };
        match self {
            Self::Text(text) | Self::Choice(text) | Self::File(text) | Self::Image(text) => {
                text.as_str().into()
            }
            // A whole number is written as one.
            #[allow(clippy::cast_possible_truncation)]
            Self::Number(number) if number.fract() == 0.0 && number.abs() < 1e15 => {
                (*number as i64).into()
            }
            Self::Number(number) => (*number).into(),
            Self::YesNo(yes) => (*yes).into(),
            Self::List(entries) => entries.clone().into(),
            Self::ListOf(entries) => entries.iter().map(fields).collect(),
        }
    }
}

/// An entry with fields as a JSON object.
pub(crate) fn object(entry: &[(String, Value)]) -> String {
    let fields = entry
        .iter()
        .map(|(name, value)| (name.clone(), value.json()));
    serde_json::Value::Object(fields.collect()).to_string()
}

impl std::fmt::Display for Type {
    /// As the file writes it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text => f.write_str("text"),
            Self::File => f.write_str("file"),
            Self::Image => f.write_str("image"),
            Self::Number => f.write_str("number"),
            Self::YesNo => f.write_str("yes/no"),
            Self::OneOf(choices) => write!(f, "one of {}", choices.join(", ")),
            Self::List => f.write_str("list"),
            Self::ListOf(fields) => {
                let fields = fields.iter().map(|field| match &field.ty {
                    Self::Text => field.name.clone(),
                    ty => format!("{} ({ty})", field.name),
                });
                write!(f, "list of {}", fields.collect::<Vec<_>>().join(", "))
            }
        }
    }
}

impl Type {
    /// Read a type as the file writes it.
    ///
    /// # Errors
    ///
    /// Says what is wrong with it, as a phrase.
    pub(crate) fn read(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if let Some(choices) = text.strip_prefix("one of ") {
            return Self::choices(choices);
        }
        if let Some(fields) = text.strip_prefix("list of ") {
            return Self::fields(fields);
        }
        match text {
            "text" => Ok(Self::Text),
            "number" => Ok(Self::Number),
            "yes/no" => Ok(Self::YesNo),
            "list" => Ok(Self::List),
            "file" => Ok(Self::File),
            "image" => Ok(Self::Image),
            _ => {
                let known = [
                    "text", "file", "image", "number", "yes/no", "one of", "list", "list of",
                ];
                let meant = nearest(text, known).map(|name| format!("; did you mean `{name}`?"));
                Err(format!(
                    "`{text}` is not a type{}",
                    meant.unwrap_or_else(|| {
                        "; the types are text, file, image, number, yes/no, one of ..., list, and list of ..."
                            .to_owned()
                    })
                ))
            }
        }
    }

    fn choices(text: &str) -> Result<Self, String> {
        let choices: Vec<String> = text.split(',').map(|c| c.trim().to_owned()).collect();
        if !(2..=CHOICES_MAX).contains(&choices.len()) {
            return Err(format!("`one of` needs 2 to {CHOICES_MAX} choices"));
        }
        for (at, choice) in choices.iter().enumerate() {
            let fits = !choice.is_empty()
                && choice.chars().count() <= CHOICE_CHARS
                && !choice.starts_with('-')
                && choice
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == ' ' || c == '-');
            if !fits {
                return Err(format!(
                    "the choice `{choice}` has to be 1 to {CHOICE_CHARS} letters, digits, spaces, \
                     and `-`, and cannot begin with `-`"
                ));
            }
            let same = |other: &String| other.to_lowercase() == choice.to_lowercase();
            if choices[..at].iter().any(same) {
                return Err(format!("the choice `{choice}` is there twice"));
            }
        }
        Ok(Self::OneOf(choices))
    }

    fn fields(text: &str) -> Result<Self, String> {
        let fields = named(text)?;
        for field in &fields {
            let name = &field.name;
            match field.ty {
                Self::List | Self::ListOf(_) => {
                    return Err(format!(
                        "the field `{name}` cannot be a list, because it is inside one"
                    ));
                }
                Self::File | Self::Image => {
                    return Err(format!(
                        "the field `{name}` cannot be {}; a step gives one as a result of its own",
                        field.ty.wanted()
                    ));
                }
                _ => {}
            }
        }
        Ok(Self::ListOf(fields))
    }

    /// What this type is called in an error.
    pub(crate) fn wanted(&self) -> String {
        match self {
            Self::Text => "a text".to_owned(),
            Self::File => "a file".to_owned(),
            Self::Image => "an image".to_owned(),
            Self::Number => "a number".to_owned(),
            Self::YesNo => "yes or no".to_owned(),
            Self::OneOf(choices) => format!("one of {}", choices.join(", ")),
            Self::List => "a list".to_owned(),
            Self::ListOf(fields) => {
                let names: Vec<_> = fields.iter().map(|field| field.name.as_str()).collect();
                format!("a list of {}", names.join(", "))
            }
        }
    }

    /// Whether it is the path of something.
    pub(crate) fn is_file(&self) -> bool {
        matches!(self, Self::File | Self::Image)
    }

    /// Whether it has entries.
    pub(crate) fn is_list(&self) -> bool {
        matches!(self, Self::List | Self::ListOf(_))
    }

    /// Read a value from what somebody wrote for it. Every text in `given` is one entry of a
    /// list, and any other type takes exactly one.
    ///
    /// # Errors
    ///
    /// Completes "`score` ...".
    pub fn value(&self, given: &[String]) -> Result<Value, String> {
        match self {
            Self::List => {
                within(given.len(), given.iter().map(String::len).sum())?;
                Ok(Value::List(given.to_vec()))
            }
            Self::ListOf(fields) => {
                within(given.len(), given.iter().map(String::len).sum())?;
                let entries = given.iter().map(|entry| record(fields, entry));
                Ok(Value::ListOf(entries.collect::<Result<_, _>>()?))
            }
            _ => match given {
                [one] => self.single(one),
                _ => Err(format!(
                    "was given {} times and takes one value",
                    given.len()
                )),
            },
        }
    }

    /// Read a value that a file has on one line, where commas part the entries of a list.
    ///
    /// # Errors
    ///
    /// Completes "`score` ...".
    pub(crate) fn written(&self, text: &str) -> Result<Value, String> {
        if self.is_list() {
            let entries = text.split(',').map(|entry| entry.trim().to_owned());
            return self.value(&entries.collect::<Vec<_>>());
        }
        self.value(&[text.to_owned()])
    }

    fn single(&self, text: &str) -> Result<Value, String> {
        let refused = || format!("has to be {}, not \"{}\"", self.wanted(), short(text));
        match self {
            Self::Text if text.len() > TEXT_MAX => Err(format!(
                "has {} bytes, and a text can have {TEXT_MAX}",
                text.len()
            )),
            Self::Text => Ok(Value::Text(text.to_owned())),
            Self::File | Self::Image if text.trim().is_empty() || text.contains(['\n', '\0']) => {
                Err(refused())
            }
            Self::File => Ok(Value::File(text.to_owned())),
            Self::Image => Ok(Value::Image(text.to_owned())),
            Self::Number => match text.trim().parse::<f64>() {
                Ok(number) if number.is_finite() => Ok(Value::Number(number)),
                _ => Err(refused()),
            },
            Self::YesNo => match text.trim().to_lowercase().as_str() {
                "yes" => Ok(Value::YesNo(true)),
                "no" => Ok(Value::YesNo(false)),
                _ => Err(refused()),
            },
            Self::OneOf(choices) => {
                let given = text.trim().to_lowercase();
                let chosen = choices.iter().find(|c| c.to_lowercase() == given);
                chosen.cloned().map(Value::Choice).ok_or_else(refused)
            }
            Self::List | Self::ListOf(_) => Err(refused()),
        }
    }
}

/// Read what a step gives, or the fields of an entry: `name (type), name (type)`, where one
/// without a type is a text.
///
/// # Errors
///
/// Says what is wrong, as a phrase.
pub(crate) fn named(text: &str) -> Result<Vec<Field>, String> {
    let parts = listed(text).ok_or("a parenthesis has no partner")?;
    let mut fields: Vec<Field> = Vec::new();
    for part in parts {
        let (name, ty) = match part.split_once('(') {
            Some((name, rest)) => {
                let inside = rest
                    .strip_suffix(')')
                    .ok_or_else(|| format!("nothing can follow the type in `{part}`"))?;
                (name.trim(), Type::read(inside)?)
            }
            None => (part, Type::Text),
        };
        if !is_name(name) {
            return Err(format!(
                "`{name}` cannot be a name; use lowercase letters, digits, and `_`"
            ));
        }
        if fields.iter().any(|field| field.name == name) {
            return Err(format!("`{name}` is there twice"));
        }
        fields.push(Field {
            name: name.to_owned(),
            ty,
        });
    }
    Ok(fields)
}

fn within(entries: usize, bytes: usize) -> Result<(), String> {
    if entries > LIST_MAX {
        return Err(format!(
            "has {entries} entries, and a list can have {LIST_MAX}"
        ));
    }
    if bytes > LIST_BYTES {
        return Err(format!(
            "has {bytes} bytes, and a list can have {LIST_BYTES}"
        ));
    }
    Ok(())
}

/// One entry with fields, from the JSON object that it is handed over as.
fn record(fields: &[Field], entry: &str) -> Result<Vec<(String, Value)>, String> {
    let object: Map<String, serde_json::Value> = serde_json::from_str(entry).map_err(|_| {
        format!(
            "needs a JSON object for each entry, not \"{}\"",
            short(entry)
        )
    })?;
    if let Some(name) = object
        .keys()
        .find(|name| !fields.iter().any(|field| field.name == **name))
    {
        let known: Vec<_> = fields.iter().map(|field| field.name.as_str()).collect();
        return Err(format!(
            "has an entry with `{name}`, and its fields are {}",
            known.join(", ")
        ));
    }
    let read = |field: &Field| {
        let text = match object.get(&field.name) {
            Some(serde_json::Value::String(text)) => text.clone(),
            Some(serde_json::Value::Bool(yes)) => if *yes { "yes" } else { "no" }.to_owned(),
            Some(serde_json::Value::Number(number)) => number.to_string(),
            Some(_) => {
                return Err(format!(
                    "has an entry whose `{}` is not a value",
                    field.name
                ));
            }
            None => return Err(format!("has an entry without `{}`", field.name)),
        };
        let value = field.ty.single(&text);
        value
            .map(|value| (field.name.clone(), value))
            .map_err(|why| format!("has an entry whose `{}` {why}", field.name))
    };
    fields.iter().map(read).collect()
}

/// `text` as an error shows it.
pub(crate) fn short(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(60) {
        Some((at, _)) => format!("{}...", &line[..at]),
        None => line,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn given(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| (*text).to_owned()).collect()
    }

    #[test]
    fn a_type_reads_as_the_file_writes_it() {
        assert_eq!(Type::read("yes/no"), Ok(Type::YesNo));
        assert_eq!(
            Type::read("one of bug, new feature"),
            Ok(Type::OneOf(given(&["bug", "new feature"])))
        );
        let Ok(Type::ListOf(fields)) = Type::read("list of title, risk (one of low, high)") else {
            panic!("a list with fields");
        };
        assert_eq!(fields[0].ty, Type::Text);
        assert_eq!(fields[1].ty, Type::OneOf(given(&["low", "high"])));
    }

    #[test]
    fn a_type_that_cannot_be_says_why() {
        for (text, why) in [
            ("nummber", "did you mean `number`"),
            ("object", "the types are"),
            ("one of bug", "2 to 20 choices"),
            ("one of bug, Bug", "is there twice"),
            ("one of -a, b", "cannot begin with"),
            ("list of notes (list)", "cannot be a list"),
            ("list of Title", "cannot be a name"),
            ("list of shot (image)", "cannot be an image"),
            ("list of plan (file)", "gives one as a result of its own"),
        ] {
            let error = Type::read(text).expect_err(text);
            assert!(error.contains(why), "{text}: {error}");
        }
    }

    #[test]
    fn a_choice_takes_any_case_and_is_kept_as_the_file_has_it() {
        let kind = Type::read("one of bug, New feature").expect("a type");
        assert_eq!(
            kind.value(&given(&["new FEATURE"])),
            Ok(Value::Choice("New feature".to_owned()))
        );
        let error = kind.value(&given(&["question"])).expect_err("not a choice");
        assert_eq!(error, "has to be one of bug, New feature, not \"question\"");
    }

    #[test]
    fn a_number_is_finite_and_given_once() {
        assert_eq!(Type::Number.value(&given(&["0.5"])), Ok(Value::Number(0.5)));
        for wrong in ["two", "inf", "NaN", ""] {
            assert!(Type::Number.value(&given(&[wrong])).is_err(), "{wrong}");
        }
        let twice = Type::Number.value(&given(&["1", "2"]));
        assert_eq!(
            twice,
            Err("was given 2 times and takes one value".to_owned())
        );
    }

    #[test]
    fn a_list_can_be_empty_and_has_limits() {
        assert_eq!(Type::List.value(&[]), Ok(Value::List(Vec::new())));
        let many = vec!["a".to_owned(); LIST_MAX + 1];
        assert!(
            Type::List
                .value(&many)
                .expect_err("too many")
                .contains("1001")
        );
        let large = vec!["a".repeat(TEXT_MAX); 5];
        assert!(
            Type::List
                .value(&large)
                .expect_err("too large")
                .contains("bytes")
        );
        let text = Type::Text.value(&["a".repeat(TEXT_MAX + 1)]);
        assert!(text.expect_err("too long").contains("65537 bytes"));
    }

    #[test]
    fn an_entry_with_fields_is_a_json_object() {
        let tasks = Type::read("list of title, size (number), urgent (yes/no)").expect("a type");
        let entry = r#"{"urgent": true, "size": 2, "title": "Add the page"}"#;
        let Ok(Value::ListOf(entries)) = tasks.value(&given(&[entry])) else {
            panic!("one entry");
        };
        assert_eq!(entries[0][0].1, Value::Text("Add the page".to_owned()));
        assert_eq!(entries[0][1].1, Value::Number(2.0));
        assert_eq!(entries[0][2].1, Value::YesNo(true));
        for (entry, why) in [
            ("Add the page", "a JSON object"),
            (r#"{"title": "a", "size": 1}"#, "without `urgent`"),
            (
                r#"{"title": "a", "size": "big", "urgent": "no"}"#,
                "whose `size` has to be",
            ),
            (r#"{"titel": "a"}"#, "with `titel`"),
            (
                r#"{"title": [], "size": 1, "urgent": "no"}"#,
                "whose `title` is not a value",
            ),
        ] {
            let error = tasks.value(&given(&[entry])).expect_err(entry);
            assert!(error.contains(why), "{entry}: {error}");
        }
    }
}
