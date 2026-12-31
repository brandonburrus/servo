//! What the `/help` screen lists: every command under its topic, then the agents and the
//! skills, and the order a search puts them in.

use servo_agent_sdk::palette::Role;
use servo_agent_sdk::{CommandDoc, HelpEntry, HelpTopic};

/// The topics in the order they are listed, with what each one is about.
const TOPICS: [(HelpTopic, &str, &str); 8] = [
    (
        HelpTopic::Sessions,
        "Sessions",
        "A session is one conversation and everything done in it. It is saved as you go, so you \
         can leave one, start another, and come back later.",
    ),
    (
        HelpTopic::Conversation,
        "Conversation",
        "Talk to the model in your own words. These commands act on the conversation you are in.",
    ),
    (
        HelpTopic::Model,
        "Model",
        "Choose which model answers you, who provides it, and how much it thinks before it \
         answers.",
    ),
    (
        HelpTopic::Files,
        "Files and git",
        "The model works on the files in your checkout. See what changed, take it back, or give \
         the work a branch or worktree of its own.",
    ),
    (
        HelpTopic::Background,
        "Background work",
        "An agent is another session that works on a task for this one and reports back. A job is \
         a command that keeps running in the background.",
    ),
    (
        HelpTopic::Memory,
        "Memory",
        "Servo remembers what is worth knowing in later sessions, and can learn from the ones \
         that are over. See what it keeps, and change it.",
    ),
    (
        HelpTopic::Permissions,
        "Permissions",
        "Permissions decide which commands run without asking you. The sandbox limits what a \
         command can reach once it runs.",
    ),
    (
        HelpTopic::Setup,
        "Setup",
        "Servo's settings, theme, keys, and plugins. Most changes are saved, so later sessions \
         have them too.",
    ),
];

const OTHER: &str = "Commands that name no topic, such as the ones a plugin of yours adds.";

const SKILLS: &str = "Instructions that the model reads when a task needs them. Type a skill's \
     name to use it yourself.";
const NO_SKILLS: &str = "You have none yet. A skill is a folder with a `SKILL.md` file in it, in \
     `~/.agents/skills/`, or in `.agents/skills/` for one project.";

/// The commands in the order their topics list them. One that is not here follows them.
const ORDER: [&str; 37] = [
    "new",
    "sessions",
    "fork",
    "rename",
    "detach",
    "quit",
    "btw",
    "copy",
    "compact",
    "inspect",
    "cost",
    "usage",
    "voice",
    "model",
    "provider",
    "effort",
    "diff",
    "undo",
    "branch",
    "worktree",
    "agents",
    "jobs",
    "memory",
    "reflect",
    "permissions",
    "sandbox",
    "config",
    "theme",
    "keybinds",
    "import",
    "plugin",
    "mcp",
    "storage",
    "reload",
    "update",
    "changelog",
    "help",
];

/// A character that starts something in the prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Sign {
    pub(super) sign: &'static str,
    pub(super) does: &'static str,
    /// Other words a person may look for it by.
    also: &'static str,
    pub(super) role: Role,
}

pub(super) const SIGNS: [Sign; 5] = [
    Sign {
        sign: "@",
        does: "Mention a file, anywhere in a message",
        also: "files path",
        role: Role::Steer,
    },
    Sign {
        sign: "@",
        does: "Mention one of your agents to give it a task",
        also: "agent subagent delegate",
        role: Role::Agent,
    },
    Sign {
        sign: "#",
        does: "Mention a GitHub issue or PR by its number",
        also: "pull request reference",
        role: Role::GithubOpen,
    },
    Sign {
        sign: "!",
        does: "Start a line with it to run a shell command yourself",
        also: "bash terminal",
        role: Role::Shell,
    },
    Sign {
        sign: "/",
        does: "Start a line with it to use a command or a skill",
        also: "slash",
        role: Role::Accent,
    },
];

/// One topic of the list, or the agents or the skills.
#[derive(Debug, Default)]
pub(super) struct Topic {
    pub(super) name: String,
    pub(super) about: String,
    /// What is said in place of the items when there are none.
    pub(super) empty: String,
    pub(super) items: Vec<Item>,
    pub(super) signs: &'static [Sign],
    /// Whether it lists what a person set up, which stands apart from the commands.
    pub(super) set_up: bool,
}

