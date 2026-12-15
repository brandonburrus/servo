//! `servo secret`: list, store, show, and remove keychain-backed secrets.
//!
//! Only the plugin set is loaded, never a model or a provider credential, so
//! managing secrets works before a key exists. Values are read from stdin and
//! printed only by `get`; no value reaches an error message.

use std::io::{self, BufRead, IsTerminal, Write};
use std::process::Command as Process;
use std::sync::Arc;

use servo_agent_core::PluginSet;
use servo_agent_sdk::{Error as SdkError, SecretStore, SecretValue};

use crate::args::{Fail, SecretArgs};
use crate::style;

/// Run one `servo secret` form. Usage, configuration, and keychain failures
/// use the CLI's two-line error and exit 2; a missing secret on `get` exits 1
/// after printing the same two-line error shape.
pub(crate) fn run(args: SecretArgs) -> Result<u8, Fail> {
    let plugins = crate::app::load_plugins()?;
    let store = store_of(&plugins)?;
    let mut stdout = io::stdout().lock();
    match args {
        SecretArgs::Ls { json } => ls(store.as_ref(), json, &mut stdout),
        SecretArgs::Set { name } => {
            let raw = read_value(&name)?;
            set(store.as_ref(), &name, raw, &mut stdout)
        }
        SecretArgs::Get { name } => get(store.as_ref(), &name, &mut stdout),
        SecretArgs::Rm { name } => rm(store.as_ref(), &name, &mut stdout),
    }
}

/// The registered store, or a two-line error naming a disabled plugin and how
/// to turn it back on.
fn store_of(set: &PluginSet) -> Result<Arc<dyn SecretStore>, Fail> {
    if let Some(store) = set.secret_store() {
        return Ok(store);
    }
    let disabled = set
        .installed()
        .iter()
        .find(|installed| installed.manifest.id == "secrets")
        .is_some_and(|installed| !installed.enabled);
    if disabled {
        Err(Fail::new(
            "the `secrets` plugin is disabled, so no secret store is available",
            "remove `plugin.secrets.disabled` from your config to enable it",
        ))
    } else {
        Err(Fail::new(
            "this build has no `secrets` plugin, so no secret store is available",
            "build with the `secrets` plugin linked",
        ))
    }
}

fn store_error(error: SdkError) -> Fail {
    match error {
        SdkError::Secret { problem, hint } => Fail::new(problem, hint),
        other => Fail::new(
            format!("the secret store failed: {other}"),
            "check that the system keychain is available",
        ),
    }
}

fn ls(store: &dyn SecretStore, json: bool, out: &mut dyn Write) -> Result<u8, Fail> {
    let names = store.list().map_err(store_error)?;
    for name in names {
        let line = if json {
            serde_json::json!({ "name": name }).to_string()
        } else {
            name
        };
        writeln!(out, "{}", style::stdout(&line)).map_err(write_error)?;
    }
    out.flush().map_err(write_error)?;
    Ok(0)
}

fn set(store: &dyn SecretStore, name: &str, raw: String, out: &mut dyn Write) -> Result<u8, Fail> {
    let value = SecretValue::new(trim_value(raw)?);
    store.set(name, &value).map_err(store_error)?;
    writeln!(
        out,
        "{}",
        style::stdout(format_args!("Stored secret `{name}`."))
    )
    .map_err(write_error)?;
    out.flush().map_err(write_error)?;
    Ok(0)
}

fn get(store: &dyn SecretStore, name: &str, out: &mut dyn Write) -> Result<u8, Fail> {
    match store.get(name).map_err(store_error)? {
        Some(value) => {
            out.write_all(value.expose_secret().as_bytes())
                .map_err(write_error)?;
            out.flush().map_err(write_error)?;
            Ok(0)
        }
        None => {
            let fail = Fail::new(
                format!("the secret `{name}` is not in the keychain"),
                format!("store it with `servo secret set {name}`"),
            );
            fail.print();
            Ok(1)
        }
    }
}

