use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex};

use servo_agent_plugin_sdk::{Result as SdkResult, SecretEntry};

use super::*;
use crate::plugins;

#[derive(Default)]
struct MemoryStore {
    entries: Mutex<BTreeMap<String, (String, Option<String>)>>,
}

impl MemoryStore {
    fn with(name: &str, value: &str) -> Self {
        Self::with_updated(name, value, None)
    }

    fn with_updated(name: &str, value: &str, updated_at: Option<&str>) -> Self {
        Self {
            entries: Mutex::new(BTreeMap::from([(
                name.to_owned(),
                (value.to_owned(), updated_at.map(str::to_owned)),
            )])),
        }
    }
}

impl SecretStore for MemoryStore {
    fn id(&self) -> &'static str {
        "memory"
    }

    fn get(&self, name: &str) -> SdkResult<Option<SecretValue>> {
        Ok(self
            .entries
            .lock()
            .expect("store lock")
            .get(name)
            .map(|(value, _)| SecretValue::new(value)))
    }

    fn set(&self, name: &str, value: &SecretValue) -> SdkResult<()> {
        if value.expose_secret().chars().any(char::is_control) {
            return Err(SdkError::Secret {
                problem: "the secret value contains a control character".to_owned(),
                hint: "store plain text without newlines or control characters".to_owned(),
            });
        }
        self.entries
            .lock()
            .expect("store lock")
            .insert(name.to_owned(), (value.expose_secret().to_owned(), None));
        Ok(())
    }

    fn remove(&self, name: &str) -> SdkResult<bool> {
        Ok(self
            .entries
            .lock()
            .expect("store lock")
            .remove(name)
            .is_some())
    }

    fn list(&self) -> SdkResult<Vec<SecretEntry>> {
        Ok(self
            .entries
            .lock()
            .expect("store lock")
            .iter()
            .map(|(name, (_, updated_at))| {
                SecretEntry::new(name.clone()).with_updated_at(updated_at.clone())
            })
            .collect())
    }
}

struct FailingStore;

impl SecretStore for FailingStore {
    fn id(&self) -> &'static str {
        "failing"
    }

    fn get(&self, _: &str) -> SdkResult<Option<SecretValue>> {
        Err(SdkError::Secret {
            problem: "the keychain is locked".to_owned(),
            hint: "unlock it and try again".to_owned(),
        })
    }

    fn set(&self, _: &str, _: &SecretValue) -> SdkResult<()> {
        Err(SdkError::Invalid("not used".to_owned()))
    }

    fn remove(&self, _: &str) -> SdkResult<bool> {
        Ok(false)
    }

    fn list(&self) -> SdkResult<Vec<SecretEntry>> {
        Err(SdkError::Invalid("something broke".to_owned()))
    }
}

struct BrokenOut;

