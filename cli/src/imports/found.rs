//! Reading what each tool keeps of a person's own setup.

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use servo_agent_core::parse_jsonc;
use servo_agent_plugin_context_files::unlimited_rule;
use servo_agent_plugin_sdk::{AGENT_DEFINITION_PARENTS, SKILL_PARENTS, shown_path};

use super::Tool;
use super::rules::{OTHER_TOOLS, OVERRULED, Rules, UNREADABLE};
use super::servers::{self, Refused, Server};
use super::starlark::prefix_rules;

/// The most of a file that is read. `~/.claude.json` has the history of every project in it.
const MAX_BYTES: u64 = 64 << 20;
/// The most of a file of instructions, all of which would go into one that is cut.
const MAX_TEXT: u64 = 1 << 20;

/// What was found of one tool.
#[derive(Clone, Debug)]
pub(super) struct Setup {
    pub(super) tool: Tool,
    pub(super) instructions: Option<Instructions>,
    pub(super) servers: Vec<Server>,
    pub(super) refused: Vec<Refused>,
    pub(super) rules: Rules,
    /// Folders of skills and agents that Servo reads where they are.
    pub(super) works: Vec<Counted>,
    /// What stays behind.
    pub(super) left: Vec<Left>,
}

/// The text of a tool's files of instructions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Instructions {
    /// The files as a person writes them.
    pub(super) from: Vec<String>,
    pub(super) text: String,
}

/// How many there are of something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Counted {
    pub(super) one: &'static str,
    pub(super) many: &'static str,
    pub(super) count: usize,
}

impl Counted {
    pub(super) fn text(&self) -> String {
        let noun = if self.count == 1 { self.one } else { self.many };
        format!("{} {noun}", self.count)
    }
}

/// Something that is not copied, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Left {
    pub(super) what: What,
    pub(super) why: String,
    /// Each in its own words, when there are any.
    pub(super) items: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum What {
    Counted(Counted),
    Named(String),
}

impl Left {
    fn counted(one: &'static str, many: &'static str, items: Vec<String>, why: &str) -> Self {
        let count = items.len();
        Self {
            what: What::Counted(Counted { one, many, count }),
            why: why.to_owned(),
            items,
        }
    }

    fn named(name: impl Into<String>, why: impl Into<String>) -> Self {
        Self {
            what: What::Named(name.into()),
            why: why.into(),
            items: Vec::new(),
        }
    }
}

/// Reads the files of one tool below `home`.
struct Reader<'a> {
    home: &'a Path,
    setup: Setup,
}

/// Everything of `tool` in the home folder `home`.
pub(super) fn setup(tool: Tool, home: &Path) -> Setup {
    let mut reader = Reader {
        home,
        setup: Setup {
            tool,
            instructions: None,
            servers: Vec::new(),
            refused: Vec::new(),
            rules: Rules::default(),
            works: Vec::new(),
            left: Vec::new(),
        },
    };
    match tool {
        Tool::Claude => reader.claude(),
        Tool::Codex => reader.codex(),
        Tool::Cursor => reader.cursor(),
        Tool::Copilot => reader.copilot(),
        Tool::OpenCode => reader.opencode(),
        Tool::Pi => reader.pi(),
    }
    reader.skills_and_agents();
    reader.rules_left();
    reader.setup
}