/// One command, skill, or agent. A subcommand is one too.
#[derive(Debug, Default)]
pub(super) struct Item {
    /// As it is typed: `/worktree`, `/worktree rm`, or the name of an agent.
    pub(super) name: String,
    pub(super) usage: String,
    pub(super) summary: String,
    pub(super) aliases: Vec<String>,
    pub(super) facts: Vec<(String, String)>,
    pub(super) details: String,
    /// What it consists of, for something whose text is worth reading.
    pub(super) text: String,
    pub(super) subcommands: Vec<Item>,
    /// What choosing it writes in the prompt.
    pub(super) insert: String,
    /// The heading that it stands under, below the items without one.
    pub(super) group: String,
    /// Whether it is a command rather than something that a command starts.
    pub(super) command: bool,
}

/// Something a search can find.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// An item of a topic, and the subcommands that lead from it to the one that is meant.
    Item(usize, usize, Vec<usize>),
    /// A sign of a topic.
    Sign(usize, usize),
}

/// The topics of `docs`. Every word that is shown goes through `clean` first, since a file
/// may have it.
pub(super) fn topics(docs: Vec<CommandDoc>, clean: &dyn Fn(&str) -> String) -> Vec<Topic> {
    let mut commands: Vec<Topic> = TOPICS
        .iter()
        .map(|(topic, name, about)| Topic {
            name: (*name).to_owned(),
            about: (*about).to_owned(),
            signs: match topic {
                HelpTopic::Conversation => &SIGNS,
                _ => &[],
            },
            ..Topic::default()
        })
        .collect();
    let mut other = Topic {
        name: "Other".to_owned(),
        about: OTHER.to_owned(),
        ..Topic::default()
    };
    let mut skills = Topic {
        name: "Skills".to_owned(),
        about: SKILLS.to_owned(),
        empty: NO_SKILLS.to_owned(),
        set_up: true,
        ..Topic::default()
    };
    let mut kinds: Vec<Topic> = Vec::new();
    let mut sections: Vec<Topic> = Vec::new();
    let mut docs = docs;
    // A stable sort, so what has no place keeps the order it was registered in.
    docs.sort_by_key(|doc| {
        let place = ORDER.iter().position(|name| *name == doc.name);
        place.unwrap_or(ORDER.len())
    });
    for doc in docs {
        if let Some(section) = &doc.section {
            sections.push(Topic {
                name: line(&section.name, clean),
                about: clean(&section.about),
                empty: clean(&section.empty),
                items: section
                    .entries
                    .iter()
                    .map(|entry| set_up(entry, clean))
                    .collect(),
                set_up: true,
                ..Topic::default()
            });
        }
        let item = command("/", &doc, clean);
        let list = match doc.kind.as_deref() {
            Some("Skill") => &mut skills,
            Some(kind) => {
                let name = format!("{}s", line(kind, clean));
                let at = kinds.iter().position(|topic| topic.name == name);
                let at = at.unwrap_or_else(|| {
                    kinds.push(Topic {
                        name,
                        set_up: true,
                        ..Topic::default()
                    });
                    kinds.len() - 1
                });
                &mut kinds[at]
            }
            None => TOPICS
                .iter()
                .position(|(topic, ..)| Some(*topic) == doc.topic)
                .map_or(&mut other, |at| &mut commands[at]),
        };
        list.items.push(item);
    }
    // A plugin that is off can leave a topic with nothing in it. The conversation keeps
    // its place for the signs.
    commands.retain(|topic| !topic.items.is_empty() || !topic.signs.is_empty());
    if !other.items.is_empty() {
        commands.push(other);
    }
    // What a command says of a person's own things, and the commands that use them, are one
    // topic when they have one name.
    let mut own = vec![skills];
    for topic in sections.into_iter().chain(kinds) {
        match own.iter_mut().find(|own| own.name == topic.name) {
            Some(own) => join(own, topic),
            None => own.push(topic),
        }
    }
    // The skills are last.
    own.rotate_left(1);
    commands.extend(own);
    commands
}

/// Add what `more` lists to `topic`. An entry and the command that uses it are one item.
fn join(topic: &mut Topic, more: Topic) {
    if topic.about.is_empty() {
        topic.about = more.about;
    }
    if topic.empty.is_empty() {
        topic.empty = more.empty;
    }
    for item in more.items {
        let same = topic.items.iter_mut().find(|own| {
            own.command != item.command
                && own.name.trim_start_matches('/') == item.name.trim_start_matches('/')
        });
        let Some(own) = same else {
            topic.items.push(item);
            continue;
        };
        let (command, entry) = match item.command {
            true => (item, std::mem::take(own)),
            false => (std::mem::take(own), item),
        };
        *own = Item {
            facts: entry.facts,
            // The command's help says what it consists of, when it has any.
            text: match command.details.is_empty() {
                true => entry.text,
                false => String::new(),
            },
            ..command
        };
    }
}

