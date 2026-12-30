//! Holds the configuration reference pages to the key tree.
//!
//! The tables between `{/* config:<root> */}` and `{/* /config */}` are written
//! from the tree here; `task docs:config` rewrites them. A table can be on any page
//! of the configuration reference, and is on exactly one.

use super::super::extract::ECHO_TOKENS;
use super::super::{
    CacheMode, Config, ConfigError, PermissionsConfig, RequestParam, Sources, load, written_key,
};
use super::*;
use serde_json::{Value, json};
use std::fmt::Write as _;
use std::path::PathBuf;

/// The roots whose tables are written from the tree.
const TABLES: [&str; 10] = [
    "budgets",
    "sandbox",
    "permissions",
    "bash",
    "tui",
    "telemetry",
    "logging",
    "update",
    "session",
    "trust",
];

const END: &str = "{/* /config */}";

/// Every page of the configuration reference, with its path.
fn pages() -> Vec<(PathBuf, String)> {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../docs/content/latest/reference/configuration");
    let mut pages: Vec<_> = std::fs::read_dir(folder)
        .expect("the configuration reference")
        .map(|entry| entry.expect("a page").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "mdx"))
        .map(|path| {
            let text = std::fs::read_to_string(&path).expect("a reference page");
            (path, text)
        })
        .collect();
    pages.sort();
    pages
}

/// The roots of [`TABLES`] whose marker is not on the pages exactly once, with how
/// often it is there.
fn misplaced<'p>(pages: impl IntoIterator<Item = &'p str> + Clone) -> Vec<(&'static str, usize)> {
    TABLES
        .into_iter()
        .map(|root| {
            let marker = format!("{{/* config:{root} */}}");
            let found = pages.clone().into_iter();
            (root, found.map(|page| page.matches(&marker).count()).sum())
        })
        .filter(|(_, count)| *count != 1)
        .collect()
}

/// `page` with the table inside every `config:<root>` marker rebuilt.
fn regenerate(page: &str) -> Result<String, String> {
    let mut fresh = String::new();
    let mut rest = page;
    while let Some(start) = rest.find("{/* config:") {
        let open = rest[start..]
            .find("*/}")
            .map(|at| start + at + "*/}".len())
            .ok_or("an opening marker is not closed")?;
        let root = rest[start + "{/* config:".len()..open - "*/}".len()].trim();
        let entry = find(ROOTS, root).ok_or_else(|| format!("`{root}` is not a config root"))?;
        let end = rest[open..]
            .find(END)
            .map(|at| open + at)
            .ok_or_else(|| format!("the `{root}` table has no {END}"))?;
        fresh.push_str(&rest[..open]);
        fresh.push_str("\n\n");
        fresh.push_str(&table(entry));
        fresh.push('\n');
        fresh.push_str(END);
        rest = &rest[end + END.len()..];
    }
    fresh.push_str(rest);
    Ok(fresh)
}

fn table(root: &Entry) -> String {
    let mut table = "| Key | User-only | Type | Default | Meaning | Applies |\n\
                     |---|---|---|---|---|---|\n"
        .to_owned();
    rows(root, "", &mut table);
    table
}

/// One row for every key under `entry` that holds a value, named from the root.
fn rows(entry: &Entry, prefix: &str, table: &mut String) {
    let Node::Object(fields) = &entry.node else {
        return;
    };
    for field in *fields {
        let key = join(prefix, field.name);
        if matches!(field.node, Node::Object(_)) {
            rows(field, &key, table);
            continue;
        }
        let user_only = match field.scope {
            Scope::UserOnly => "Yes",
            Scope::Project => "No",
            Scope::NarrowOnly => "No, narrows only",
            Scope::TrustGated => "No, once trusted",
        };
        let default = match field.doc.default {
            Default::Json(value) => format!("`{value}`"),
            Default::Text(text) => text.to_owned(),
            Default::Required => "required".to_owned(),
            Default::None => "none".to_owned(),
        };
        let cells = [
            format!("`{key}`"),
            user_only.to_owned(),
            kind(&field.node),
            default,
            field.doc.text.to_owned(),
            field.applies.as_str().replace("/reload", "`/reload`"),
        ];
        let cells = cells.map(|cell| cell.replace('|', "\\|"));
        writeln!(table, "| {} |", cells.join(" | ")).expect("writing to a string");
    }
}