impl Reader<'_> {
    fn claude(&mut self) {
        let mut files = vec![self.at(".claude/CLAUDE.md")];
        files.extend(self.below(".claude/rules", "md"));
        self.instructions(&files, Some("paths"));
        if let Some(state) = self.json(".claude.json") {
            self.servers(state.get("mcpServers"));
        }
        let settings = self.json(".claude/settings.json").unwrap_or_default();
        if let Some(Value::Object(permissions)) = settings.get("permissions") {
            self.setup.rules = Rules::of_claude(permissions);
        }
        self.hooks(settings.get("hooks"));
        self.stays(&[
            ("model", settings.contains_key("model")),
            ("theme", settings.contains_key("theme")),
            ("keys", self.has(".claude/keybindings.json")),
            ("sign-in", self.has(".claude/.credentials.json")),
            ("conversations", self.has(".claude/projects")),
        ]);
    }

    fn codex(&mut self) {
        self.instructions(&[self.at(".codex/AGENTS.md")], None);
        let config = self.toml(".codex/config.toml").unwrap_or_default();
        self.servers(config.get("mcp_servers"));
        let mut rules = Vec::new();
        for file in self.below(".codex/rules", "rules") {
            match self
                .read(&file, MAX_TEXT)
                .and_then(|text| prefix_rules(&text.unwrap_or_default()))
            {
                Ok(read) => rules.extend(read),
                Err(problem) => self.broken(&file, &problem),
            }
        }
        self.setup.rules = Rules::of_codex(&rules);
        let hooks = config.get("hooks").cloned();
        let hooks = hooks.or_else(|| self.json(".codex/hooks.json")?.remove("hooks"));
        self.hooks(hooks.as_ref());
        self.stays(&[
            ("model", config.contains_key("model")),
            ("sign-in", self.has(".codex/auth.json")),
            ("memories", self.has(".codex/memories")),
            ("conversations", self.has(".codex/sessions")),
        ]);
    }

    fn cursor(&mut self) {
        if let Some(config) = self.json(".cursor/mcp.json") {
            self.servers(config.get("mcpServers"));
        }
        let why = "Cursor keeps them in its own database";
        self.setup.left.push(Left::named("User rules", why));
        let hooks = self.json(".cursor/hooks.json");
        self.hooks(hooks.as_ref().and_then(|hooks| hooks.get("hooks")));
    }

    fn copilot(&mut self) {
        let mut files = vec![self.at(".copilot/copilot-instructions.md")];
        files.extend(self.below(".copilot/instructions", "md"));
        self.instructions(&files, Some("applyTo"));
        if let Some(config) = self.json(".copilot/mcp-config.json") {
            self.servers(config.get("mcpServers"));
        }
        if self.has(".copilot/permissions-config.json") {
            let why = "Copilot keeps them for each folder";
            self.setup.left.push(Left::named("Saved approvals", why));
        }
        let config = self.json(".copilot/config.json").unwrap_or_default();
        self.hooks(config.get("hooks"));
        self.stays(&[
            ("model", config.contains_key("model")),
            ("theme", config.contains_key("theme")),
            ("conversations", self.has(".copilot/session-state")),
        ]);
    }

    fn opencode(&mut self) {
        const FOLDER: &str = ".config/opencode";
        self.instructions(&[self.at(".config/opencode/AGENTS.md")], None);
        let mut config = Map::new();
        for name in ["opencode.json", "opencode.jsonc"] {
            config.extend(self.json(&format!("{FOLDER}/{name}")).unwrap_or_default());
        }
        let mcp = config.get("mcp").and_then(Value::as_object);
        match mcp.and_then(|mcp| mcp.get("servers")) {
            Some(servers) => self.servers(Some(servers)),
            None if mcp.is_some_and(|mcp| !mcp.is_empty()) => {
                let why = "they are in the format of an older OpenCode";
                self.setup.left.push(Left::named("MCP servers", why));
            }
            None => {}
        }
        match config.get("permissions") {
            Some(Value::Array(rules)) => self.setup.rules = Rules::of_opencode(rules),
            _ if config.contains_key("permission") => {
                let why = "they are in the format of an older OpenCode";
                self.setup.left.push(Left::named("Permission rules", why));
            }
            _ => {}
        }
        self.stays(&[
            ("model", config.contains_key("model")),
            ("theme", config.contains_key("theme")),
            ("keys", config.contains_key("keybinds")),
        ]);
    }

    fn pi(&mut self) {
        // It reads the first of these, and none after it.
        let names = ["AGENTS.override.md", "AGENTS.md", "CLAUDE.md"];
        let files = names.map(|name| self.at(".pi/agent").join(name));
        let first = files.into_iter().find(|file| file.is_file());
        self.instructions(&first.into_iter().collect::<Vec<_>>(), None);
        if let Some(config) = self.json(".pi/agent/mcp.json") {
            self.servers(config.get("mcpServers"));
        }
        let settings = self.json(".pi/agent/settings.json").unwrap_or_default();
        self.stays(&[
            ("model", settings.contains_key("defaultModel")),
            ("theme", settings.contains_key("theme")),
            ("keys", self.has(".pi/agent/keybindings.json")),
            ("sign-in", self.has(".pi/agent/auth.json")),
            ("conversations", self.has(".pi/agent/sessions")),
        ]);
    }

    fn at(&self, relative: &str) -> PathBuf {
        self.home.join(relative)
    }

    fn has(&self, relative: &str) -> bool {
        self.at(relative).exists()
    }

    fn shown(&self, file: &Path) -> String {
        shown_path(file, Some(self.home))
    }

    /// The files below the folder `relative` that end in `.extension`, in order.
    fn below(&self, relative: &str, extension: &str) -> Vec<PathBuf> {
        /// Folders in folders, which a link can make a circle of.
        const DEEPEST: usize = 6;
        let mut files = Vec::new();
        let mut folders = vec![(self.at(relative), 0)];
        while let Some((folder, depth)) = folders.pop() {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if depth < DEEPEST {
                        folders.push((path, depth + 1));
                    }
                } else if path.extension().is_some_and(|found| found == extension) {
                    files.push(path);
                }
            }
        }
        files.sort();
        files
    }

    /// The text of `file`, or `None` when there is no such file.
    fn read(&self, file: &Path, most: u64) -> Result<Option<String>, String> {
        let found = match fs::metadata(file) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
            Ok(found) => found,
        };
        // Reading a pipe would wait for whoever writes to it.
        if !found.is_file() {
            return Err("it is not a file".to_owned());
        }
        let mut bytes = Vec::new();
        fs::File::open(file)
            .and_then(|opened| opened.take(most + 1).read_to_end(&mut bytes))
            .map_err(|error| error.to_string())?;
        if bytes.len() as u64 > most {
            return Err(format!("it is larger than {} MiB", most >> 20));
        }
        let text = String::from_utf8(bytes).map_err(|_| "it is not text".to_owned())?;
        Ok(Some(text))
    }

    fn broken(&mut self, file: &Path, problem: &str) {
        let name = self.shown(file);
        let why = format!("it cannot be read: {problem}");
        self.setup.left.push(Left::named(name, why));
    }

    /// The object in `relative`, which can have comments.
    fn json(&mut self, relative: &str) -> Option<Map<String, Value>> {
        self.object(relative, |text| {
            // What is wrong is said by place, because the line can hold a key.
            let value = parse_jsonc(text).map_err(|_| "it is not JSON".to_owned())?;
            Ok(value.unwrap_or_else(|| Value::Object(Map::new())))
        })
    }

    fn toml(&mut self, relative: &str) -> Option<Map<String, Value>> {
        self.object(relative, |text| {
            let table: toml::Table =
                toml::from_str(text).map_err(|_| "it is not TOML".to_owned())?;
            serde_json::to_value(table).map_err(|error| error.to_string())
        })
    }

    fn object(
        &mut self,
        relative: &str,
        parse: impl FnOnce(&str) -> Result<Value, String>,
    ) -> Option<Map<String, Value>> {
        let file = self.at(relative);
        let read = self.read(&file, MAX_BYTES).and_then(|text| match text {
            None => Ok(None),
            Some(text) => match parse(&text)? {
                Value::Object(object) => Ok(Some(object)),
                _ => Err("it is not an object".to_owned()),
            },
        });
        match read {
            Ok(object) => object,
            Err(problem) => {
                self.broken(&file, &problem);
                None
            }
        }
    }

    /// Take the text of `files`, without those whose front matter has `limit`, which are for
    /// some files alone.
    fn instructions(&mut self, files: &[PathBuf], limit: Option<&str>) {
        let mut from = Vec::new();
        let mut texts = Vec::new();
        let mut limited = Vec::new();
        for file in files {
            let text = match self.read(file, MAX_TEXT) {
                Ok(Some(text)) => text,
                Ok(None) => continue,
                Err(problem) => {
                    self.broken(file, &problem);
                    continue;
                }
            };
            let text = match limit {
                // The main file has no front matter to read.
                Some(limit) if *file != files[0] => match unlimited_rule(&text, limit) {
                    Some(body) => body.trim().to_owned(),
                    None => {
                        limited.push(self.shown(file));
                        continue;
                    }
                },
                _ => text.trim().to_owned(),
            };
            if !text.is_empty() {
                from.push(self.shown(file));
                texts.push(text);
            }
        }
        if !limited.is_empty() {
            let why = "they are for some files alone";
            let left = Left::counted("instruction file", "instruction files", limited, why);
            self.setup.left.push(left);
        }
        if !texts.is_empty() {
            self.setup.instructions = Some(Instructions {
                from,
                text: texts.join("\n\n"),
            });
        }
    }

    fn servers(&mut self, written: Option<&Value>) {
        let Some(written) = written.and_then(Value::as_object) else {
            return;
        };
        let (servers, refused) = servers::all(self.setup.tool, written, self.home);
        self.setup.servers = servers;
        self.setup.refused = refused;
    }

    /// Say how many hooks there are, which stand in lists by event.
    fn hooks(&mut self, hooks: Option<&Value>) {
        let events = hooks.and_then(Value::as_object).into_iter().flatten();
        let mut items = Vec::new();
        for (event, matchers) in events {
            for matcher in matchers.as_array().into_iter().flatten() {
                let inner = matcher.get("hooks").and_then(Value::as_array);
                let count = inner.map_or(1, Vec::len);
                items.extend(std::iter::repeat_n(event.clone(), count));
            }
        }
        if !items.is_empty() {
            let left = Left::counted("hook", "hooks", items, "each tool gives them other input");
            self.setup.left.push(left);
        }
    }

    /// Name what is there of `parts`, which stay in the tool.
    fn stays(&mut self, parts: &[(&str, bool)]) {
        let there = parts.iter().filter(|(_, there)| *there);
        let there: Vec<&str> = there.map(|(name, _)| *name).collect();
        if there.is_empty() {
            return;
        }
        let mut name = there.join(", ");
        name[..1].make_ascii_uppercase();
        let why = format!("stays in {}", self.setup.tool.name());
        let mut left = Left::named(name, why);
        if there.contains(&"model") {
            let said = "A model needs a provider in Servo. /model lists those there are.";
            left.items.push(said.to_owned());
        }
        self.setup.left.push(left);
    }

    /// Count the tool's skills and agents, and say of those that Servo does not read where
    /// they are that they are not copied.
    fn skills_and_agents(&mut self) {
        let parent = match self.setup.tool {
            Tool::Claude => ".claude",
            Tool::Codex => ".codex",
            Tool::Cursor => ".cursor",
            Tool::Copilot => ".copilot",
            Tool::OpenCode => ".config/opencode",
            Tool::Pi => ".pi/agent",
        };
        let skills = fs::read_dir(self.at(parent).join("skills"))
            .into_iter()
            .flatten();
        let skills = skills
            .flatten()
            .filter(|entry| entry.path().join("SKILL.md").is_file());
        let skills = Counted {
            one: "skill",
            many: "skills",
            count: skills.count(),
        };
        let agents = fs::read_dir(self.at(parent).join("agents"))
            .into_iter()
            .flatten();
        let agents: Vec<PathBuf> = agents.flatten().map(|entry| entry.path()).collect();
        let ends_in = |extension: &str| {
            let ends = |file: &&PathBuf| file.extension().is_some_and(|found| found == extension);
            agents.iter().filter(ends).count()
        };
        let markdown = Counted {
            one: "agent",
            many: "agents",
            count: ends_in("md"),
        };
        let toml = Counted {
            one: "agent in TOML",
            many: "agents in TOML",
            count: ends_in("toml"),
        };
        for (counted, works) in [
            (skills, SKILL_PARENTS.contains(&parent)),
            (markdown, AGENT_DEFINITION_PARENTS.contains(&parent)),
            (toml, false),
        ] {
            if counted.count == 0 {
                continue;
            }
            if works {
                self.setup.works.push(counted);
            } else {
                self.setup.left.push(Left {
                    what: What::Counted(counted),
                    why: match counted.one {
                        "agent in TOML" => "Servo reads agents in Markdown".to_owned(),
                        _ => format!("Servo does not read ~/{parent}"),
                    },
                    items: Vec::new(),
                });
            }
        }
    }

    fn rules_left(&mut self) {
        for reason in [super::rules::WIDER, OVERRULED, OTHER_TOOLS, UNREADABLE] {
            let rules = self.setup.rules.left.iter();
            let rules = rules.filter(|(_, why)| *why == reason);
            let items: Vec<String> = rules.map(|(written, _)| written.clone()).collect();
            if !items.is_empty() {
                let left = Left::counted("permission rule", "permission rules", items, reason);
                self.setup.left.push(left);
            }
        }
    }
}