/// `text` on one line.
fn line(text: &str, clean: &dyn Fn(&str) -> String) -> String {
    let words: Vec<String> = clean(text)
        .split_whitespace()
        .map(ToOwned::to_owned)
        .collect();
    words.join(" ")
}

fn command(above: &str, doc: &CommandDoc, clean: &dyn Fn(&str) -> String) -> Item {
    let name = format!("{above}{}", line(&doc.name, clean));
    let usage = line(&doc.usage, clean);
    let below = format!("{name} ");
    Item {
        insert: match usage.is_empty() {
            true => name.clone(),
            false => below.clone(),
        },
        aliases: doc
            .aliases
            .iter()
            .map(|alias| format!("{above}{}", line(alias, clean)))
            .collect(),
        subcommands: doc
            .subcommands
            .iter()
            .map(|doc| command(&below, doc, clean))
            .collect(),
        summary: line(&doc.summary, clean),
        details: clean(&doc.details),
        name,
        usage,
        command: true,
        ..Item::default()
    }
}

fn set_up(entry: &HelpEntry, clean: &dyn Fn(&str) -> String) -> Item {
    Item {
        name: line(&entry.name, clean),
        summary: line(&entry.summary, clean),
        facts: entry
            .facts
            .iter()
            .map(|(label, says)| (line(label, clean), line(says, clean)))
            .collect(),
        text: clean(&entry.text),
        group: line(&entry.group, clean),
        // It is typed for the person, so it is never what is hidden from them, and a line
        // break in it would be a line they did not write.
        insert: servo_agent_sdk::display_safe(&entry.insert).replace(['\n', '\t'], " "),
        ..Item::default()
    }
}

/// The item that `path` leads to from `item`.
pub(super) fn below<'a>(item: &'a Item, path: &[usize]) -> &'a Item {
    path.iter().fold(item, |item, sub| &item.subcommands[*sub])
}

/// What `text` finds, the best first: a name that starts with it, a name or another
/// spelling that has it, a summary that does, and last the rest of the help. With nothing
/// typed it is everything but the subcommands.
pub(super) fn found(topics: &[Topic], text: &str) -> Vec<Place> {
    let text = text.trim().to_lowercase();
    let mut found: Vec<(u8, Place)> = Vec::new();
    for (at, topic) in topics.iter().enumerate() {
        for (row, item) in topic.items.iter().enumerate() {
            look(item, &text, &mut Vec::new(), &mut |rank, path| {
                found.push((rank, Place::Item(at, row, path.to_vec())));
            });
        }
        for (row, sign) in topic.signs.iter().enumerate() {
            let does = format!("{} {}", sign.does, sign.also);
            if let Some(rank) = rank(&text, sign.sign, &[], &does, "") {
                found.push((rank, Place::Sign(at, row)));
            }
        }
    }
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, place)| place).collect()
}

fn look(item: &Item, text: &str, path: &mut Vec<usize>, hit: &mut dyn FnMut(u8, &[usize])) {
    let body = format!("{}\n{}", item.details, item.text).replace('`', "");
    let listed = !text.is_empty() || path.is_empty();
    if listed && let Some(rank) = rank(text, &item.name, &item.aliases, &item.summary, &body) {
        hit(rank, path);
    }
    for (at, sub) in item.subcommands.iter().enumerate() {
        path.push(at);
        look(sub, text, path, hit);
        path.pop();
    }
}

fn rank(text: &str, name: &str, aliases: &[String], summary: &str, body: &str) -> Option<u8> {
    if text.is_empty() {
        return Some(0);
    }
    let has = |within: &str| within.to_lowercase().contains(text);
    let name = name.to_lowercase();
    // `/` alone starts every command, so it only finds first what it is the name of.
    let bare = text.trim_start_matches('/');
    if name == text || (!bare.is_empty() && name.trim_start_matches('/').starts_with(bare)) {
        Some(0)
    } else if has(&name) || aliases.iter().any(|alias| has(alias)) {
        Some(1)
    } else if has(summary) {
        Some(2)
    } else {
        has(body).then_some(3)
    }
}
