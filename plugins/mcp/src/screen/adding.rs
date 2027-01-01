//! Adding a server on the `/mcp` page, one question after the other.

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{
    ConfigScope, OpenPage, PageAnswer, PageChoice, PageField, PagePart, PagePreview, PageQuestion,
    Result, SecretValue, SecretsHandle,
};
use url::Url;

use super::Screen;
use super::listing::{TITLE, place};
use crate::changes;
use crate::config::{MAX_NAME_LEN, ServerDef, is_valid_name};
use crate::error::{Kind, McpError};
use crate::slash::split_words;
use crate::surface::{AddRequest, server_from_json};

/// The name a definition has before the person chose one.
const UNNAMED: &str = "server";

/// How Servo reaches the server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Way {
    #[default]
    Web,
    Program,
    Json,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Way,
    Address,
    Program,
    Variable,
    Key,
    Json,
    Name,
    Scope,
}

/// What is known of the server so far.
#[derive(Default)]
struct Draft {
    way: Option<Way>,
    address: String,
    program: String,
    variable: String,
    /// Held here only until it is stored.
    key: String,
    json: String,
    name: String,
}

impl Draft {
    /// The questions there are, going by the answers so far.
    fn steps(&self) -> Vec<Step> {
        let mut steps = vec![Step::Way];
        match self.way {
            None => return steps,
            Some(Way::Web) => steps.push(Step::Address),
            Some(Way::Program) => {
                steps.extend([Step::Program, Step::Variable]);
                if !self.variable.is_empty() {
                    steps.push(Step::Key);
                }
            }
            Some(Way::Json) => steps.push(Step::Json),
        }
        if self.way != Some(Way::Json) || named_in(&self.json).is_none() {
            steps.push(Step::Name);
        }
        steps.push(Step::Scope);
        steps
    }

    fn question(&self, step: Step) -> PageQuestion {
        let title = match step {
            Step::Way => "How do you reach it?",
            Step::Address => "What is its address?",
            Step::Program => "What starts it?",
            Step::Variable => "Does it need a key?",
            Step::Key => "What is the key?",
            Step::Json => "Paste the JSON from its docs",
            Step::Name => "What should it be called?",
            Step::Scope => "Which projects can use it?",
        };
        let question = PageQuestion::new(title);
        let typed = |text: &str, hint: &str, note: &str| {
            question
                .clone()
                .with_text(vec![PagePart::note(note)])
                .with_field(Some(PageField::new(text).with_hint(hint.to_owned())))
                .with_verb(Some("Next".to_owned()))
        };
        match step {
            Step::Way => question
                .with_start(self.way.unwrap_or_default() as usize)
                .with_choices(vec![
                    PageChoice::new("Web address")
                        .with_note("Such as https://mcp.linear.app/mcp".to_owned()),
                    PageChoice::new("Program on this computer")
                        .with_note("Such as npx or a path".to_owned()),
                    PageChoice::new("Paste JSON")
                        .with_note("From the server's own docs".to_owned()),
                ]),
            Step::Address => typed(
                &self.address,
                "https://",
                "If it needs a login, Servo asks for it afterwards.",
            ),
            Step::Program => typed(
                &self.program,
                "npx -y some-server",
                "It runs with your rights, or in the sandbox if you add it to this project.",
            ),
            Step::Variable => typed(
                &self.variable,
                "Name of the variable, such as CALENDAR_TOKEN",
                "Leave this empty if it doesn't.",
            ),
            Step::Key => {
                let note = "The key goes to your keychain, not into the config file.";
                let field = PageField::new(&self.key)
                    .with_hint(format!("The value of {}", self.variable))
                    .with_secret(true);
                question
                    .with_text(vec![PagePart::note(note)])
                    .with_field(Some(field))
                    .with_verb(Some("Next".to_owned()))
            }
            Step::Json => typed(
                &self.json,
                "{ \"mcpServers\": { ... } }",
                "One server at a time. Nothing is written yet.",
            ),
            Step::Name => {
                let name = match self.name.is_empty() {
                    true => self.guess(),
                    false => self.name.clone(),
                };
                let sees = PagePreview::new(|name| {
                    vec![PagePart::note(format!("The model sees it as mcp-{name}."))]
                });
                question
                    .with_field(Some(PageField::new(name).with_preview(Some(sees))))
                    .with_verb(Some("Next".to_owned()))
            }
            Step::Scope => question
                .with_verb(Some("Add".to_owned()))
                .with_choices(vec![
                    PageChoice::new("All your projects").with_note("Your own config".to_owned()),
                    PageChoice::new("This project").with_note(
                        ".servo.json, which others who use the project get too".to_owned(),
                    ),
                ]),
        }
    }

