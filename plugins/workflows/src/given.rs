//! Results as somebody hands them back: `name=value name=value...`.

use std::collections::BTreeMap;

use serde_json::Value as Json;

/// What was given for each name, in order.
pub(crate) type Given = BTreeMap<String, Vec<String>>;

/// Read `words`, where `name=-` takes the value from `stdin`.
///
/// # Errors
///
/// Every word that cannot be read.
pub(crate) fn read(words: &[String], stdin: Option<&[u8]>) -> Result<Given, Vec<String>> {
    let mut given = Given::new();
    let mut wrong = Vec::new();
    let mut used = false;
    for word in words {
        let Some((name, value)) = word.split_once('=') else {
            wrong.push(format!(
                "`{}` is not `name=value`; a value with spaces needs quotes",
                crate::value::short(word)
            ));
            continue;
        };
        let into = given.entry(name.to_owned()).or_default();
        if value != "-" {
            into.push(value.to_owned());
            continue;
        }
        if std::mem::replace(&mut used, true) {
            wrong.push(format!(
                "{name}=- reads standard input, which another value took"
            ));
            continue;
        }
        match stdin.map(std::str::from_utf8) {
            Some(Ok(text)) => into.extend(entries(text)),
            Some(Err(_)) => wrong.push(format!("{name}=- got something that is not UTF-8 text")),
            None => wrong.push(format!("{name}=- needs a value on standard input")),
        }
    }
    if wrong.is_empty() {
        Ok(given)
    } else {
        Err(wrong)
    }
}

/// A text, or the entries when it is a JSON array of objects.
fn entries(text: &str) -> Vec<String> {
    let array = serde_json::from_str::<Vec<serde_json::Map<String, Json>>>(text);
    match array {
        Ok(objects) if !objects.is_empty() => objects
            .into_iter()
            .map(|object| Json::Object(object).to_string())
            .collect(),
        _ => vec![text.trim_end_matches('\n').to_owned()],
    }
}

/// Read what a command printed as one JSON object with a value for each result.
///
/// # Errors
///
/// Says what else it is, as a phrase.
pub(crate) fn printed(text: &str) -> Result<Given, String> {
    let object: serde_json::Map<String, Json> = serde_json::from_str(text.trim())
        .map_err(|_| "did not print one JSON object with its `outputs`".to_owned())?;
    Ok(of(object))
}

/// What a program wrote as JSON for each name.
pub(crate) fn of(object: serde_json::Map<String, Json>) -> Given {
    let one = |value: Json| match value {
        Json::String(text) => text,
        Json::Bool(yes) => if yes { "yes" } else { "no" }.to_owned(),
        other => other.to_string(),
    };
    let object = object.into_iter().map(|(name, value)| {
        let values = match value {
            // One empty value is how an empty list is written.
            Json::Array(entries) if entries.is_empty() => vec![String::new()],
            Json::Array(entries) => entries.into_iter().map(one).collect(),
            other => vec![one(other)],
        };
        (name, values)
    });
    object.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn a_name_that_is_repeated_makes_a_list() {
        let given = read(&words(&["found=a=b", "score=2", "found=c"]), None).expect("fits");
        assert_eq!(given["found"], ["a=b", "c"]);
        assert_eq!(given["score"], ["2"]);
    }

    #[test]
    fn a_dash_reads_standard_input_once() {
        let given = read(&words(&["report=-"]), Some(b"one\ntwo\n")).expect("fits");
        assert_eq!(given["report"], ["one\ntwo"]);
        let given = read(&words(&["tasks=-"]), Some(b"[{\"a\": 1}, {\"a\": 2}]")).expect("fits");
        assert_eq!(given["tasks"], ["{\"a\":1}", "{\"a\":2}"]);
        let wrong = read(&words(&["a=-", "b=-", "c"]), Some(b"x")).expect_err("two");
        assert_eq!(wrong.len(), 2);
        assert!(read(&words(&["a=-"]), None).is_err());
        assert!(read(&words(&["a=-"]), Some(&[0xff])).is_err());
    }

    #[test]
    fn a_command_prints_one_object() {
        let given = printed("{\"ok\": true, \"n\": 2, \"all\": [\"a\", {\"b\": 1}], \"no\": []}\n");
        let given = given.expect("an object");
        assert_eq!(given["ok"], ["yes"]);
        assert_eq!(given["n"], ["2"]);
        assert_eq!(given["all"], ["a", "{\"b\":1}"]);
        assert_eq!(given["no"], [""]);
        for text in ["", "done", "[1]", "{} {}"] {
            assert!(printed(text).is_err(), "{text}");
        }
    }
}
