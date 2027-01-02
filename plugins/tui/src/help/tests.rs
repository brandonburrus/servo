use crossterm::event::KeyEventKind;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::text::Span;
use servo_agent_plugin_sdk::palette::{Palette, Role, Theme};
use servo_agent_plugin_sdk::{HelpEntry, HelpSection, HelpTopic};

use super::draw::wrapped;
use super::*;
use crate::palette_style::PaletteStyle;

fn doc(name: &str, topic: HelpTopic, summary: &str) -> CommandDoc {
    CommandDoc::new(name, summary).with_topic(Some(topic))
}

fn docs() -> Vec<CommandDoc> {
    let reviewer = HelpEntry::new("reviewer", "Reviews a diff for bugs")
        .with_fact("Model", "the same as your session")
        .with_fact("File", "~/.servo/agents/reviewer.md")
        .with_text("Read the diff first.")
        .with_insert("/agents start --agent reviewer ");
    vec![
        doc("undo", HelpTopic::Files, "Put the files back")
            .with_details("Restores the workspace files.\n\n- Files git ignores are never touched"),
        doc("sessions", HelpTopic::Sessions, "Go to another session")
            .with_aliases(vec!["resume".to_owned()]),
        doc("worktree", HelpTopic::Files, "Work in a copy")
            .with_usage("[command]")
            .with_subcommands(vec![
                CommandDoc::new("ls", "List the worktrees"),
                CommandDoc::new("rm", "Remove a worktree Servo created").with_usage("[name]"),
            ]),
        doc("new", HelpTopic::Sessions, "Start a fresh session"),
        doc("agents", HelpTopic::Background, "List the agents").with_section(Some(
            HelpSection::new("Agents", "Agents that you set up once.").with_entries(vec![reviewer]),
        )),
        CommandDoc::new("deploy", "Ships it").with_kind(Some("Skill".to_owned())),
        CommandDoc::new("weather", "Says how it is outside"),
    ]
}

/// The screen on a terminal `width` wide, drawn once, as it is before any key.
struct Seen {
    screen: Screen,
    terminal: Terminal<TestBackend>,
    caret: Option<(u16, u16)>,
}

fn palette() -> Palette {
    Palette::new(Theme::dark(), true, false)
}

impl Seen {
    fn of(docs: Vec<CommandDoc>, width: u16, height: u16) -> Self {
        let terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut seen = Self {
            screen: Screen::new(docs, &|text| text.replace("s3cret", "[redacted]")),
            terminal,
            caret: None,
        };
        seen.draw();
        seen
    }

    fn wide() -> Self {
        Self::of(docs(), 130, 30)
    }

    fn narrow() -> Self {
        Self::of(docs(), 80, 24)
    }

    fn draw(&mut self) {
        let (screen, caret) = (&self.screen, &mut self.caret);
        let drawn = self.terminal.draw(|frame| {
            *caret = draw(frame, frame.area(), screen, &palette());
        });
        drawn.unwrap();
    }

    fn press(&mut self, code: KeyCode) -> Outcome {
        let key = KeyEvent::new_with_kind(code, KeyModifiers::NONE, KeyEventKind::Press);
        let outcome = self.screen.key(&Keymap::default(), &key);
        self.draw();
        outcome
    }

    /// Press `codes`, none of which leaves the screen.
    fn go(&mut self, codes: &[KeyCode]) -> &mut Self {
        for code in codes {
            assert_eq!(self.press(*code), Outcome::Stay, "{code:?}");
        }
        self
    }

    fn look_for(&mut self, text: &str) -> &mut Self {
        self.go(&[KeyCode::Char('/')]);
        for ch in text.chars() {
            self.go(&[KeyCode::Char(ch)]);
        }
        self
    }