    /// Take the answer to a question before the last one, or say why it cannot be taken.
    fn take(
        &mut self,
        step: Step,
        answer: PageAnswer,
        taken: impl Fn(&str) -> bool,
    ) -> std::result::Result<(), String> {
        let text = match answer {
            PageAnswer::Chosen(way) => {
                self.way = [Way::Web, Way::Program, Way::Json].get(way).copied();
                return Ok(());
            }
            PageAnswer::Typed(text) => text.trim().to_owned(),
            _ => return Ok(()),
        };
        let exists = |name: &str| format!("There is already a server called {name}");
        match step {
            Step::Address => {
                self.address = text;
                if !self.address.starts_with("https://") && !self.address.starts_with("http://") {
                    return Err("Give an address that starts with https://".to_owned());
                }
                self.def(UNNAMED, None).map_err(problem)?;
            }
            Step::Program => {
                self.program = text;
                if self.program.is_empty() {
                    return Err("Give the program that starts it".to_owned());
                }
                self.def(UNNAMED, None).map_err(problem)?;
            }
            Step::Variable => {
                self.variable = text;
                let mut chars = self.variable.chars();
                let starts = chars
                    .next()
                    .is_none_or(|c| c.is_ascii_alphabetic() || c == '_');
                if !starts || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    return Err("A variable's name has only letters, digits and _".to_owned());
                }
            }
            Step::Key => {
                self.key = text;
                if self.key.is_empty() {
                    return Err("Give the key, or go back and leave the name empty".to_owned());
                }
            }
            Step::Json => {
                self.json = text;
                let named = named_in(&self.json);
                self.def(named.as_deref().unwrap_or(UNNAMED), None)
                    .map_err(problem)?;
                if let Some(name) = named.filter(|name| taken(name)) {
                    return Err(exists(&name));
                }
            }
            Step::Name => {
                self.name = text;
                if self.name.len() > MAX_NAME_LEN {
                    return Err(format!("Use at most {MAX_NAME_LEN} characters"));
                }
                if !is_valid_name(&self.name) {
                    return Err("Use small letters, digits and single hyphens".to_owned());
                }
                if taken(&self.name) {
                    return Err(exists(&self.name));
                }
            }
            Step::Way | Step::Scope => {}
        }
        Ok(())
    }

    /// The name it gets.
    fn name(&self) -> String {
        match self.way {
            Some(Way::Json) => named_in(&self.json).unwrap_or_else(|| self.name.clone()),
            _ => self.name.clone(),
        }
    }

    /// The server as config has it, whose key is stored as `secret`.
    fn def(&self, name: &str, secret: Option<&str>) -> std::result::Result<ServerDef, McpError> {
        let mut request = AddRequest::new(name);
        match self.way {
            Some(Way::Json) => return server_from_json(Some(name), &whole(&self.json)),
            Some(Way::Program) => {
                request.program(split_words(&self.program)?);
                if let Some(secret) = secret {
                    request.flag("env-secret", &format!("{}={secret}", self.variable))?;
                }
            }
            _ => request.flag("url", &self.address)?,
        }
        request.build().map(|(def, _)| def)
    }

    /// A name that goes by what the server is.
    fn guess(&self) -> String {
        let word = match self.way {
            Some(Way::Web) => {
                let url = Url::parse(&self.address).ok();
                let host = url.as_ref().and_then(Url::host_str).unwrap_or_default();
                let common = [
                    "mcp", "www", "api", "com", "app", "dev", "io", "net", "org", "ai", "co",
                ];
                let mut words = host.split('.').filter(|word| !common.contains(word));
                words.next().unwrap_or_default().to_owned()
            }
            _ => {
                let words = split_words(&self.program).unwrap_or_default();
                let runs = [
                    "npx", "uvx", "bunx", "node", "python", "python3", "docker", "run",
                ];
                let mut words = words
                    .iter()
                    .filter(|word| !word.starts_with('-') && !runs.contains(&word.as_str()));
                let word = words.next().map(String::as_str).unwrap_or_default();
                let word = word.rsplit('/').next().unwrap_or_default();
                word.split('@').next().unwrap_or_default().to_owned()
            }
        };
        let words = word.to_lowercase();
        let words = words
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|word| !word.is_empty() && !["mcp", "server"].contains(word));
        let mut name = String::new();
        for word in words {
            let longer = match name.is_empty() {
                true => word.to_owned(),
                false => format!("{name}-{word}"),
            };
            if longer.len() > MAX_NAME_LEN {
                break;
            }
            name = longer;
        }
        match is_valid_name(&name) {
            true => name,
            false => UNNAMED.to_owned(),
        }
    }
}

/// Why an answer is refused, for a person who sees the question.
fn problem(error: McpError) -> String {
    match error.kind() {
        Kind::Usage | Kind::Config if !error.hints_at_command() => {
            format!("{} ({})", error.problem(), error.hint())
        }
        _ => error.problem().to_owned(),
    }
}