impl Write for BrokenOut {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn settings(
    value: serde_json::Value,
) -> BTreeMap<String, serde_json::Map<String, serde_json::Value>> {
    value
        .as_object()
        .map(|object| {
            object
                .iter()
                .map(|(id, config)| (id.clone(), config.as_object().cloned().unwrap_or_default()))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn an_input_keeps_its_inner_text_and_loses_one_trailing_newline() {
    assert_eq!(trim_value("value\n".to_owned()).unwrap(), "value");
    assert_eq!(trim_value("value\r\n".to_owned()).unwrap(), "value");
    assert_eq!(trim_value("value".to_owned()).unwrap(), "value");
    assert_eq!(
        trim_value(" a value \n\n".to_owned()).unwrap(),
        " a value \n"
    );
    assert!(trim_value(String::new()).is_err());
    assert!(trim_value("\n".to_owned()).is_err());
    assert!(trim_value("\r\n".to_owned()).is_err());
}

#[test]
fn tty_reading_prompts_on_the_error_writer_and_stores_the_first_line() {
    let mut input = Cursor::new("sk-live\nsecond line\n");
    let mut prompt = Vec::new();
    let raw = read_value_from(
        "Enter secret value for provider/openai: ",
        &mut input,
        true,
        &mut prompt,
    )
    .unwrap();
    let store = MemoryStore::default();
    let mut out = Vec::new();
    assert_eq!(
        set(&store, "provider/openai", typed(&raw), &mut out).unwrap(),
        0
    );
    assert_eq!(
        store.get("provider/openai").unwrap(),
        Some(SecretValue::new("sk-live"))
    );
    let prompt = String::from_utf8(prompt).unwrap();
    assert!(prompt.contains("provider/openai"), "{prompt}");
    assert!(!prompt.contains('`'), "{prompt}");
    assert!(prompt.ends_with('\n'), "{prompt}");
}

#[test]
fn piped_reading_writes_no_prompt_and_normalizes_once() {
    let mut input = Cursor::new("sk-live\n");
    let mut prompt = Vec::new();
    let raw = read_value_from("provider/openai", &mut input, false, &mut prompt).unwrap();
    assert!(prompt.is_empty());
    let store = MemoryStore::default();
    let mut out = Vec::new();
    assert_eq!(
        set(&store, "provider/openai", typed(&raw), &mut out).unwrap(),
        0
    );
    assert_eq!(
        store.get("provider/openai").unwrap(),
        Some(SecretValue::new("sk-live"))
    );
}

#[test]
fn piped_input_that_keeps_a_control_character_is_rejected_on_the_read_and_store_path() {
    let mut input = Cursor::new("value\n\n");
    let mut prompt = Vec::new();
    let raw = read_value_from("provider/openai", &mut input, false, &mut prompt).unwrap();
    let store = MemoryStore::default();
    let mut out = Vec::new();
    let fail = set(&store, "provider/openai", typed(&raw), &mut out).unwrap_err();
    assert!(fail.message().contains("control character"), "{fail}");
    assert_eq!(store.get("provider/openai").unwrap(), None);
}

#[test]
fn list_prints_a_table_with_last_updated_and_json_with_the_timestamp() {
    let store = MemoryStore::default();
    {
        let mut entries = store.entries.lock().expect("store lock");
        entries.insert(
            "provider/openai".to_owned(),
            (
                "sk-value".to_owned(),
                Some("2026-12-14T12:00:00.000Z".to_owned()),
            ),
        );
        entries.insert(
            "provider/anthropic".to_owned(),
            (
                "sk-other".to_owned(),
                Some("2026-12-10T09:05:00.000Z".to_owned()),
            ),
        );
    }
    let now = "2026-12-14T16:34:00.000Z".parse().unwrap();

    let mut out = Vec::new();
    assert_eq!(ls_at(&store, false, &mut out, now).unwrap(), 0);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "LAST UPDATED                       NAME\n\
             2026-12-10 09:05 UTC (4 days ago)  provider/anthropic\n\
             2026-12-14 12:00 UTC (0 days ago)  provider/openai\n"
    );

    let mut out = Vec::new();
    assert_eq!(ls_at(&store, true, &mut out, now).unwrap(), 0);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "{\"name\":\"provider/anthropic\",\"updated_at\":\"2026-12-10T09:05:00.000Z\"}\n\
             {\"name\":\"provider/openai\",\"updated_at\":\"2026-12-14T12:00:00.000Z\"}\n"
    );
}

#[test]
fn json_listing_writes_store_strings_without_style_markup() {
    let store = MemoryStore::with_updated(
        "provider/`tick`",
        "sk-value",
        Some("2026-12-14T12:00:00.000Z"),
    );
    let now = "2026-12-14T16:34:00.000Z".parse().unwrap();
    let mut out = Vec::new();
    assert_eq!(ls_at(&store, true, &mut out, now).unwrap(), 0);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "{\"name\":\"provider/`tick`\",\"updated_at\":\"2026-12-14T12:00:00.000Z\"}\n"
    );
}

#[test]
fn an_empty_listing_still_shows_the_table_header() {
    let store = MemoryStore::default();
    let mut out = Vec::new();
    assert_eq!(ls(&store, false, &mut out).unwrap(), 0);
    assert_eq!(String::from_utf8(out).unwrap(), "LAST UPDATED  NAME\n");
}

#[cfg(unix)]
#[test]
fn restoring_terminal_settings_consumes_the_saved_state_once() {
    let restore = TerminalRestore {
        saved: Arc::new(Mutex::new(Some("500:5:bf:8a3b".to_owned()))),
    };
    assert_eq!(restore.take().as_deref(), Some("500:5:bf:8a3b"));
    assert!(restore.take().is_none());
}

#[test]
fn update_times_show_utc_date_time_and_whole_days_ago() {
    let now = "2026-12-14T16:34:00.000Z".parse().unwrap();
    assert_eq!(
        updated_cell(Some("2026-12-13T16:34:00.000Z"), now),
        "2026-12-13 16:34 UTC (1 day ago)"
    );
    assert_eq!(
        updated_cell(Some("2026-12-14T17:00:00.000Z"), now),
        "2026-12-14 17:00 UTC (0 days ago)"
    );
    assert_eq!(updated_cell(Some("yesterday"), now), "yesterday");
    assert_eq!(updated_cell(None, now), "unknown");
}

#[test]
fn set_stores_the_trimmed_value_and_prints_only_the_name() {
    let store = MemoryStore::default();
    let mut out = Vec::new();
    assert_eq!(
        set(&store, "provider/openai", typed("sk-value\n"), &mut out).unwrap(),
        0
    );
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "Stored secret provider/openai.\n"
    );
    assert_eq!(
        store.get("provider/openai").unwrap(),
        Some(SecretValue::new("sk-value"))
    );
}