/// The Type column.
fn kind(node: &Node) -> String {
    match node {
        Node::String => "string".to_owned(),
        Node::OneOf(values) => values
            .iter()
            .map(|value| format!("`{value}`"))
            .collect::<Vec<_>>()
            .join(" | "),
        Node::OneOfOrTime(values) => format!("{} | time", kind(&Node::OneOf(values))),
        Node::Integer => "integer".to_owned(),
        Node::Number => "number".to_owned(),
        Node::Bool => "boolean".to_owned(),
        Node::Integers => "array of integers".to_owned(),
        Node::Strings | Node::StringsOf(_) => "array of strings".to_owned(),
        Node::Any(_) => "any".to_owned(),
        Node::OneOfOrObject(values, _) => format!("{} | object", kind(&Node::OneOf(values))),
        Node::Object(_) | Node::OpenObject(_) | Node::Map(_) => "object".to_owned(),
    }
}

/// Every entry in the tree with the path that reaches it, a map's entries under
/// the name given for it.
fn every_entry() -> Vec<(Vec<&'static str>, &'static Entry)> {
    fn visit(
        entry: &'static Entry,
        mut path: Vec<&'static str>,
        found: &mut Vec<(Vec<&'static str>, &'static Entry)>,
    ) {
        found.push((path.clone(), entry));
        let mut node = &entry.node;
        while let Node::Map(inner) = node {
            path.push(match path.last() {
                Some(&"providers") => "openai",
                Some(&"models") => "m",
                _ => "name",
            });
            node = inner;
        }
        if let Node::Object(fields) | Node::OneOfOrObject(_, fields) | Node::OpenObject(fields) =
            node
        {
            for field in *fields {
                let mut path = path.clone();
                path.push(field.name);
                visit(field, path, found);
            }
        }
    }
    let mut found = Vec::new();
    for root in ROOTS {
        visit(root, vec![root.name], &mut found);
    }
    visit(&PLUGIN, vec!["some-plugin"], &mut found);
    visit(&MCP, vec!["mcp"], &mut found);
    found
}

/// The smallest config the defaults are tried against. The collector endpoint is
/// there so the other `telemetry.otlp` keys have a block to sit in.
fn base() -> Value {
    json!({
        "model": {"default": "openai/m"},
        "providers": {"openai": {
            "base_url": "https://api.openai.com/v1",
            "api": "chat_completions",
            "api_key_env": "K",
            "models": {"m": {}}
        }},
        "telemetry": {"otlp": {"endpoint": "http://localhost:4317"}}
    })
}

fn with(mut config: Value, path: &[&str], value: Value) -> Value {
    let mut slot = &mut config;
    for segment in path {
        slot = slot
            .as_object_mut()
            .expect("an object on the way to the key")
            .entry(*segment)
            .or_insert_with(|| json!({}));
    }
    *slot = value;
    config
}

fn loaded(config: &Value) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("config.json");
    std::fs::write(&file, config.to_string()).expect("write");
    let sources = Sources::new(dir.path())
        .with_user_config(file)
        .with_env("K", "sk-test");
    load(&sources, None)
}

/// Whether two loads resolved every core setting alike.
fn same_settings(one: &Config, other: &Config) -> bool {
    let Config {
        model,
        endpoint,
        providers,
        sandbox,
        bash,
        model_roles,
        backups,
        budgets,
        tui,
        telemetry,
        logging,
        session,
        trust,
        permissions,
        // The plugins' raw blocks, the catalog cache, and how this run was
        // started are not core settings.
        plugins: _,
        catalog: _,
        listings: _,
        overridden: _,
        key_env_named: _,
        env_provider: _,
        reviewer,
        own_summarizer,
        owner_extra_body,
    } = one;
    *model == other.model
        && *endpoint == other.endpoint
        && *providers == other.providers
        && *sandbox == other.sandbox
        && *bash == other.bash
        && *model_roles == other.model_roles
        && *backups == other.backups
        && *reviewer == other.reviewer
        && *own_summarizer == other.own_summarizer
        && *owner_extra_body == other.owner_extra_body
        && *budgets == other.budgets
        && *tui == other.tui
        && *telemetry == other.telemetry
        && *logging == other.logging
        && *session == other.session
        && *trust == other.trust
        // Where the mode came from is how it was set, not what it is.
        && PermissionsConfig {
            mode_source: other.permissions.mode_source.clone(),
            ..permissions.clone()
        } == other.permissions
}

