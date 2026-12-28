use servo_agent_sdk::{Manifest, PluginConfig, Registry};

use super::*;
use crate::config::experimental::UNRELEASED;

/// A plugin with nothing but an id and a schema.
struct Stub(&'static str, Option<Value>);

#[async_trait::async_trait]
impl Plugin for Stub {
    fn manifest(&self) -> Manifest {
        Manifest::new(self.0, "1.0.0", "a stub")
    }

    async fn register(&self, _: &mut Registry, _: &PluginConfig) -> servo_agent_sdk::Result<()> {
        Ok(())
    }

    fn config_schema(&self) -> Option<Value> {
        self.1.clone()
    }
}

fn plugin(id: &'static str, schema: Option<Value>) -> Arc<dyn Plugin> {
    Arc::new(Stub(id, schema))
}

/// The schema at a dot-separated path of property names, `*` for a map's values.
fn at<'a>(schema: &'a Value, path: &str) -> &'a Value {
    path.split('.').fold(schema, |schema, name| {
        let next = match name {
            "*" => schema.get("additionalProperties"),
            name => schema.get("properties").and_then(|all| all.get(name)),
        };
        next.unwrap_or_else(|| panic!("no {name} in {path}"))
    })
}

fn unreleased(path: &str) -> bool {
    let segments: Vec<&str> = path.split('.').collect();
    crate::config::experimental::UNRELEASED
        .iter()
        .any(|pattern| {
            pattern.len() == segments.len()
                && pattern
                    .iter()
                    .zip(&segments)
                    .all(|(want, got)| *want == *got)
        })
}

fn visit(entry: &Entry, schema: &Value, path: &str, seen: &mut usize) {
    if unreleased(path) {
        return;
    }
    *seen += 1;
    assert!(
        !schema["description"]
            .as_str()
            .unwrap_or_default()
            .is_empty(),
        "{path} has no description"
    );
    let (mut node, mut schema) = (&entry.node, schema);
    while let Node::Map(inner) = node {
        (node, schema) = (inner, &schema["additionalProperties"]);
    }
    if let Node::Object(fields) | Node::OpenObject(fields) = node {
        for field in *fields {
            let path = format!("{path}.{}", field.name);
            if unreleased(&path) {
                continue;
            }
            visit(field, at(schema, field.name), &path, seen);
        }
    }
}

#[test]
fn every_key_of_the_tree_is_in_the_schema() {
    let schema = config_json_schema(&[]);
    let mut seen = 0;
    for entry in ROOTS {
        // One of a feature that is not released is only under `experimental`.
        if UNRELEASED.contains(&&[entry.name][..]) {
            assert_eq!(schema["properties"].get(entry.name), None, "{}", entry.name);
            continue;
        }
        visit(entry, at(&schema, entry.name), entry.name, &mut seen);
    }
    assert!(seen > ROOTS.len(), "no key below a root was visited");
}

#[test]
fn a_block_core_reads_is_closed_and_an_unknown_one_is_a_plugin_s() {
    let schema = config_json_schema(&[]);
    assert_eq!(at(&schema, "bash")["additionalProperties"], json!(false));
    assert_eq!(
        at(&schema, "providers.*.models.*")["additionalProperties"],
        json!(false)
    );
    let unknown = &schema["additionalProperties"];
    assert_eq!(unknown["type"], "object");
    assert_eq!(unknown.get("additionalProperties"), None);
    assert_eq!(at(unknown, "disabled")["type"], "boolean");
}

#[test]
fn a_key_that_moved_is_refused() {
    let schema = config_json_schema(&[]);
    for root in LEGACY_ROOTS.iter().chain(WRAPPER_ROOTS) {
        assert_eq!(schema["properties"][*root], json!(false), "{root}");
    }
}

#[test]
fn a_plugin_block_holds_the_host_s_keys_beside_its_own() {
    let own = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "Settings",
        "type": "object",
        "properties": { "max": { "type": "integer" } },
        "additionalProperties": false,
    });
    let schema = config_json_schema(&[plugin("jobs", Some(own)), plugin("other", None)]);

    let jobs = at(&schema, "jobs");
    assert_eq!(jobs["additionalProperties"], json!(false));
    assert_eq!(jobs["description"], "a stub");
    assert_eq!(jobs.get("title"), None);
    assert_eq!(jobs.get("$schema"), None);
    for key in ["max", "disabled", "hook_timeout_s"] {
        at(jobs, key);
    }

    let other = at(&schema, "other");
    assert_eq!(other["type"], "object");
    assert_eq!(other.get("additionalProperties"), None);
    at(other, "hook_timeout_s");
}

#[test]
fn a_plugin_that_shares_a_core_block_does_not_replace_it() {
    let empty = json!({ "type": "object", "additionalProperties": false });
    let schema = config_json_schema(&[plugin("tui", Some(empty))]);
    assert_eq!(schema, config_json_schema(&[]));
}

#[test]
fn a_key_is_required_only_where_no_other_layer_can_give_it() {
    let schema = config_json_schema(&[]);
    assert_eq!(
        at(&schema, "providers.*.pricing")["required"],
        json!(["input_per_mtok", "output_per_mtok"])
    );
    assert_eq!(
        at(&schema, "telemetry.otlp")["required"],
        json!(["endpoint"])
    );
    // A project file may name a role and leave the default to the user's.
    assert_eq!(at(&schema, "model").get("required"), None);
}

#[test]
fn a_default_is_stated_as_a_value_or_in_words() {
    let schema = config_json_schema(&[]);
    assert_eq!(at(&schema, "bash.default_timeout_s")["default"], json!(120));
    let mode = at(&schema, "sandbox.mode");
    assert_eq!(mode.get("default"), None);
    let words = mode["description"].as_str().expect("words");
    assert!(words.ends_with("`\"none\"` elsewhere."), "{words}");
    let denied = at(&schema, "sandbox.read_deny")["description"]
        .as_str()
        .expect("words");
    assert!(!denied.contains("(below)"), "{denied}");
}

#[test]
fn a_description_keeps_a_link_s_text_and_loses_its_target() {
    assert_eq!(
        plain("See [the guide](/docs/use/) for `[ipv6]:port` and [more](/x)."),
        "See the guide for `[ipv6]:port` and more."
    );
    assert_eq!(plain("a [b] c](d"), "a [b] c](d");
    assert_eq!(plain("no link at all"), "no link at all");
}