/// A reader that hands `set` what someone typed.
fn typed(raw: &str) -> impl FnOnce(&str) -> Result<(String, ()), Fail> {
    let raw = raw.to_owned();
    move |_| Ok((raw, ()))
}

/// `mcp/` and `github/` hold logins of their plugins, and the store takes its own prefix as
/// optional, so both spellings are refused before anyone is asked for a value.
#[test]
fn set_refuses_a_reserved_name_before_asking_for_a_value() {
    let mcp = "mcp/ prefix is reserved for MCP logins";
    let github = "github/ prefix is reserved for the GitHub sign-in";
    for (name, shown, why) in [
        ("mcp/github", "mcp/github", mcp),
        ("mcp/github/client", "mcp/github/client", mcp),
        ("servo-agent/mcp/github", "mcp/github", mcp),
        ("github/github.com", "github/github.com", github),
    ] {
        let store = MemoryStore::with(shown, "the login");
        let mut asked = false;
        let read = |_: &str| {
            asked = true;
            Ok(("oops".to_owned(), ()))
        };
        let mut out = Vec::new();

        let fail = set(&store, name, read, &mut out).unwrap_err();

        assert_eq!(
            fail.message(),
            format!(
                "{shown} is a reserved secret name (the {why}; store the value under another name)"
            )
        );
        assert!(!asked, "{name} was asked for a value");
        assert!(out.is_empty(), "{out:?}");
        assert_eq!(
            store.get(shown).unwrap(),
            Some(SecretValue::new("the login"))
        );
    }
}

#[test]
fn set_takes_a_name_that_only_resembles_the_reserved_prefix() {
    for name in ["mcp", "mcp-token", "mcpx/token", "team/mcp/token", "github"] {
        let store = MemoryStore::default();

        assert_eq!(
            set(&store, name, typed("sk-value"), &mut Vec::new()).unwrap(),
            0
        );
        assert_eq!(
            store.get(name).unwrap(),
            Some(SecretValue::new("sk-value")),
            "{name}"
        );
    }
}

/// No session captures a test's output.
fn unannounced(_: &str) -> Result<bool, Fail> {
    Ok(false)
}

