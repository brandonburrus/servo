//! Turning a command line into the JSON object a tool takes.
//!
//! A tool's input is a JSON object. The model can always write it whole with
//! `--json`; for the common case of a few scalar properties, `--<property> <value>`
//! flags are generated from the tool's input schema so it does not have to quote
//! JSON inside a shell.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde_json::{Map, Number, Value};

/// A command line that says no arguments, and how to write one that does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Misuse {
    problem: String,
    hint: String,
}

impl Misuse {
    fn new(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            problem: problem.into(),
            hint: hint.into(),
        }
    }

    #[must_use]
    pub fn problem(&self) -> &str {
        &self.problem
    }

    #[must_use]
    pub fn hint(&self) -> &str {
        &self.hint
    }
}

/// What a flag's value is converted to, most specific first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Kind {
    Boolean,
    Integer,
    Number,
    String,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::Integer => "integer",
            Self::Number => "number",
            Self::String => "string",
        }
    }

    /// The value `text` is as this kind, when it is one.
    fn convert(self, text: &str) -> Option<Value> {
        match self {
            Self::Boolean => match text {
                "true" => Some(Value::Bool(true)),
                "false" => Some(Value::Bool(false)),
                _ => None,
            },
            Self::Integer => text
                .parse::<i64>()
                .ok()
                .map(Value::from)
                .or_else(|| text.parse::<u64>().ok().map(Value::from)),
            Self::Number => text
                .parse::<f64>()
                .ok()
                .filter(|number| number.is_finite())
                .and_then(Number::from_f64)
                .map(Value::Number),
            Self::String => Some(Value::String(text.to_owned())),
        }
    }
}

/// A top-level property of the input schema that can be set with a flag.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Flag {
    /// The property name, and the flag is `--<name>`.
    pub name: String,
    /// The types its value may be, most specific first.
    pub kinds: Vec<Kind>,
    /// The values it is limited to, when the schema enumerates them.
    pub choices: Option<Vec<Value>>,
    /// Whether the schema requires it.
    pub required: bool,
    /// The schema's description of it.
    pub description: Option<String>,
}

impl Flag {
    /// How help writes the value: `<integer>` or `<open|closed>`.
    #[must_use]
    pub fn placeholder(&self) -> String {
        match &self.choices {
            Some(choices) => {
                let words: Vec<String> = choices.iter().map(choice_text).collect();
                format!("<{}>", words.join("|"))
            }
            None => {
                let words: Vec<&str> = self.kinds.iter().map(|kind| kind.name()).collect();
                format!("<{}>", words.join("|"))
            }
        }
    }
}

