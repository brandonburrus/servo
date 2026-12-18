//! Turning a command line into the JSON object a tool takes.
//!
//! A tool's input is a JSON object. The model can always write it whole with
//! `--json`; for the common case of a few scalar properties, `--<property> <value>`
//! flags are generated from the tool's input schema so it does not have to quote
//! JSON inside a shell.

use serde_json::{Map, Number, Value};

use crate::error::McpError;

/// What a flag's value is converted to, most specific first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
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
pub(crate) struct Flag {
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
    pub(crate) fn placeholder(&self) -> String {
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
pub(crate) fn flags(schema: &Map<String, Value>) -> Vec<Flag> {
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    properties
        .iter()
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
pub(crate) fn parse(
    schema: &Map<String, Value>,
    argv: &[String],
    stdin: Option<&[u8]>,
) -> Result<Map<String, Value>, McpError> {
    let offered = flags(schema);
    let mut json: Option<String> = None;
    let mut set: Map<String, Value> = Map::new();
    let mut tokens = argv.iter();
    while let Some(token) = tokens.next() {
        let Some(flag) = token.strip_prefix("--").filter(|flag| !flag.is_empty()) else {
            return Err(McpError::usage(
                format!("`{token}` is not a flag"),
                "arguments are `--json '<object>'` or `--<property> <value>`; run with `--help` for the tool's flags",
            ));
        };
        let (name, inline) = match flag.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (flag, None),
        };
        let value = match inline {
            Some(value) => value,
            None => tokens.next().cloned().ok_or_else(|| {
                McpError::usage(
                    format!("`--{name}` needs a value"),
                    format!("write `--{name} <value>` or `--{name}=<value>`"),
                )
            })?,
        };
        if name == "json" {
            if json.replace(value).is_some() {
                return Err(McpError::usage(
                    "`--json` was given twice",
                    "give the whole object once",
                ));
            }
            continue;
        }
        let Some(flag) = offered.iter().find(|flag| flag.name == name) else {
            return Err(unknown_flag(name, &offered));
        };
        if set.contains_key(name) {
            return Err(McpError::usage(
                format!("`--{name}` was given twice"),
                "give each flag once",
            ));
        }
        set.insert(name.to_owned(), convert(flag, &value)?);
    }
    match json {
        Some(_) if !set.is_empty() => Err(McpError::usage(
            "`--json` cannot be combined with property flags",
            "put every property in the JSON object, or use only flags",
        )),
        Some(text) => whole_object(&text, stdin),
        None => Ok(set),
    }
}

fn whole_object(text: &str, stdin: Option<&[u8]>) -> Result<Map<String, Value>, McpError> {
    let source = if text == "-" {
        let bytes = stdin.filter(|bytes| !bytes.is_empty()).ok_or_else(|| {
            McpError::usage(
                "`--json -` needs a JSON object on stdin",
                "pipe it in, for example `echo '{}' | mcp-name tool --json -`",
            )
        })?;
        String::from_utf8(bytes.to_vec()).map_err(|_| {
            McpError::usage(
                "the JSON on stdin is not UTF-8",
                "write the object as UTF-8 text",
            )
        })?
    } else {
        text.to_owned()
    };
    match serde_json::from_str::<Value>(&source) {
        Ok(Value::Object(object)) => Ok(object),
        Ok(_) => Err(McpError::usage(
            "`--json` must be a JSON object",
            "wrap the arguments in `{ }`",
        )),
        Err(error) => Err(McpError::usage(
            format!("`--json` is not valid JSON: {error}"),
            "check the quoting; single-quote the whole object in the shell",
        )),
    }
}

fn unknown_flag(name: &str, offered: &[Flag]) -> McpError {
    let hint = if offered.is_empty() {
        "this tool takes no flags; pass its arguments with `--json '<object>'`".to_owned()
    } else {
        let names: Vec<String> = offered
            .iter()
            .map(|flag| format!("--{}", flag.name))
            .collect();
        format!(
            "this tool takes {}, or `--json '<object>'`",
            names.join(", ")
        )
    };
    McpError::usage(format!("`--{name}` is not a flag this tool takes"), hint)
}

fn convert(flag: &Flag, text: &str) -> Result<Value, McpError> {
    if let Some(choices) = &flag.choices {
        return choices
            .iter()
            .find(|choice| choice_text(choice) == text)
            .cloned()
            .ok_or_else(|| {
                McpError::usage(
                    format!("`--{}` does not take `{text}`", flag.name),
                    format!("it takes one of {}", flag.placeholder()),
                )
            });
    }
    flag.kinds
        .iter()
        .find_map(|kind| kind.convert(text))
        .ok_or_else(|| {
            McpError::usage(
                format!(
                    "`--{}` takes a {}, not `{text}`",
                    flag.name,
                    flag.placeholder().trim_matches(['<', '>'])
                ),
                format!(
                    "write a value of that type, for example `--{} ...`",
                    flag.name
                ),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema() -> Map<String, Value> {
        json!({
            "type": "object",
            "required": ["owner"],
            "properties": {
                "owner": { "type": "string", "description": "Repository owner" },
                "count": { "type": "integer" },
                "ratio": { "type": "number" },
                "draft": { "type": "boolean" },
                "state": { "type": "string", "enum": ["open", "closed"] },
                "level": { "enum": [1, 2, 3] },
                "either": { "type": ["string", "integer"] },
                "maybe": { "type": ["string", "null"] },
                "labels": { "type": "array", "items": { "type": "string" } },
                "filter": { "type": "object" },
                "mixed": { "type": ["string", "object"] },
                "json": { "type": "string" }
            }
        })
        .as_object()
        .cloned()
        .expect("an object")
    }

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    fn parsed(words: &[&str]) -> Map<String, Value> {
        parse(&schema(), &argv(words), None).expect("parses")
    }

    fn refused(words: &[&str]) -> String {
        parse(&schema(), &argv(words), None)
            .expect_err("refused")
            .problem()
            .to_owned()
    }

    #[test]
    fn flags_are_generated_for_scalar_and_enumerated_properties_only() {
        let names: Vec<String> = flags(&schema()).into_iter().map(|flag| flag.name).collect();
        assert_eq!(
            names,
            [
                "count", "draft", "either", "level", "maybe", "owner", "ratio", "state"
            ]
        );
    }

    #[test]
    fn a_flag_records_whether_it_is_required_and_what_the_schema_says_of_it() {
        let all = flags(&schema());
        let owner = all.iter().find(|flag| flag.name == "owner").unwrap();
        assert!(owner.required);
        assert_eq!(owner.description.as_deref(), Some("Repository owner"));
        assert!(
            !all.iter()
                .find(|flag| flag.name == "count")
                .unwrap()
                .required
        );
    }

    #[test]
    fn a_union_of_types_orders_the_most_specific_first() {
        let all = flags(&schema());
        let either = all.iter().find(|flag| flag.name == "either").unwrap();
        assert_eq!(either.kinds, [Kind::Integer, Kind::String]);
        assert_eq!(either.placeholder(), "<integer|string>");
        let maybe = all.iter().find(|flag| flag.name == "maybe").unwrap();
        assert_eq!(maybe.kinds, [Kind::String], "null adds nothing");
    }

    #[test]
    fn an_enum_placeholder_lists_the_choices() {
        let all = flags(&schema());
        let state = all.iter().find(|flag| flag.name == "state").unwrap();
        assert_eq!(state.placeholder(), "<open|closed>");
    }

    #[test]
    fn a_schema_without_properties_offers_no_flags() {
        assert!(flags(&Map::new()).is_empty());
    }

    #[test]
    fn no_arguments_is_an_empty_object() {
        assert_eq!(parsed(&[]), Map::new());
    }

    #[test]
    fn flags_convert_by_the_schema_type() {
        let args = parsed(&[
            "--owner",
            "octo",
            "--count",
            "5",
            "--ratio=0.5",
            "--draft",
            "true",
            "--state",
            "open",
        ]);
        assert_eq!(
            Value::Object(args),
            json!({ "owner": "octo", "count": 5, "ratio": 0.5, "draft": true, "state": "open" })
        );
    }

    #[test]
    fn a_union_takes_the_first_type_the_value_parses_as() {
        assert_eq!(parsed(&["--either", "42"])["either"], json!(42));
        assert_eq!(
            parsed(&["--either", "forty-two"])["either"],
            json!("forty-two")
        );
    }

    #[test]
    fn a_numeric_enum_keeps_its_type() {
        assert_eq!(parsed(&["--level", "2"])["level"], json!(2));
    }

    #[test]
    fn a_value_may_start_with_a_dash() {
        assert_eq!(parsed(&["--count", "-5"])["count"], json!(-5));
        assert_eq!(parsed(&["--owner=--odd"])["owner"], json!("--odd"));
    }

    #[test]
    fn a_value_keeps_an_equals_sign_inside_it() {
        assert_eq!(parsed(&["--owner=a=b"])["owner"], json!("a=b"));
    }

    #[test]
    fn json_gives_the_whole_object() {
        let args = parsed(&["--json", r#"{"owner":"octo","labels":["a"]}"#]);
        assert_eq!(
            Value::Object(args),
            json!({ "owner": "octo", "labels": ["a"] })
        );
    }

    #[test]
    fn json_dash_reads_the_object_from_stdin() {
        let args = parse(&schema(), &argv(&["--json", "-"]), Some(br#"{"count": 1}"#)).unwrap();
        assert_eq!(Value::Object(args), json!({ "count": 1 }));
    }

    #[test]
    fn json_dash_without_stdin_is_a_usage_error() {
        let error = parse(&schema(), &argv(&["--json", "-"]), None).unwrap_err();
        assert!(error.problem().contains("needs a JSON object on stdin"));
        let error = parse(&schema(), &argv(&["--json", "-"]), Some(b"")).unwrap_err();
        assert!(error.problem().contains("needs a JSON object on stdin"));
    }

    #[test]
    fn json_that_is_not_an_object_or_not_json_is_refused() {
        assert!(refused(&["--json", "[1]"]).contains("must be a JSON object"));
        assert!(refused(&["--json", "{oops"]).contains("not valid JSON"));
        let error = parse(&schema(), &argv(&["--json", "-"]), Some(&[0xff, 0xfe])).unwrap_err();
        assert!(error.problem().contains("not UTF-8"));
    }

    #[test]
    fn json_and_flags_cannot_be_combined() {
        assert!(refused(&["--json", "{}", "--count", "1"]).contains("cannot be combined"));
        assert!(refused(&["--count", "1", "--json", "{}"]).contains("cannot be combined"));
    }

    #[test]
    fn a_repeated_flag_is_refused() {
        assert!(refused(&["--count", "1", "--count", "2"]).contains("given twice"));
        assert!(refused(&["--json", "{}", "--json", "{}"]).contains("given twice"));
    }

    #[test]
    fn an_unknown_flag_lists_the_ones_the_tool_takes() {
        let error = parse(&schema(), &argv(&["--nope", "1"]), None).unwrap_err();
        assert!(error.problem().contains("`--nope`"));
        assert!(error.hint().contains("--count"));
        let error = parse(&Map::new(), &argv(&["--nope", "1"]), None).unwrap_err();
        assert!(error.hint().contains("takes no flags"));
    }

    #[test]
    fn a_property_that_is_not_a_scalar_is_not_a_flag() {
        assert!(refused(&["--labels", "a"]).contains("not a flag this tool takes"));
        assert!(refused(&["--filter", "a"]).contains("not a flag this tool takes"));
        assert!(refused(&["--mixed", "a"]).contains("not a flag this tool takes"));
    }

    #[test]
    fn a_property_named_json_is_reachable_only_through_the_whole_object() {
        let args = parsed(&["--json", r#"{"json":"x"}"#]);
        assert_eq!(args["json"], json!("x"));
    }

    #[test]
    fn a_value_of_the_wrong_type_is_refused_with_the_expected_type() {
        assert!(refused(&["--count", "five"]).contains("takes a integer"));
        assert!(refused(&["--draft", "yes"]).contains("takes a boolean"));
        assert!(refused(&["--ratio", "NaN"]).contains("takes a number"));
    }

    #[test]
    fn a_value_outside_the_enum_lists_the_choices() {
        let error = parse(&schema(), &argv(&["--state", "merged"]), None).unwrap_err();
        assert!(error.problem().contains("does not take `merged`"));
        assert!(error.hint().contains("<open|closed>"));
    }

    #[test]
    fn a_flag_without_a_value_and_a_bare_word_are_usage_errors() {
        assert!(refused(&["--count"]).contains("needs a value"));
        assert!(refused(&["count"]).contains("is not a flag"));
        assert!(refused(&["--"]).contains("is not a flag"));
    }

    #[test]
    fn large_integers_survive() {
        assert_eq!(
            parsed(&["--count", "18446744073709551615"])["count"],
            json!(u64::MAX)
        );
    }
}