#[test]
fn the_session_is_told_before_a_byte_is_printed_and_a_refusal_prints_nothing() {
    let store = MemoryStore::with("provider/openai", "sk-value");

    let mut out = Vec::new();
    let mut told = Vec::new();
    let announce = |name: &str| {
        told.push(name.to_owned());
        Ok(true)
    };
    assert_eq!(
        get(&store, "provider/openai", &mut out, announce).unwrap(),
        0
    );
    assert_eq!(told, ["provider/openai"]);
    assert_eq!(out, b"sk-value");

    let mut out = Vec::new();
    let refuse = |_: &str| Err(Fail::new("the session cannot", "so nothing is printed"));
    let fail = get(&store, "provider/openai", &mut out, refuse).unwrap_err();
    assert!(fail.message().contains("the session cannot"), "{fail}");
    assert!(out.is_empty(), "{out:?}");

    let mut told = false;
    let announce = |_: &str| {
        told = true;
        Ok(true)
    };
    assert_eq!(
        get(&store, "missing", &mut Vec::new(), announce).unwrap(),
        1
    );
    assert!(!told, "there is nothing to redact");
}

/// The session read the value it learned by itself, so one replaced in between
/// would be printed past its redaction.
#[test]
fn a_secret_replaced_while_the_session_read_it_is_not_printed() {
    let store = MemoryStore::with("provider/openai", "sk-value");
    let mut out = Vec::new();
    let replace = |name: &str| {
        store
            .set(name, &SecretValue::new("sk-rotated"))
            .expect("stored");
        Ok(true)
    };

    let fail = get(&store, "provider/openai", &mut out, replace).unwrap_err();

    assert!(fail.message().contains("it changed"), "{fail}");
    assert!(out.is_empty(), "{out:?}");
}

#[test]
fn get_prints_only_the_value() {
    let store = MemoryStore::with("provider/openai", "sk-value");
    let mut out = Vec::new();
    assert_eq!(
        get(&store, "provider/openai", &mut out, unannounced).unwrap(),
        0
    );
    assert_eq!(String::from_utf8(out).unwrap(), "sk-value");
}

#[test]
fn a_missing_secret_on_get_exits_one_without_writing_stdout() {
    let store = MemoryStore::default();
    let mut out = Vec::new();
    assert_eq!(
        get(&store, "provider/openai", &mut out, unannounced).unwrap(),
        1
    );
    assert!(out.is_empty());
}

#[test]
fn remove_reports_whether_the_secret_existed() {
    let store = MemoryStore::with("provider/openai", "sk-value");
    let mut out = Vec::new();
    assert_eq!(rm(&store, "provider/openai", &mut out).unwrap(), 0);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "Removed secret provider/openai.\n"
    );

    let mut out = Vec::new();
    assert_eq!(rm(&store, "provider/openai", &mut out).unwrap(), 0);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "No secret named provider/openai.\n"
    );
}

#[test]
fn store_errors_map_to_the_two_line_shape_without_a_value() {
    let fail = ls(&FailingStore, false, &mut Vec::new()).unwrap_err();
    assert!(fail.message().contains("something broke"), "{fail}");
    assert!(fail.message().contains("keychain"), "{fail}");

    let fail = get(
        &FailingStore,
        "provider/openai",
        &mut Vec::new(),
        unannounced,
    )
    .unwrap_err();
    assert_eq!(
        fail.message(),
        "the keychain is locked (unlock it and try again)"
    );
}

#[test]
fn a_closed_stdout_is_a_clean_error() {
    let store = MemoryStore::with("provider/openai", "sk-value");
    let fail = get(&store, "provider/openai", &mut BrokenOut, unannounced).unwrap_err();
    assert!(fail.message().contains("could not be written"), "{fail}");
    assert!(fail.message().contains("redirect stdout"), "{fail}");
}

#[test]
fn the_keychain_store_is_lazy_and_registered_by_default() {
    let set = crate::blocking::block_on(PluginSet::load(
        &plugins::builtins(),
        &settings(serde_json::json!({})),
        plugins::REQUIRED,
        "servo",
    ))
    .expect("loads");
    let store = store_of(&set).expect("the default build has the secrets plugin");
    assert_eq!(store.id(), "keychain");
    // Unit tests compose an isolated in-memory store, so round-tripping a
    // secret cannot read the developer's real index or open the OS keychain.
    store
        .set("provider/test", &SecretValue::new("fixture-secret-value"))
        .expect("the test build stores secrets in memory");
    assert_eq!(
        store
            .get("provider/test")
            .expect("the test build reads secrets from memory")
            .expect("the stored value")
            .expose_secret(),
        "fixture-secret-value"
    );
}