    fn rows(&self) -> Vec<String> {
        let buffer = self.terminal.backend().buffer();
        let width = buffer.area.width as usize;
        let symbols: Vec<&str> = buffer.content.iter().map(|cell| cell.symbol()).collect();
        symbols.chunks(width).map(|row| row.concat()).collect()
    }

    fn text(&self) -> String {
        self.rows().join("\n")
    }

    fn path(&self) -> String {
        let edge = self.rows()[0].clone();
        let (path, _) = edge.split_once(" ─").expect("an edge");
        let path = path.trim_start_matches(['╭', ' ']);
        path.split(" · ").next().unwrap_or(path).to_owned()
    }

    /// The names that lead to the row the person is on.
    fn on(&self) -> Vec<&str> {
        let topics = &self.screen.topics;
        match self.screen.place() {
            None => vec![&self.screen.topic().name],
            Some(Place::Sign(topic, sign)) => vec![&topics[topic].name, SIGNS[sign].sign],
            Some(Place::Item(topic, item, subs)) => {
                let names = (0..=subs.len()).map(|upto| {
                    let item = below(&topics[topic].items[item], &subs[..upto]);
                    item.name.as_str()
                });
                std::iter::once(topics[topic].name.as_str())
                    .chain(names)
                    .collect()
            }
        }
    }

    /// The names a search found, in order.
    fn found(&self) -> Vec<String> {
        let topics = &self.screen.topics;
        let name = |place: &Place| match place {
            Place::Sign(_, sign) => SIGNS[*sign].sign.to_owned(),
            Place::Item(topic, item, path) => {
                below(&topics[*topic].items[*item], path).name.clone()
            }
        };
        self.screen.found.iter().map(name).collect()
    }
}

const DOWN: KeyCode = KeyCode::Down;
const ENTER: KeyCode = KeyCode::Enter;
const ESC: KeyCode = KeyCode::Esc;

#[test]
fn it_opens_on_the_topics_with_the_commands_of_the_first_beside_them() {
    let seen = Seen::wide();
    let text = seen.text();

    assert_eq!(seen.on(), ["Sessions"]);
    let names: Vec<&str> = seen
        .screen
        .topics
        .iter()
        .map(|topic| &*topic.name)
        .collect();
    assert_eq!(
        names,
        [
            "Sessions",
            "Conversation",
            "Files and git",
            "Background work",
            "Other",
            "Agents",
            "Skills"
        ],
        "a topic without a command is left out, except the one with the signs"
    );
    let new = text.find("/new").expect("the first command");
    assert!(
        new < text.find("/sessions").unwrap(),
        "in help's order:\n{text}"
    );
    assert!(text.contains("Start a fresh session"), "{text}");
    // What the topic is about ends the pane.
    let rows = seen.rows();
    let last = &rows[rows.len() - 2];
    assert!(last.contains("come back later."), "{text}");
}