/// `text` as the object that documentation shows, when it is what is inside one: a server
/// by its name.
fn whole(text: &str) -> String {
    let value: Option<Value> = serde_json::from_str(text).ok();
    let object = value.as_ref().and_then(Value::as_object);
    let inner = object.filter(|object| {
        let fields = ["mcpServers", "command", "url"];
        !fields.iter().any(|field| object.contains_key(*field))
            && object.len() == 1
            && object.values().all(Value::is_object)
    });
    match inner {
        Some(servers) => json!({ "mcpServers": servers }).to_string(),
        None => text.to_owned(),
    }
}

/// The name that the JSON gives the server.
fn named_in(text: &str) -> Option<String> {
    let value: Value = serde_json::from_str(&whole(text)).ok()?;
    let servers = value.get("mcpServers")?.as_object()?;
    (servers.len() == 1).then(|| servers.keys().next().cloned())?
}

/// Store `key` under a name that goes by `server`, and say which. A key that is stored
/// already is left alone.
fn store_key(
    secrets: &SecretsHandle,
    server: &str,
    key: &str,
) -> std::result::Result<String, McpError> {
    let failed = |error: servo_agent_plugin_sdk::Error| {
        McpError::new(
            Kind::Request,
            format!("the key could not be stored: {}", error.message()),
            "check that the secret store is available, then try again",
        )
    };
    let Some(store) = secrets.store() else {
        return Err(McpError::new(
            Kind::Config,
            "the key cannot be stored: this build has no secret store",
            "enable the secrets plugin, then try again",
        ));
    };
    let held = store.list().map_err(failed)?;
    let name = std::iter::once(format!("mcp-{server}"))
        .chain((2..).map(|n| format!("mcp-{server}-{n}")))
        .find(|name| held.iter().all(|held| held.name != *name))
        .unwrap_or_default();
    store.set(&name, &SecretValue::new(key)).map_err(failed)?;
    Ok(name)
}

impl Screen<'_> {
    /// Ask what a server is and add it.
    pub(super) async fn add(&mut self, page: &dyn OpenPage) -> Result<()> {
        let mut draft = Draft::default();
        let mut at = 0;
        let mut error = None;
        loop {
            let steps = draft.steps();
            let Some(step) = steps.get(at).copied() else {
                return Ok(());
            };
            let mut path = vec![TITLE.to_owned(), "Add a server".to_owned()];
            if draft.way.is_some() && at > 0 {
                path.push(format!("Step {} of {}", at + 1, steps.len()));
            }
            let question = draft.question(step).with_path(path);
            let asked = question.with_error(error.take());
            let Some(answer) = self.ask(page, asked).await else {
                if at == 0 {
                    return Ok(());
                }
                at -= 1;
                continue;
            };
            if step == Step::Scope {
                let scope = match answer {
                    PageAnswer::Chosen(1) => ConfigScope::Project,
                    _ => ConfigScope::User,
                };
                match self.write(page, &draft, scope).await {
                    Ok(()) => return Ok(()),
                    Err(refused) => error = Some(refused.message().to_owned()),
                }
                continue;
            }
            let resolved = &self.setup.resolved;
            let changed = &self.changed;
            let taken = |name: &str| resolved.servers.contains_key(name) || changed.contains(name);
            match draft.take(step, answer, taken) {
                Ok(()) => {
                    at += 1;
                    // The name goes by what is typed before it.
                    if matches!(step, Step::Address | Step::Program) {
                        draft.name.clear();
                    }
                }
                Err(refused) => error = Some(refused),
            }
        }
    }

    /// Store the key, write the entry, and start the server.
    async fn write(
        &mut self,
        page: &dyn OpenPage,
        draft: &Draft,
        scope: ConfigScope,
    ) -> Result<()> {
        let name = draft.name();
        let secret = match draft.way == Some(Way::Program) && !draft.variable.is_empty() {
            true => {
                let (server, key) = (name.clone(), draft.key.clone());
                let stored = changes::with_secrets(&self.setup.secrets, move |secrets| {
                    store_key(secrets, &server, &key)
                });
                Some(stored.await?)
            }
            false => None,
        };
        let written = match draft.def(&name, secret.as_deref()) {
            Ok(def) => changes::add(self.services, &self.setup.resolved, &def, scope).await,
            Err(error) => Err(changes::spoken(error)),
        };
        let file = match written {
            Ok(file) => file,
            Err(error) => {
                // Nothing refers to the key, so it does not stay behind.
                if let Some(secret) = secret {
                    let forget = changes::with_secrets(&self.setup.secrets, move |secrets| {
                        Ok(secrets.store().map(|store| store.remove(&secret)))
                    });
                    let _ = forget.await;
                }
                return Err(error);
            }
        };
        let said = format!("Added {name} to {}.", place(&file));
        self.apply(page, &name, &said, true).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