#[test]
fn a_disabled_secrets_plugin_reports_how_to_enable_it() {
    let set = crate::blocking::block_on(PluginSet::load(
        &plugins::builtins(),
        &settings(serde_json::json!({ "secrets": { "disabled": true } })),
        plugins::REQUIRED,
        "servo",
    ))
    .expect("loads with secrets disabled");
    let ls = crate::verbs::resolve(crate::args::HelpTopic::Secret, "ls").expect("a verb");
    let fail = crate::app::require_plugin(&set, ls.plugin).expect_err("no store");
    assert!(
        fail.message().contains("secrets plugin is disabled"),
        "{fail}"
    );
    assert!(
        fail.message()
            .contains("turn it on with servo plugin enable secrets"),
        "{}",
        fail.message()
    );
}

#[test]
fn a_missing_secrets_plugin_names_the_build() {
    let set = crate::blocking::block_on(PluginSet::load(
        &[Arc::new(servo_agent_core::CorePlugin) as Arc<dyn servo_agent_plugin_sdk::Plugin>],
        &settings(serde_json::json!({})),
        &[],
        "servo",
    ))
    .expect("loads without secrets");
    let fail = store_of(&set).err().expect("no store");
    assert!(fail.message().contains("no secrets plugin"), "{fail}");
}

#[test]
fn a_store_failure_without_secret_context_still_points_at_the_keychain() {
    let mut out = Vec::new();

    let fail = ls(&FailingStore, false, &mut out).expect_err("the store failed");

    assert!(
        fail.message().starts_with("the secret store failed: "),
        "{}",
        fail.message()
    );
    assert!(fail.message().contains("something broke"), "{fail}");
    assert!(out.is_empty());
}

#[test]
fn input_that_is_not_utf8_is_refused_without_echoing_it() {
    let mut reader = Cursor::new(b"topsecret\xff\n".to_vec());
    let mut prompt = Vec::new();

    let fail = read_value_from("token", &mut reader, false, &mut prompt).expect_err("refused");

    assert!(fail.message().contains("could not be read"), "{fail}");
    assert!(!fail.to_string().contains("topsecret"), "{fail}");
}

/// A signal at the prompt has to leave the process, not the terminal, in a bad
/// state: the watcher restores echo and exits the way an interrupted command does.
#[cfg(unix)]
#[test]
fn an_interrupt_at_the_secret_prompt_exits_130() {
    const CHILD: &str = "SERVO_CLI_TEST_INTERRUPT";
    if std::env::var_os(CHILD).is_some() {
        let restore = TerminalRestore {
            saved: Arc::new(Mutex::new(None)),
        };
        let _watcher = InterruptWatcher::install(restore).expect("the watcher starts");
        let sent = Process::new("kill")
            .args(["-INT", &std::process::id().to_string()])
            .status()
            .expect("kill runs");
        assert!(sent.success());
        std::thread::sleep(std::time::Duration::from_secs(30));
        panic!("the interrupt was not acted on");
    }

    let status = Process::new(std::env::current_exe().expect("test binary"))
        .args([
            "secrets::tests::an_interrupt_at_the_secret_prompt_exits_130",
            "--exact",
            "--test-threads=1",
        ])
        .env(CHILD, "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("the child runs");

    assert_eq!(status.code(), Some(130), "{status:?}");
}

#[cfg(unix)]
#[test]
fn a_prompt_that_ends_stops_its_interrupt_watcher() {
    let restore = TerminalRestore {
        saved: Arc::new(Mutex::new(None)),
    };
    let watcher = InterruptWatcher::install(restore.clone()).expect("the watcher starts");
    let mut echo = EchoGuard {
        active: Some(ActiveEcho { restore, watcher }),
    };

    echo.restore_echo();
    // Dropping joins the watcher thread; a watcher that ignored its stop signal
    // would hang here.
    drop(echo);
}
