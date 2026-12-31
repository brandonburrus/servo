//! The YAML between two `---` lines at the top of a file, and the text after it.
//!
//! One reading for everybody: what an approval shows of a file is what the plugin then loads.

use serde_json::{Map, Value};

/// The fields that are always text for a person. Other tools take `description: Use when: ...`
/// and `argument-hint: [a] [b]` as they are written, and YAML does not.
const TEXTS: [&str; 3] = ["name", "description", "argument-hint"];

/// A file cut at its `---` lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FrontMatter<'a> {
    /// The lines between the marks. The first of them is line 2 of the file.
    pub yaml: &'a str,
    /// What follows the second mark.
    pub body: &'a str,
}

/// Cut `text` at its `---` lines. `None` when it does not begin with one.
///
/// # Errors
///
/// The second line is missing. The problem completes a sentence such as "`path` was skipped:
/// ...".
pub fn split(text: &str) -> Result<Option<FrontMatter<'_>>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let opening = lines.next().unwrap_or_default();
    if opening.trim_end() != "---" {
        return Ok(None);
    }
    let mut end = opening.len();
    for line in lines {
        if line.trim_end() == "---" {
            return Ok(Some(FrontMatter {
                yaml: &text[opening.len()..end],
                body: &text[end + line.len()..],
            }));
        }
        end += line.len();
    }
    Err("the frontmatter is not closed by a --- line".to_owned())
}

impl FrontMatter<'_> {
    /// The number of the line that the body begins on.
    #[must_use]
    pub fn body_line(&self) -> usize {
        self.yaml.lines().count() + 3
    }

    /// The fields. Nothing at all is an empty mapping.
    ///
    /// # Errors
    ///
    /// As for [`fields`].
    pub fn fields(&self) -> Result<Map<String, Value>, String> {
        fields(self.yaml)
    }
}

/// The fields of the mapping `yaml`.
///
/// The plain value of an `argument-hint`, and one of a `name` or a `description` that begins as
/// a list does, is the text as it is written. When the rest is no YAML, every plain value of
/// those three is, and it is read once more.
///
/// # Errors
///
/// It is not YAML or no mapping. The problem names the line and is one line long.
pub fn fields(yaml: &str) -> Result<Map<String, Value>, String> {
    let literal = quoted(yaml, |key, value| {
        key == "argument-hint" || value.starts_with(['[', '{'])
    });
    read(&literal).or_else(|problem| {
        read(&quoted(yaml, |_, _| true))
            .map_err(|_| format!("the frontmatter is not valid YAML: {problem}"))
    })
}

fn read(yaml: &str) -> Result<Map<String, Value>, String> {
    if yaml.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_saphyr::from_str::<Value>(yaml) {
        Ok(Value::Object(fields)) => Ok(fields),
        Ok(Value::Null) => Ok(Map::new()),
        Ok(_) => Err("it is not a mapping of fields".to_owned()),
        Err(error) => {
            let text = error.to_string();
            Err(text.lines().next().unwrap_or_default().trim().to_owned())
        }
    }
}

/// `yaml` with the plain values of [`TEXTS`] in quotes where `which` says so. A value that is
/// quoted already, or a block of lines, stays as it is.
fn quoted(yaml: &str, which: impl Fn(&str, &str) -> bool) -> String {
    let lines = yaml.lines().map(|line| {
        let Some((key, value)) = line.split_once(':') else {
            return line.to_owned();
        };
        let value = value.trim();
        let plain = !value.is_empty() && !value.starts_with(['"', '\'', '|', '>', '#']);
        match TEXTS.contains(&key) && plain && which(key, value) {
            true => format!("{key}: '{}'", value.replace('\'', "''")),
            false => line.to_owned(),
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests;