fn rm(store: &dyn SecretStore, name: &str, out: &mut dyn Write) -> Result<u8, Fail> {
    let line = if store.remove(name).map_err(store_error)? {
        format!("Removed secret `{name}`.")
    } else {
        format!("No secret named `{name}`.")
    };
    writeln!(out, "{}", style::stdout(&line)).map_err(write_error)?;
    out.flush().map_err(write_error)?;
    Ok(0)
}

fn write_error(error: io::Error) -> Fail {
    Fail::new(
        format!("the output could not be written: {error}"),
        "redirect stdout to a file or pipe",
    )
}

/// Read the value from stdin, trimming one trailing newline and rejecting an
/// empty result. On a terminal the prompt goes to stderr and echo is off.
fn read_value(name: &str) -> Result<String, Fail> {
    let tty = io::stdin().is_terminal();
    let _echo = EchoGuard::quiet(tty);
    let mut stdin = io::stdin().lock();
    let mut stderr = io::stderr().lock();
    let result = read_value_from(name, &mut stdin, tty, &mut stderr);
    drop(_echo);
    result
}

fn read_value_from(
    name: &str,
    reader: &mut dyn BufRead,
    tty: bool,
    prompt: &mut dyn Write,
) -> Result<String, Fail> {
    if tty {
        write!(
            prompt,
            "{}",
            style::stderr(format_args!("Enter secret value for `{name}`: "))
        )
        .map_err(write_error)?;
        prompt.flush().map_err(write_error)?;
    }
    let mut raw = String::new();
    let read = if tty {
        reader.read_line(&mut raw)
    } else {
        reader.read_to_string(&mut raw)
    };
    read.map_err(|error| {
        Fail::new(
            format!("the secret value could not be read from stdin: {error}"),
            "pass the value on stdin",
        )
    })?;
    if tty {
        writeln!(prompt).map_err(write_error)?;
        prompt.flush().map_err(write_error)?;
    }
    trim_value(raw)
}

/// Remove one trailing line ending and refuse an empty value.
fn trim_value(mut raw: String) -> Result<String, Fail> {
    if let Some(stripped) = raw.strip_suffix('\n') {
        raw = stripped.strip_suffix('\r').unwrap_or(stripped).to_owned();
    }
    if raw.is_empty() {
        return Err(Fail::new(
            "the secret value is empty",
            "pass the value on stdin, without a trailing newline if you like",
        ));
    }
    Ok(raw)
}

/// Turn terminal echo back on however the read ends.
struct EchoGuard {
    active: bool,
}

impl EchoGuard {
    fn quiet(tty: bool) -> Self {
        #[cfg(unix)]
        {
            if tty {
                let quiet = Process::new("stty")
                    .arg("-echo")
                    .status()
                    .is_ok_and(|status| status.success());
                return Self { active: quiet };
            }
        }
        let _ = tty;
        Self { active: false }
    }
}

impl Drop for EchoGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if self.active {
            let _ = Process::new("stty").arg("echo").status();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::Cursor;
    use std::sync::{Arc, Mutex};

    use servo_agent_sdk::Result as SdkResult;

    use super::*;
    use crate::plugins;

    #[derive(Default)]
    struct MemoryStore {
        entries: Mutex<BTreeMap<String, String>>,
    }

    impl MemoryStore {
        fn with(name: &str, value: &str) -> Self {
            Self {
                entries: Mutex::new(BTreeMap::from([(name.to_owned(), value.to_owned())])),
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
                .map(SecretValue::new))
        }