/// The fields of `entry`'s block that no table row under `heading` names.
fn undocumented(page: &str, heading: &str, fields: &[Entry]) -> Vec<&'static str> {
    let section = page
        .split_once(&format!("\n{heading}\n"))
        .map_or("", |(_, rest)| rest);
    let section = section.split_once("\n## ").map_or(section, |(own, _)| own);
    fields
        .iter()
        .map(|field| field.name)
        .filter(|name| {
            !section
                .lines()
                .any(|line| line.starts_with(&format!("| `{name}` |")))
        })
        .collect()
}

fn fields_of(node: &'static Node) -> &'static [Entry] {
    match node {
        Node::Object(fields) => fields,
        Node::Map(inner) => fields_of(inner),
        _ => &[],
    }
}

#[test]
fn the_reference_tables_match_the_key_tree() {
    let pages = pages();
    assert_eq!(
        misplaced(pages.iter().map(|(_, page)| page.as_str())),
        [],
        "the reference pages together need exactly one `config:<root>` marker for each of these"
    );
    for (path, page) in pages {
        let fresh = regenerate(&page).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        if page == fresh {
            continue;
        }
        if std::env::var_os("UPDATE_CONFIG_DOCS").is_some() {
            std::fs::write(&path, fresh).expect("rewrite the reference page");
            continue;
        }
        let stale = page
            .lines()
            .zip(fresh.lines())
            .find(|(old, new)| old != new);
        panic!(
            "a table in {} is stale; run `task docs:config`. First difference: {stale:#?}",
            path.display()
        );
    }
}

#[test]
fn a_table_on_no_page_or_on_two_is_named() {
    let markers = |roots: &[&str]| -> String {
        roots
            .iter()
            .map(|root| format!("{{/* config:{root} */}}\n{END}\n"))
            .collect()
    };
    let (first, rest) = TABLES.split_at(4);
    let (first, rest) = (markers(first), markers(rest));
    assert_eq!(misplaced([first.as_str(), rest.as_str()]), []);
    assert_eq!(
        misplaced([rest.as_str()]),
        [
            ("budgets", 0),
            ("sandbox", 0),
            ("permissions", 0),
            ("bash", 0)
        ]
    );
    let again = markers(&["tui"]);
    assert_eq!(
        misplaced([first.as_str(), rest.as_str(), again.as_str()]),
        [("tui", 2)]
    );
}

#[test]
fn regenerating_rewrites_only_what_is_between_the_markers() {
    let page = "before\n{/* config:tui */}\nold row\n{/* /config */}\nafter\n";
    let fresh = regenerate(page).expect("well-formed markers");
    assert!(
        fresh.starts_with("before\n{/* config:tui */}\n\n| Key |"),
        "{fresh}"
    );
    assert!(fresh.ends_with("|\n\n{/* /config */}\nafter\n"), "{fresh}");
    assert!(!fresh.contains("old row"), "{fresh}");
    assert!(
        fresh.contains("| `submit_while_running` | Yes | `steer` \\| `queue` | `\"steer\"` |"),
        "a `|` inside a cell is escaped: {fresh}"
    );
    assert_eq!(regenerate(&fresh).as_deref(), Ok(fresh.as_str()));
}

#[test]
fn a_marker_without_an_end_or_naming_no_root_is_refused() {
    assert!(regenerate("{/* config:tui */}\n").is_err());
    assert!(regenerate("{/* config:nope */}\n{/* /config */}\n").is_err());
    assert!(regenerate("{/* config:tui").is_err());
}

#[test]
fn every_key_carries_a_description() {
    let bare: Vec<String> = every_entry()
        .into_iter()
        .filter(|(_, entry)| entry.doc.text.is_empty())
        .map(|(path, _)| path.join("."))
        .collect();
    assert_eq!(bare, Vec::<String>::new());
}

fn unreleased(path: &[&str]) -> bool {
    crate::config::experimental::UNRELEASED
        .iter()
        .any(|pattern| {
            pattern.len() == path.len() && pattern.iter().zip(path).all(|(want, got)| *want == *got)
        })
}

#[test]
fn every_json_default_loads_as_the_same_settings_as_leaving_it_out() {
    let bare = loaded(&base()).expect("the base config");
    let mut tried = 0;
    for (path, entry) in every_entry() {
        if unreleased(&path) {
            continue;
        }
        let Default::Json(default) = entry.doc.default else {
            continue;
        };
        let key = path.join(".");
        let value: Value = serde_json::from_str(default).expect("a default that is JSON");
        tried += 1;
        // The host reads these two from the plugin's block, which is not among
        // the settings compared below, so hold them to the host's own fallback.
        match entry.name {
            "disabled" => assert_eq!(value, json!(false), "{key}"),
            "hook_timeout_s" => {
                assert_eq!(value, json!(crate::DEFAULT_HOOK_TIMEOUT.as_secs()), "{key}")
            }
            _ => {
                // One of a feature that is not released is refused at the root.
                let written = written_key(&key);
                let written: Vec<&str> = written.split('.').collect();
                let given = loaded(&with(base(), &written, value))
                    .unwrap_or_else(|error| panic!("{key}: {error}"));
                assert!(
                    same_settings(&given, &bare),
                    "{key} does not default to {default}"
                );
            }
        }
    }
    assert!(tried > 0, "no key states a JSON default");
}

#[test]
fn a_value_that_is_not_the_default_is_told_apart() {
    let bare = loaded(&base()).expect("the base config");
    for (path, value) in [
        (["bash", "default_timeout_s"], json!(121)),
        (["session", "auto_title"], json!(false)),
        (["permissions", "mode"], json!("manual")),
    ] {
        let given = loaded(&with(base(), &path, value)).expect("a valid config");
        assert!(!same_settings(&given, &bare), "{path:?}");
    }
}

#[test]
fn every_listed_value_loads_and_no_other_does() {
    let mut tried = 0;
    for (path, entry) in every_entry() {
        // A list takes its values in an array, a token one as it is.
        let (values, listed) = match entry.node {
            Node::OneOf(values)
            | Node::OneOfOrObject(values, _)
            | Node::OneOfOrTime(values)
            | Node::Any(Form::Token(values)) => (values, false),
            Node::StringsOf(values) => (values, true),
            _ => continue,
        };
        let key = path.join(".");
        // One of a feature that is not released is refused at the root.
        let written = written_key(&key);
        let written: Vec<&str> = written.split('.').collect();
        let given = |value: &str| {
            let value = if listed { json!([value]) } else { json!(value) };
            loaded(&with(base(), &written, value))
        };
        for value in values {
            tried += 1;
            given(value).unwrap_or_else(|error| panic!("{key} = {value}: {error}"));
        }
        // Under `experimental` a value that is refused is left out instead.
        assert!(unreleased(&path) || given("nope").is_err(), "{key}");
    }
    assert!(tried > 0, "no key lists its values");
}

/// A token the extractor learns has to reach the tree, or the JSON Schema would
/// flag a value that loads.
#[test]
fn the_listed_tokens_are_every_token_the_code_takes() {
    assert_eq!(CACHE_MODES, CacheMode::ALL.map(CacheMode::as_str));
    assert_eq!(ECHOES, ECHO_TOKENS.map(|(token, _)| token));
    assert_eq!(REQUEST_PARAMS, RequestParam::ALL.map(RequestParam::as_str));
}

#[test]
fn a_key_with_listed_values_is_still_reported_as_a_string() {
    let error = loaded(&with(base(), &["tui", "bash_verbosity"], json!(5)))
        .expect_err("a number is not a level");
    assert_eq!(
        error.problem(),
        "sets tui.bash_verbosity to a number, where a string is expected"
    );
    let below = ["tui", "bash_verbosity", "x"].map(str::to_owned);
    assert!(locate(&below).is_err());
}

#[test]
fn every_provider_and_model_field_is_documented() {
    let pages = pages();
    for (heading, root) in [("## `providers`", "providers"), ("## `model`", "model")] {
        let node = &find(ROOTS, root).expect("a core root").node;
        let mut with_heading = pages
            .iter()
            .filter(|(_, page)| page.lines().any(|line| line == heading));
        let (_, page) = with_heading.next().expect("a page with the heading");
        assert!(with_heading.next().is_none(), "{heading} is on two pages");
        assert_eq!(
            undocumented(page, heading, fields_of(node)),
            Vec::<&str>::new(),
            "add a table row under {heading}"
        );
    }
}

#[test]
fn a_field_with_no_row_in_its_own_section_is_named() {
    let page = "\n## `model`\n\n| `default` | Yes |\n\n## other\n\n| `decision` | No |\n";
    let model = fields_of(&find(ROOTS, "model").expect("a core root").node);
    assert_eq!(
        undocumented(page, "## `model`", model),
        vec![
            "summarizer",
            "decision",
            "permissions",
            "backup",
            "backup_switch"
        ]
    );
}