/// A command can list a person's own things, and each of them can be a command as well.
#[test]
fn no_topic_is_listed_twice() {
    let entry = |name: &str| {
        HelpEntry::new(name, "Fixes what is wrong")
            .with_fact("From", "project")
            .with_text("The steps")
            .with_insert(format!("/workflows start {name} "))
    };
    let own = |name: &str, kind: &str| {
        CommandDoc::new(name, "Fixes what is wrong")
            .with_usage("goal")
            .with_details("The steps")
            .with_kind(Some(kind.to_owned()))
    };
    let section = |name: &str, entries| {
        Some(HelpSection::new(name, "Plans that Servo runs.").with_entries(entries))
    };
    let mut all = docs();
    all.extend([
        own("fix", "Workflow"),
        doc("workflows", HelpTopic::Background, "Start one")
            .with_section(section("Workflows", vec![entry("deploy"), entry("fix")])),
        doc("more", HelpTopic::Background, "More of them")
            .with_section(section("Workflows", vec![entry("other")])),
        doc("skills", HelpTopic::Setup, "See them").with_section(section("Skills", Vec::new())),
        own("server:ask", "MCP prompt"),
    ]);
    let mut seen = Seen::of(all, 130, 40);

    let topics = &seen.screen.topics;
    let names: Vec<&str> = topics.iter().map(|topic| &*topic.name).collect();
    let mut once = names.clone();
    once.sort_unstable();
    once.dedup();
    assert_eq!(once.len(), names.len(), "{names:?}");
    assert_eq!(
        names[names.len() - 4..],
        ["Agents", "Workflows", "MCP prompts", "Skills"]
    );
    let workflows = topics.iter().find(|topic| topic.name == "Workflows");
    let workflows = workflows.unwrap();
    assert_eq!(workflows.about, "Plans that Servo runs.");
    let items = workflows.items.iter().map(|item| &*item.name);
    assert_eq!(
        items.collect::<Vec<_>>(),
        ["deploy", "/fix", "other"],
        "one whose name another command has stays an entry"
    );

    // It is the command, with what the entry says of it, and its steps are there once.
    seen.look_for("/fix");
    let text = seen.text();
    assert_eq!(seen.on(), ["Workflows", "/fix"]);
    assert!(text.contains("/fix goal"), "{text}");
    assert!(text.contains("From") && text.contains("project"), "{text}");
    assert_eq!(text.matches("The steps").count(), 1, "{text}");
    assert_eq!(seen.press(ENTER), Outcome::Write("/fix ".to_owned()));
}

#[test]
fn memory_has_a_topic_of_its_own() {
    let mut all = docs();
    all.push(doc("reflect", HelpTopic::Memory, "What it learned"));
    all.push(doc("memory", HelpTopic::Memory, "What it remembers"));
    let seen = Seen::of(all, 130, 40);
    let topic = seen
        .screen
        .topics
        .iter()
        .find(|topic| topic.name == "Memory");
    let items = topic
        .expect("the topic")
        .items
        .iter()
        .map(|item| &*item.name);
    assert_eq!(items.collect::<Vec<_>>(), ["/memory", "/reflect"]);
}

#[test]
fn enter_goes_into_a_topic_and_then_writes_the_command() {
    let mut seen = Seen::wide();
    seen.go(&[DOWN, DOWN, ENTER]);
    assert_eq!(seen.on(), ["Files and git", "/undo"]);
    let text = seen.text();
    assert!(
        text.contains("Files git ignores are never touched"),
        "{text}"
    );
    assert_eq!(seen.press(ENTER), Outcome::Write("/undo".to_owned()));

    // One that takes arguments leaves room for them.
    seen.go(&[DOWN]);
    assert!(seen.text().contains("Subcommands ───"), "{}", seen.text());
    assert_eq!(seen.press(ENTER), Outcome::Write("/worktree ".to_owned()));
}

#[test]
fn esc_goes_back_a_level_at_a_time() {
    let mut seen = Seen::wide();
    seen.go(&[ENTER, ESC]);
    assert_eq!(seen.on(), ["Sessions"]);
    assert_eq!(seen.press(ESC), Outcome::Close);
    seen.go(&[KeyCode::Right, KeyCode::Left]);
    assert_eq!(seen.on(), ["Sessions"]);
    let key = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    seen.go(&[ENTER]);
    let left = seen.screen.key(&Keymap::default(), &key);
    assert_eq!(left, Outcome::Close, "Ctrl+C leaves from any level");
}

#[test]
fn an_agent_shows_how_it_is_set_up_and_starts_in_the_prompt() {
    let mut seen = Seen::wide();
    seen.look_for("reviewer");
    let text = seen.text();
    assert_eq!(seen.on(), ["Agents", "reviewer"]);
    assert!(text.contains("the same as your session"), "{text}");
    assert!(text.contains("Instructions ───"), "{text}");
    assert!(text.contains("Read the diff first."), "{text}");
    assert_eq!(
        seen.press(ENTER),
        Outcome::Write("/agents start --agent reviewer ".to_owned())
    );
}