        fn set(&self, name: &str, value: &SecretValue) -> SdkResult<()> {
            self.entries
                .lock()
                .expect("store lock")
                .insert(name.to_owned(), value.expose_secret().to_owned());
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

        fn list(&self) -> SdkResult<Vec<String>> {
            Ok(self
                .entries
                .lock()
                .expect("store lock")
                .keys()
                .cloned()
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

        fn list(&self) -> SdkResult<Vec<String>> {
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
                    .map(|(id, config)| {
                        (id.clone(), config.as_object().cloned().unwrap_or_default())
                    })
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
    fn tty_reading_prompts_on_the_error_writer_and_returns_the_value() {
        let mut input = Cursor::new("sk-live\nsecond line\n");
        let mut prompt = Vec::new();
        let value = read_value_from("provider/openai", &mut input, true, &mut prompt).unwrap();
        assert_eq!(value, "sk-live");
        let prompt = String::from_utf8(prompt).unwrap();
        assert!(prompt.contains("provider/openai"), "{prompt}");
        assert!(!prompt.contains('`'), "{prompt}");
        assert!(prompt.ends_with('\n'), "{prompt}");
    }

    #[test]
    fn piped_reading_writes_no_prompt() {
        let mut input = Cursor::new("sk-live");
        let mut prompt = Vec::new();
        let value = read_value_from("provider/openai", &mut input, false, &mut prompt).unwrap();
        assert_eq!(value, "sk-live");
        assert!(prompt.is_empty());
    }

    #[test]
    fn list_prints_names_plainly_or_as_json() {
        let store = MemoryStore::with("provider/openai", "sk-value");
        let mut out = Vec::new();
        assert_eq!(ls(&store, false, &mut out).unwrap(), 0);
        assert_eq!(String::from_utf8(out).unwrap(), "provider/openai\n");

        let mut out = Vec::new();
        assert_eq!(ls(&store, true, &mut out).unwrap(), 0);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "{\"name\":\"provider/openai\"}\n"
        );
    }

    #[test]
    fn set_stores_the_trimmed_value_and_prints_only_the_name() {
        let store = MemoryStore::default();
        let mut out = Vec::new();
        assert_eq!(
            set(&store, "provider/openai", "sk-value\n".to_owned(), &mut out).unwrap(),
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

    #[test]
    fn get_prints_only_the_value() {
        let store = MemoryStore::with("provider/openai", "sk-value");
        let mut out = Vec::new();
        assert_eq!(get(&store, "provider/openai", &mut out).unwrap(), 0);
        assert_eq!(String::from_utf8(out).unwrap(), "sk-value");
    }

    #[test]
    fn a_missing_secret_on_get_exits_one_without_writing_stdout() {
        let store = MemoryStore::default();
        let mut out = Vec::new();
        assert_eq!(get(&store, "provider/openai", &mut out).unwrap(), 1);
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

        let fail = get(&FailingStore, "provider/openai", &mut Vec::new()).unwrap_err();
        assert_eq!(
            fail.message(),
            "the keychain is locked (unlock it and try again)"
        );
    }

    #[test]
    fn a_closed_stdout_is_a_clean_error() {
        let store = MemoryStore::with("provider/openai", "sk-value");
        let fail = get(&store, "provider/openai", &mut BrokenOut).unwrap_err();
        assert!(fail.message().contains("could not be written"), "{fail}");
        assert!(fail.message().contains("redirect stdout"), "{fail}");
    }

    #[test]
    fn the_keychain_store_is_lazy_and_registered_by_default() {
        let set = PluginSet::load(
            &plugins::builtins(),
            &settings(serde_json::json!({})),
            plugins::REQUIRED,
        )
        .expect("loads");
        let store = store_of(&set).expect("the default build has the secrets plugin");
        assert_eq!(store.id(), "keychain");
    }

    #[test]
    fn a_disabled_secrets_plugin_reports_how_to_enable_it() {
        let set = PluginSet::load(
            &plugins::builtins(),
            &settings(serde_json::json!({ "secrets": { "disabled": true } })),
            plugins::REQUIRED,
        )
        .expect("loads with secrets disabled");
        let fail = store_of(&set).err().expect("no store");
        assert!(
            fail.message().contains("`secrets` plugin is disabled"),
            "{fail}"
        );
        assert!(fail.message().contains("plugin.secrets.disabled"), "{fail}");
    }

    #[test]
    fn a_missing_secrets_plugin_names_the_build() {
        let set = PluginSet::load(
            &[Arc::new(servo_agent_core::CorePlugin) as Arc<dyn servo_agent_sdk::Plugin>],
            &settings(serde_json::json!({})),
            &[],
        )
        .expect("loads without secrets");
        let fail = store_of(&set).err().expect("no store");
        assert!(fail.message().contains("no `secrets` plugin"), "{fail}");
    }
}