fn choice_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// The flags a tool's input schema offers.
///
/// Only top-level properties whose type is a scalar, or an enumeration of scalars,
/// become flags. `json` is left out because `--json` is the whole-object form.
#[must_use]
pub fn flags(schema: &Map<String, Value>) -> Vec<Flag> {
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    let properties: BTreeMap<&String, &Value> = properties.iter().collect();
    properties
        .into_iter()
        .filter(|(name, _)| name.as_str() != "json")
        .filter_map(|(name, property)| {
            let property = property.as_object()?;
            let choices = property
                .get("enum")
                .and_then(Value::as_array)
                .filter(|choices| {
                    !choices.is_empty()
                        && choices.iter().all(|choice| {
                            matches!(choice, Value::String(_) | Value::Number(_) | Value::Bool(_))
                        })
                })
                .cloned();
            let kinds = scalar_kinds(property.get("type"));
            if kinds.is_empty() && choices.is_none() {
                return None;
            }
            let kinds = if kinds.is_empty() {
                vec![Kind::String]
            } else {
                kinds
            };
            Some(Flag {
                name: name.clone(),
                kinds,
                choices,
                required: required.contains(&name.as_str()),
                description: property
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect()
}

/// Whether the schema declares a top-level property no generated flag reaches.
///
/// Such a property (an object, an array, an untyped one, or one named `json`) can
/// still be set through `--json`, but help prints the schema so the model sees it.
#[must_use]
pub fn has_unflag_reachable_property(schema: &Map<String, Value>) -> bool {
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return false;
    };
    let offered = flags(schema);
    properties
        .keys()
        .any(|name| !offered.iter().any(|flag| flag.name == *name))
}

/// The scalar kinds a `type` names, most specific first; empty when it names a
/// non-scalar, because a union with an object or array cannot be a flag.
fn scalar_kinds(declared: Option<&Value>) -> Vec<Kind> {
    let names: Vec<&str> = match declared {
        Some(Value::String(name)) => vec![name.as_str()],
        Some(Value::Array(names)) => names.iter().filter_map(Value::as_str).collect(),
        _ => return Vec::new(),
    };
    let mut kinds = Vec::new();
    for name in names {
        match name {
            "boolean" => kinds.push(Kind::Boolean),
            "integer" => kinds.push(Kind::Integer),
            "number" => kinds.push(Kind::Number),
            "string" => kinds.push(Kind::String),
            "null" => {}
            _ => return Vec::new(),
        }
    }
    kinds.sort_by_key(|kind| match kind {
        Kind::Boolean => 0,
        Kind::Integer => 1,
        Kind::Number => 2,
        Kind::String => 3,
    });
    kinds.dedup();
    kinds
}

/// The tool arguments a command line asks for.
///
/// `stdin` is what the caller piped, for `--json -`. An empty line is `{}`.
///
/// # Errors
///
/// When the line is not made of the flags of `schema`, or a value does not fit its flag.
pub fn parse(
    schema: &Map<String, Value>,
    argv: &[String],
    stdin: Option<&[u8]>,
) -> Result<Map<String, Value>, Misuse> {
    let offered = flags(schema);
    let mut json: Option<String> = None;
    let mut set: Map<String, Value> = Map::new();
    let mut tokens = argv.iter();
    while let Some(token) = tokens.next() {
        let Some(flag) = token.strip_prefix("--").filter(|flag| !flag.is_empty()) else {
            return Err(Misuse::new(
                format!("{token} is not a flag"),
                "arguments are --json '<object>' or --<property> <value>; run with --help for the tool's flags",
            ));
        };
        let (name, inline) = match flag.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (flag, None),
        };
        let value = match inline {
            Some(value) => value,
            None => tokens.next().cloned().ok_or_else(|| {
                Misuse::new(
                    format!("--{name} needs a value"),
                    format!("write --{name} <value> or --{name}=<value>"),
                )
            })?,
        };
        if name == "json" {
            if json.replace(value).is_some() {
                return Err(Misuse::new(
                    "--json was given twice",
                    "give the whole object once",
                ));
            }
            continue;
        }
        let Some(flag) = offered.iter().find(|flag| flag.name == name) else {
            return Err(unknown_flag(name, &offered));
        };
        if set.contains_key(name) {
            return Err(Misuse::new(
                format!("--{name} was given twice"),
                "give each flag once",
            ));
        }
        set.insert(name.to_owned(), convert(flag, &value)?);
    }
    match json {
        Some(_) if !set.is_empty() => Err(Misuse::new(
            "--json cannot be combined with property flags",
            "put every property in the JSON object, or use only flags",
        )),
        Some(text) => whole_object(&text, stdin),
        None => Ok(set),
    }
}

fn whole_object(text: &str, stdin: Option<&[u8]>) -> Result<Map<String, Value>, Misuse> {
    let source = if text == "-" {
        let bytes = stdin.filter(|bytes| !bytes.is_empty()).ok_or_else(|| {
            Misuse::new(
                "--json - needs a JSON object on stdin",
                "pipe it in, for example echo '{}' | mcp-name tool --json -",
            )
        })?;
        String::from_utf8(bytes.to_vec()).map_err(|_| {
            Misuse::new(
                "the JSON on stdin is not UTF-8",
                "write the object as UTF-8 text",
            )
        })?
    } else {
        text.to_owned()
    };
    match serde_json::from_str::<Value>(&source) {
        Ok(Value::Object(object)) => Ok(object),
        Ok(_) => Err(Misuse::new(
            "--json must be a JSON object",
            "wrap the arguments in { }",
        )),
        Err(error) => Err(Misuse::new(
            format!("--json is not valid JSON: {error}"),
            "check the quoting; single-quote the whole object in the shell",
        )),
    }
}

fn unknown_flag(name: &str, offered: &[Flag]) -> Misuse {
    let hint = if offered.is_empty() {
        "this tool takes no flags; pass its arguments with --json '<object>'".to_owned()
    } else {
        let names: Vec<String> = offered
            .iter()
            .map(|flag| format!("--{}", flag.name))
            .collect();
        format!("this tool takes {}, or --json '<object>'", names.join(", "))
    };
    Misuse::new(format!("--{name} is not a flag this tool takes"), hint)
}

fn convert(flag: &Flag, text: &str) -> Result<Value, Misuse> {
    if let Some(choices) = &flag.choices {
        return choices
            .iter()
            .find(|choice| choice_text(choice) == text)
            .cloned()
            .ok_or_else(|| {
                Misuse::new(
                    format!("--{} does not take {text}", flag.name),
                    format!("it takes one of {}", flag.placeholder()),
                )
            });
    }
    flag.kinds
        .iter()
        .find_map(|kind| kind.convert(text))
        .ok_or_else(|| {
            Misuse::new(
                format!(
                    "--{} takes a {}, not {text}",
                    flag.name,
                    flag.placeholder().trim_matches(['<', '>'])
                ),
                format!(
                    "write a value of that type, for example --{} ...",
                    flag.name
                ),
            )
        })
}

/// What a text in the [`help`] of a tool is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Part {
    /// A flag with what it takes.
    Head,
    /// What the schema says of a flag, which is shown on one line.
    About,
    Json,
}

/// The part of a tool's help that says what it takes: its flags, and the whole schema when no
/// flag reaches a part of that. `show` cuts and escapes what the schema says.
#[must_use]
pub fn help(schema: &Map<String, Value>, show: impl Fn(Part, &str) -> String) -> String {
    let mut out = String::new();
    let flags = flags(schema);
    if !flags.is_empty() {
        out.push_str("\nFlags:\n");
        let head = |flag: &Flag| {
            let head = format!("--{} {}", flag.name, flag.placeholder());
            show(Part::Head, &head)
        };
        let heads: Vec<String> = flags.iter().map(head).collect();
        let widths = heads.iter().map(|head| head.chars().count());
        let width = widths.max().unwrap_or(0);
        for (flag, head) in flags.iter().zip(heads) {
            let mut line = format!("  {head:<width$}");
            if flag.required {
                line.push_str("  (required)");
            }
            let about = show(Part::About, flag.description.as_deref().unwrap_or_default());
            if !about.is_empty() {
                let _ = write!(line, "  {about}");
            }
            let _ = writeln!(out, "{}", line.trim_end());
        }
    }
    if has_unflag_reachable_property(schema) {
        let whole = Value::Object(schema.clone());
        let _ = write!(
            out,
            "\nInput schema:\n{}\n",
            show(Part::Json, &format!("{whole:#}"))
        );
    }
    out
}

#[cfg(test)]
mod tests;