#[test]
fn a_search_puts_names_before_summaries_and_finds_subcommands_and_aliases() {
    let mut seen = Seen::wide();
    seen.look_for("work");
    assert_eq!(
        seen.found(),
        ["/worktree", "/worktree ls", "/worktree rm", "/undo"],
        "names first, then the one whose details say it"
    );
    seen.go(&[ESC]);
    seen.look_for("resume");
    assert_eq!(seen.found(), ["/sessions"], "by its other spelling");
    seen.go(&[ESC]);
    seen.look_for("terminal");
    assert_eq!(seen.found(), ["!"]);
    assert_eq!(seen.press(ENTER), Outcome::Write("!".to_owned()));
}

#[test]
fn a_subcommand_that_was_found_leads_with_its_own_help() {
    let mut seen = Seen::wide();
    seen.look_for("remove a");
    assert_eq!(seen.on(), ["Files and git", "/worktree", "/worktree rm"]);
    let text = seen.text();
    let own = text.find("/worktree rm [name]").expect("its usage");
    let all = text
        .find("All of /worktree ───")
        .expect("the whole command");
    assert!(own < all, "{text}");
    assert_eq!(
        seen.press(ENTER),
        Outcome::Write("/worktree rm ".to_owned())
    );
}

#[test]
fn a_search_lists_everything_until_something_is_typed() {
    let mut seen = Seen::wide();
    seen.look_for("");
    assert_eq!(seen.found().len(), 7 + 1 + 6, "but no subcommands");
    assert!(seen.text().contains("14 found"), "{}", seen.text());
    assert_eq!(seen.caret, Some((4, 1)));
    seen.look_for("");
    assert_eq!(
        seen.found()[0],
        "/",
        "a slash is looked for like any character"
    );
    seen.go(&[KeyCode::Backspace, KeyCode::Backspace]);
    assert_eq!(seen.on(), ["Sessions"], "nothing is left to take back");
}

#[test]
fn a_search_that_finds_nothing_says_where_the_keys_are() {
    let mut seen = Seen::wide();
    seen.look_for("zzz");
    assert!(
        seen.text()
            .contains("Nothing matches. Keys are in /keybinds.")
    );
    assert_eq!(seen.path(), "Help");
    assert_eq!(seen.press(ENTER), Outcome::Stay);
    assert_eq!(
        seen.screen.mode(),
        Mode::Search {
            reads: false,
            any: false
        }
    );
}

#[test]
fn what_was_looked_for_stands_out() {
    let mut seen = Seen::wide();
    seen.look_for("UNDO");
    let mark = palette().style(Role::Warn).fg;
    let buffer = seen.terminal.backend().buffer();
    let marked: String = buffer
        .content
        .iter()
        .filter(|cell| {
            Some(cell.fg) == mark && cell.modifier.contains(ratatui::style::Modifier::REVERSED)
        })
        .map(|cell| cell.symbol())
        .collect();
    assert_eq!(marked, "undoundo", "in the list and in the help");
}

#[test]
fn a_narrow_screen_shows_one_list_at_a_time() {
    let mut seen = Seen::narrow();
    assert_eq!(seen.path(), "Help");
    let text = seen.text();
    assert!(text.contains("/undo  /worktree"), "{text}");
    seen.go(&[DOWN, DOWN, ENTER]);
    assert_eq!(seen.path(), "Help › Files and git");
    let text = seen.text();
    assert!(text.contains("Put the files back"), "{text}");
    assert!(text.contains("worktree of its own."), "{text}");
    seen.go(&[ENTER]);
    assert_eq!(seen.path(), "Help › Files and git › /undo");
    assert_eq!(seen.screen.mode(), Mode::Reading);
    assert!(seen.text().contains("never touched"), "{}", seen.text());
    seen.go(&[ESC]);
    assert_eq!(seen.path(), "Help › Files and git");
    seen.go(&[ENTER]);
    assert_eq!(seen.press(ENTER), Outcome::Write("/undo".to_owned()));
}

