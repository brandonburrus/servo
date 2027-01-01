#![cfg(feature = "schema")]
//! The JSON Schema of every root wire type, held to a committed snapshot.
//!
//! A change to a wire shape lands here in the same commit that bumps
//! `API_VERSION` or `EVENT_SCHEMA_VERSION`, so a reviewer sees the contract
//! diff beside the version decision. Run with
//! `UPDATE_SCHEMA_SNAPSHOTS=1 cargo test -p servo-agent-protocol --features schema
//! --test schema_snapshot` to rewrite the files.

use std::path::PathBuf;

use schemars::JsonSchema;
use servo_agent_protocol::is_hidden;
use servo_agent_protocol::json::sorted;
use servo_agent_protocol::view::BlockId;
use servo_agent_protocol::{ContentPart, Event, Logged, Message, ToolDefinition};

fn check<T: JsonSchema>(name: &str) {
    let schema = sorted(schemars::schema_for!(T).to_value());
    // As a schema again, which is written with its keywords in an order of its own.
    let schema = schemars::Schema::try_from(schema).expect("a schema");
    check_rendered(name, &schema);
}

fn check_rendered(name: &str, schema: &impl serde::Serialize) {
    let rendered = format!(
        "{}\n",
        serde_json::to_string_pretty(schema).expect("a schema serializes")
    );
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots/schema")
        .join(format!("{name}.json"));
    if std::env::var_os("UPDATE_SCHEMA_SNAPSHOTS").is_some() {
        std::fs::write(&path, &rendered).expect("the snapshot is writable");
        return;
    }
    let committed = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    assert_eq!(
        rendered, committed,
        "{name} schema differs from its snapshot; update the snapshot and bump the version"
    );
}

/// What an app has to know that no schema says, which `scripts/app-types.py` hands on.
#[test]
fn what_an_app_counts_by_matches_its_committed_snapshot() {
    let mut hidden: Vec<(u32, u32)> = Vec::new();
    for character in ('\0'..=char::MAX).filter(|it| is_hidden(*it)) {
        let code = u32::from(character);
        match hidden.last_mut() {
            Some((_, to)) if *to + 1 == code => *to = code,
            _ => hidden.push((code, code)),
        }
    }
    let facts = serde_json::json!({
        "block_places": BlockId::new(1, 0).order(),
        "hidden_characters": hidden,
    });
    check_rendered("facts", &sorted(facts));
}

#[test]
fn wire_schema_matches_its_committed_snapshot() {
    check::<Event>("event");
    check::<Logged>("logged");
    check::<Message>("message");
    check::<ToolDefinition>("tool-definition");
    check::<ContentPart>("content-part");
}

#[test]
fn the_connections_methods_match_their_committed_snapshot() {
    check_rendered(
        "connection",
        &sorted(servo_agent_protocol::connection::schemas()),
    );
}

#[test]
fn the_methods_of_servo_rpc_match_their_committed_snapshot() {
    check_rendered("rpc", &sorted(servo_agent_protocol::rpc::schemas()));
}

/// What Servo and a plugin that is a program of its own say to each other.
#[test]
fn the_plugin_schema_matches_the_committed_snapshot() {
    check_rendered("plugins", &sorted(servo_agent_protocol::plugins::schemas()));
}

/// Every fixed value that something in `schema` can have, by the type it is in. A list with
/// one for what a reader does not know is left out: it can grow.
fn values(schema: &serde_json::Value) -> std::collections::BTreeMap<String, Vec<String>> {
    fn collect(at: &serde_json::Value, found: &mut std::collections::BTreeSet<String>) {
        match at {
            serde_json::Value::Object(object) => {
                let fixed = object.get("enum").and_then(serde_json::Value::as_array);
                let fixed = fixed.into_iter().flatten().chain(object.get("const"));
                found.extend(
                    fixed
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned),
                );
                object.values().for_each(|value| collect(value, found));
            }
            serde_json::Value::Array(items) => {
                items.iter().for_each(|value| collect(value, found));
            }
            _ => {}
        }
    }
    let types = schema["$defs"].as_object().expect("named types");
    types
        .iter()
        .filter_map(|(name, schema)| {
            let mut found = std::collections::BTreeSet::new();
            collect(schema, &mut found);
            // An event of a type that is not known is read as one, and what a note is about as
            // `other`.
            let grows = ["Event", "NoteAbout"].contains(&name.as_str())
                || found.contains("unknown")
                || found.is_empty();
            (!grows).then(|| (name.clone(), found.into_iter().collect()))
        })
        .collect()
}

/// A peer that speaks the same protocol number has to read every value it is sent, so a new
/// one needs a new number, once in each release.
#[test]
fn a_new_value_on_the_connection_comes_with_a_new_protocol_number() {
    use servo_agent_protocol::connection::{PROTOCOL, schemas};

    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots/schema/connection-values.json");
    let committed: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("the committed values"))
            .expect("they are JSON");
    let now = serde_json::to_value(values(&sorted(schemas()))).expect("they serialize");
    let is_new = committed["protocol"] != PROTOCOL;
    // The release that the number was raised after: until the next, it can take more.
    let after = env!("CARGO_PKG_VERSION");
    let is_open = is_new || committed["raised_after"] == after;
    if committed["values"] == now && !is_new {
        return;
    }
    // A type that is new as a whole is only in a field or a method that is new too, which the
    // other side does not read. In a value of a type that was there, it is a new value of that.
    let committed_values = committed["values"].as_object().expect("types");
    let is_grown = committed_values
        .iter()
        .any(|(name, values)| now.get(name).is_some_and(|now| now != values));
    assert!(
        is_open || !is_grown,
        "the values that the connection can carry changed since {}; raise PROTOCOL",
        committed["raised_after"]
    );
    assert!(
        std::env::var_os("UPDATE_SCHEMA_SNAPSHOTS").is_some(),
        "the values that the connection can carry changed; run with UPDATE_SCHEMA_SNAPSHOTS=1"
    );
    let after = match is_new {
        true => after.into(),
        false => committed["raised_after"].clone(),
    };
    let updated = serde_json::json!({"protocol": PROTOCOL, "raised_after": after, "values": now});
    let updated = serde_json::to_string_pretty(&updated).expect("it serializes");
    std::fs::write(&path, format!("{updated}\n")).expect("the snapshot is writable");
}