#[test]
fn a_section_with_nothing_in_it_says_how_to_begin() {
    let mut seen = Seen::of(vec![docs().remove(0)], 130, 30);
    seen.go(&[KeyCode::End]);
    let text = seen.text();
    assert_eq!(seen.on(), ["Skills"]);
    assert!(text.contains("You have none yet."), "{text}");
    seen.go(&[ENTER]);
    assert_eq!(seen.path(), "Help", "there is nothing to go into");

    let mut seen = Seen::of(vec![docs().remove(0)], 80, 24);
    assert!(seen.text().contains("None yet"), "{}", seen.text());
    seen.go(&[KeyCode::End, ENTER]);
    assert!(
        seen.text().contains("You have none yet."),
        "{}",
        seen.text()
    );
    assert_eq!(seen.press(ENTER), Outcome::Stay);
}

#[test]
fn long_help_scrolls_and_starts_over_on_another_row() {
    let details: Vec<String> = (0..60).map(|at| format!("- Line {at}")).collect();
    let long = doc("long", HelpTopic::Setup, "Says a lot").with_details(details.join("\n"));
    let next = doc("next", HelpTopic::Setup, "Says little");
    let mut seen = Seen::of(vec![long, next], 130, 20);
    seen.go(&[DOWN, ENTER]);
    assert!(seen.text().contains("Line 0"), "{}", seen.text());
    seen.go(&[KeyCode::PageDown]);
    assert!(!seen.text().contains("Line 0 "), "{}", seen.text());
    seen.go(&[KeyCode::PageDown; 9]);
    assert!(seen.text().contains("Line 59"), "{}", seen.text());
    seen.go(&[DOWN, KeyCode::Up]);
    assert!(seen.text().contains("Line 0"), "{}", seen.text());
}

#[test]
fn a_list_longer_than_the_screen_follows_the_row() {
    let many = (0..40).map(|at| {
        CommandDoc::new(format!("skill-{at}"), "One of many").with_kind(Some("Skill".to_owned()))
    });
    let mut seen = Seen::of(many.collect(), 130, 14);
    seen.go(&[KeyCode::End, ENTER, KeyCode::End]);
    assert_eq!(seen.on(), ["Skills", "/skill-39"]);
    assert!(seen.text().contains("│ /skill-39"), "{}", seen.text());
    seen.go(&[KeyCode::Home]);
    assert!(seen.text().contains("│ /skill-0 "), "{}", seen.text());
}

#[test]
fn what_a_file_says_cannot_reach_the_terminal_or_show_a_secret() {
    let clean =
        |text: &str| servo_agent_plugin_sdk::display_safe(text).replace("s3cret", "[hidden]");
    let entry = HelpEntry::new("odd", "Says\u{1b}[2J s3cret\nthings").with_text("a\u{7}b s3cret");
    let odd = doc("agents", HelpTopic::Background, "List").with_section(Some(
        HelpSection::new("Agents", "").with_entries(vec![entry]),
    ));
    let screen = Screen::new(vec![odd], &clean);
    let item = &screen
        .topics
        .iter()
        .find(|topic| topic.name == "Agents")
        .unwrap()
        .items[0];
    assert_eq!(item.summary, "Says [hidden] things");
    assert_eq!(item.text, "ab [hidden]");
}

#[test]
fn a_line_never_starts_with_the_space_it_broke_at() {
    for width in 3..20 {
        let line = vec![Span::raw("take it back, or give the work away")];
        for row in wrapped(line, width) {
            assert!(!row[0].content.starts_with(' '), "at {width}: {row:?}");
        }
    }
}

/// No key at any size it can have draws outside the screen or stops it.
#[test]
fn it_is_drawn_at_every_size() {
    for width in [1, 12, 24, 40, 80, 109, 110, 200] {
        for height in [1, 6, 7, 9, 12, 18, 40] {
            let mut seen = Seen::of(docs(), width, height);
            for keys in ["", "jj", "/worktree"] {
                for ch in keys.chars() {
                    seen.go(&[KeyCode::Char(ch)]);
                }
                seen.press(ENTER);
                seen.go(&[KeyCode::PageDown, KeyCode::PageUp]);
            }
        }
    }
}

/// Every command this build ships has a topic, and a place in its order.
#[test]
fn the_terminals_own_commands_have_topics() {
    for command in crate::commands::builtins() {
        assert!(command.help_topic().is_some(), "/{}", command.name());
    }
}

#[test]
fn a_click_selects_a_topic_then_opens_it() {
    let mut seen = Seen::wide();
    let clicks = |seen: &mut Seen, words: &str| {
        let (x, y) = crate::app::clicking::tests::place(&seen.rows(), words);
        let clicked = seen.screen.click(x, y);
        seen.draw();
        clicked
    };
    assert_eq!(clicks(&mut seen, "Files and git"), Clicked::Moved);
    assert_eq!(seen.on(), ["Files and git"]);
    let (x, y) = crate::app::clicking::tests::place(&seen.rows(), "Background work");
    let again = seen.screen.click(x, y - 1);
    assert_eq!(again, Clicked::code(KeyCode::Enter));
    seen.go(&[KeyCode::Enter]);
    assert_eq!(seen.path(), "Help › Files and git");
    assert_eq!(clicks(&mut seen, "Help"), Clicked::Moved);
    assert_eq!(seen.path(), "Help");
    assert_eq!(seen.on(), ["Files and git"]);
    // What is beside the topic is in it.
    clicks(&mut seen, "Sessions");
    clicks(&mut seen, "/sessions");
    assert_eq!(seen.on(), ["Sessions", "/sessions"]);
}

/// Another program stands under a heading of its own, which no key or click lands on.
#[test]
fn a_group_is_below_the_others_of_its_topic() {
    let with = |own: Vec<HelpEntry>| {
        let codex = HelpEntry::new("codex", "Your own Codex").with_group("External Agents");
        let entries = own.into_iter().chain([codex]).collect();
        let section = HelpSection::new("Agents", "What they are.")
            .with_empty("Make one first.")
            .with_entries(entries);
        let doc = doc("agents", HelpTopic::Background, "List the agents");
        Seen::of(vec![doc.with_section(Some(section))], 130, 30)
    };
    let row = |seen: &Seen, words: &str| {
        let rows = seen.rows();
        let at = rows.iter().position(|row| row.contains(words));
        at.unwrap_or_else(|| panic!("{words}: {}", seen.text()))
    };
    let mut seen = with(vec![HelpEntry::new("reviewer", "Reviews a diff")]);
    let click = |seen: &mut Seen, words: &str| {
        let (x, y) = crate::app::clicking::tests::place(&seen.rows(), words);
        let clicked = seen.screen.click(x, y);
        seen.draw();
        clicked
    };
    click(&mut seen, "Agents");
    let heading = row(&seen, "External Agents ─");
    assert!(row(&seen, "Reviews a diff") < heading);
    assert_eq!(row(&seen, "Your own Codex"), heading + 1);
    let (x, y) = crate::app::clicking::tests::place(&seen.rows(), "codex");
    let shown = &seen.terminal.backend().buffer()[(x, y)];
    assert_eq!(Some(shown.fg), palette().style(Role::Codex).fg);
    click(&mut seen, "Your own Codex");
    assert_eq!(seen.on(), ["Agents", "codex"]);
    // Inside the topic it is the same list.
    assert!(row(&seen, "External Agents") > row(&seen, "reviewer"));

    let mut seen = with(Vec::new());
    click(&mut seen, "Agents");
    assert!(row(&seen, "Make one first.") < row(&seen, "External Agents ─"));
}
