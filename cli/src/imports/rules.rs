//! Rules about commands as each tool writes them, as globs of `permissions.commands`.
//!
//! Servo's glob is some words and anything after them, so a rule is copied only when it says
//! that too. What does not is kept in its own words, for a person who writes it anew.

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::CommandGlob;

use super::starlark::PrefixRule;

/// What happens to a command, from what is easiest on it to what is hardest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Effect {
    Allow,
    Ask,
    Deny,
}

impl Effect {
    pub(super) const ALL: [Self; 3] = [Self::Deny, Self::Ask, Self::Allow];

    /// As the config of Servo, Claude Code and OpenCode writes it.
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Ask => "ask",
            Self::Deny => "deny",
        }
    }

    fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "allow" => Self::Allow,
            "ask" | "prompt" => Self::Ask,
            "deny" | "forbidden" => Self::Deny,
            _ => return None,
        })
    }

    /// What commands with it are called.
    pub(super) fn commands(self) -> &'static str {
        match self {
            Self::Allow => "allowed",
            Self::Ask => "asked about",
            Self::Deny => "denied",
        }
    }
}

/// What a tool's rules come to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Rules {
    pub(super) copied: Vec<(Effect, String)>,
    /// Those that would mean something else, as they are written, each with the reason.
    pub(super) left: Vec<(String, &'static str)>,
}

pub(super) const OTHER_TOOLS: &str = "they are for tools that Servo does not have";
pub(super) const WIDER: &str = "Servo would read them wider";
pub(super) const OVERRULED: &str = "a later rule there takes some of it back";
pub(super) const UNREADABLE: &str = "Servo cannot read them";

/// The most rules one source is read for: each is compared with the others.
const MOST_RULES: usize = 1000;
/// The longest pattern of OpenCode that is compared with another.
const LONGEST_PATTERN: usize = 256;

impl Rules {
    fn add(&mut self, effect: Effect, glob: Result<String, &'static str>, written: &str) {
        match glob {
            Ok(glob) => {
                let rule = (effect, glob);
                if !self.copied.contains(&rule) {
                    self.copied.push(rule);
                }
            }
            Err(why) => self.left.push((written.to_owned(), why)),
        }
    }

    /// Nothing is copied, since a rule that was not read could take another one back.
    fn too_many(count: usize) -> Self {
        let mut rules = Self::default();
        rules.left.push((format!("{count} rules"), UNREADABLE));
        rules
    }

    /// The rules of `permissions` in Claude Code's settings.
    pub(super) fn of_claude(permissions: &Map<String, Value>) -> Self {
        let mut rules = Self::default();
        for effect in Effect::ALL {
            let Some(written) = permissions.get(effect.as_str()).and_then(Value::as_array) else {
                continue;
            };
            for written in written {
                let shown = as_written(written);
                let line = format!("{} {shown}", effect.as_str());
                rules.add(effect, claude_glob(&shown), &line);
            }
        }
        rules
    }

    /// The rules of Codex's files.
    pub(super) fn of_codex(written: &[Result<PrefixRule, String>]) -> Self {
        /// More ways to write one command than any list of alternatives means to have.
        const MOST: usize = 64;
        let mut rules = Self::default();
        if written.len() > MOST_RULES {
            return Self::too_many(written.len());
        }
        for rule in written {
            let rule = match rule {
                Ok(rule) => rule,
                Err(written) => {
                    rules.left.push((written.clone(), UNREADABLE));
                    continue;
                }
            };
            let words: Vec<String> = rule.pattern.iter().map(|word| word.join("|")).collect();
            let line = format!("{} {}", rule.decision, words.join(" "));
            let ways = rule.pattern.iter().map(Vec::len);
            let ways = ways.fold(1usize, usize::saturating_mul);
            let fits = (1..=MOST).contains(&ways) && rule.pattern.len() <= MOST;
            let effect = Effect::parse(&rule.decision).filter(|_| fits);
            let Some(effect) = effect else {
                rules.left.push((line, UNREADABLE));
                continue;
            };
            let mut lines = vec![Vec::new()];
            for word in &rule.pattern {
                let longer = |line: &Vec<String>| {
                    let ends = word
                        .iter()
                        .map(|word| [&line[..], std::slice::from_ref(word)].concat());
                    ends.collect::<Vec<_>>()
                };
                lines = lines.iter().flat_map(longer).collect();
            }
            let globs: Result<Vec<String>, _> = lines
                .iter()
                .map(|line| match line.iter().any(|word| word.contains(' ')) {
                    true => Err(WIDER),
                    false => glob_of(&line.join(" ")),
                })
                .collect();
            match globs {
                Ok(globs) => {
                    for glob in globs {
                        rules.add(effect, Ok(glob), &line);
                    }
                }
                Err(why) => rules.left.push((line, why)),
            }
        }
        rules
    }

    /// The `permissions` of OpenCode's config, where the last rule that matches decides.
    pub(super) fn of_opencode(written: &[Value]) -> Self {
        struct Rule<'a> {
            action: &'a str,
            resource: &'a str,
            effect: Effect,
        }
        fn read(rule: &Value) -> Option<Rule<'_>> {
            let text = |key: &str| rule.get(key).and_then(Value::as_str);
            Some(Rule {
                action: text("action")?,
                resource: text("resource").unwrap_or("*"),
                effect: Effect::parse(text("effect")?)?,
            })
        }
        let mut rules = Self::default();
        if written.len() > MOST_RULES {
            return Self::too_many(written.len());
        }
        let long = |resource: &str| resource.len() > LONGEST_PATTERN;
        for (at, value) in written.iter().enumerate() {
            let Some(rule) = read(value) else {
                rules.left.push((as_written(value), UNREADABLE));
                continue;
            };
            let effect = rule.effect;
            let line = format!("{} {} {}", effect.as_str(), rule.action, rule.resource);
            let taken_back = written[at + 1..].iter().filter_map(read).any(|later| {
                // One that is harder on a command wins in Servo too, wherever it stands.
                matches!(later.action, "shell" | "*")
                    && later.effect < effect
                    // One too long to compare is taken to overlap.
                    && (long(rule.resource)
                        || long(later.resource)
                        || overlap(rule.resource, later.resource))
            });
            let glob = match rule.action {
                "shell" if long(rule.resource) => Err(UNREADABLE),
                "shell" if taken_back => Err(OVERRULED),
                "shell" => match rule.resource.strip_suffix(" *") {
                    Some(words) if !words.contains('?') => glob_of(words),
                    _ => Err(WIDER),
                },
                "*" => Err(WIDER),
                _ => Err(OTHER_TOOLS),
            };
            rules.add(effect, glob, &line);
        }
        rules
    }
}

fn as_written(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        value => value.to_string(),
    }
}

/// The glob for `rule` of Claude Code, such as `Bash(git push:*)`.
fn claude_glob(rule: &str) -> Result<String, &'static str> {
    if rule == "Bash" {
        return Err(WIDER);
    }
    let inside = rule
        .strip_prefix("Bash(")
        .and_then(|rule| rule.strip_suffix(')'))
        .ok_or(OTHER_TOOLS)?;
    let words = inside
        .strip_suffix(":*")
        .or_else(|| inside.strip_suffix(" *"))
        // It is that line alone, or a word that it only starts with.
        .ok_or(WIDER)?;
    glob_of(words)
}

/// The glob for `words` and whatever follows them, when Servo's means just that.
fn glob_of(words: &str) -> Result<String, &'static str> {
    // Servo compares the words a shell makes of a line, and `*` is anything to it.
    let odd = |c: char| c.is_control() || "*'\"\\$`&|;<>(){}#".contains(c);
    let first = words.split(' ').next().unwrap_or_default();
    let spaced = words.split(' ').any(str::is_empty);
    if words.contains(odd) || spaced || first.contains('=') {
        return Err(WIDER);
    }
    let glob = CommandGlob::parse(words).map_err(|_| UNREADABLE)?;
    Ok(glob.as_str().to_owned())
}

/// Whether some command matches both patterns of OpenCode, in which `*` is anything, `?` is
/// one character, and ` *` at the end is there or not.
fn overlap(one: &str, other: &str) -> bool {
    let forms = |pattern: &str| {
        let bare = pattern.strip_suffix(" *").map(str::to_owned);
        let forms = [Some(pattern.to_owned()), bare];
        forms
            .into_iter()
            .flatten()
            .map(|form| form.chars().collect::<Vec<char>>())
    };
    forms(one).any(|one| forms(other).any(|other| meet(&one, &other)))
}

fn meet(one: &[char], other: &[char]) -> bool {
    // Whether what is left of each can be the same, from the ends back.
    let mut after = vec![vec![false; other.len() + 1]; one.len() + 1];
    for i in (0..=one.len()).rev() {
        for j in (0..=other.len()).rev() {
            after[i][j] = match (one.get(i), other.get(j)) {
                (None, None) => true,
                (Some('*'), _) if after[i + 1][j] => true,
                (_, Some('*')) if after[i][j + 1] => true,
                (Some('*'), Some(_)) => after[i][j + 1],
                (Some(_), Some('*')) => after[i + 1][j],
                (Some(a), Some(b)) => (a == b || *a == '?' || *b == '?') && after[i + 1][j + 1],
                _ => false,
            };
        }
    }
    after[0][0]
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn copied(rules: &Rules) -> Vec<String> {
        let said = |(effect, glob): &(Effect, String)| format!("{} {glob}", effect.as_str());
        rules.copied.iter().map(said).collect()
    }

    fn left(rules: &Rules) -> Vec<(&str, &str)> {
        let left = rules.left.iter();
        left.map(|(written, why)| (written.as_str(), *why))
            .collect()
    }

    #[test]
    fn rules_too_long_or_too_many_to_compare_are_left() {
        let pattern = vec![vec!["a".to_owned()]; 65];
        let decision = "allow".to_owned();
        let rules = Rules::of_codex(&[Ok(PrefixRule { pattern, decision })]);
        assert!(copied(&rules).is_empty());
        assert_eq!(rules.left[0].1, UNREADABLE);

        let shell = |resource: &str, effect: &str| json!({"action": "shell", "resource": resource, "effect": effect});
        let long = format!("{} *", "a".repeat(300));
        let written = [shell("ls *", "deny"), shell(&long, "allow")];
        let rules = Rules::of_opencode(&written);
        assert!(copied(&rules).is_empty());
        assert_eq!(left(&rules)[0], ("deny shell ls *", OVERRULED));
        assert_eq!(left(&rules)[1].1, UNREADABLE);

        let rules = Rules::of_opencode(&vec![shell("ls *", "allow"); 1001]);
        assert!(copied(&rules).is_empty());
        assert_eq!(left(&rules), [("1001 rules", UNREADABLE)]);
    }

    #[test]
    fn a_rule_of_claude_code_is_copied_when_it_means_words_and_what_follows() {
        let permissions = json!({
            "allow": ["Bash(git status:*)", "Bash(npm test)", "Bash(ls*)", "Bash", "Bash(*)"],
            "ask": ["Bash(git push *)", "Bash(git push:*)"],
            "deny": ["Bash(rm -rf:*)", "Read(./.env)", "Bash(git * main:*)",
                     "Bash(A=1 make:*)", "Bash(echo \"a b\":*)", "Bash(:*)", "mcp__x", 3],
        });
        let rules = Rules::of_claude(permissions.as_object().unwrap());
        assert_eq!(
            copied(&rules),
            ["deny rm -rf", "ask git push", "allow git status"]
        );
        assert_eq!(
            left(&rules),
            [
                ("deny Read(./.env)", OTHER_TOOLS),
                ("deny Bash(git * main:*)", WIDER),
                ("deny Bash(A=1 make:*)", WIDER),
                ("deny Bash(echo \"a b\":*)", WIDER),
                ("deny Bash(:*)", WIDER),
                ("deny mcp__x", OTHER_TOOLS),
                ("deny 3", OTHER_TOOLS),
                ("allow Bash(npm test)", WIDER),
                ("allow Bash(ls*)", WIDER),
                ("allow Bash", WIDER),
                ("allow Bash(*)", WIDER),
            ]
        );
    }

    #[test]
    fn a_rule_of_codex_becomes_one_for_each_way_to_write_it() {
        let rule = |pattern: &[&[&str]], decision: &str| {
            let words = |words: &&[&str]| words.iter().map(|&word| word.to_owned()).collect();
            Ok(PrefixRule {
                pattern: pattern.iter().map(words).collect(),
                decision: decision.to_owned(),
            })
        };
        let many = ["a", "b", "c", "d", "e"];
        let rules = Rules::of_codex(&[
            rule(&[&["git"], &["push", "pull"]], "forbidden"),
            rule(&[&["npm"], &["test"]], "prompt"),
            rule(&[&["ls"]], "allow"),
            rule(&[&["echo"], &["a b"]], "allow"),
            rule(&[&many, &many, &many], "allow"),
            rule(&[&["x"], &[]], "allow"),
            rule(&[&["x"]], "other"),
            Err("prefix_rule(X)".to_owned()),
        ]);
        assert_eq!(
            copied(&rules),
            ["deny git push", "deny git pull", "ask npm test", "allow ls"]
        );
        let whys: Vec<&str> = left(&rules).into_iter().map(|(_, why)| why).collect();
        assert_eq!(
            whys,
            [WIDER, UNREADABLE, UNREADABLE, UNREADABLE, UNREADABLE]
        );
    }

    #[test]
    fn a_rule_of_opencode_that_a_later_one_softens_is_not_copied() {
        let rule = |effect: &str, action: &str, resource: &str| json!({ "effect": effect, "action": action, "resource": resource });
        let rules = Rules::of_opencode(&[
            rule("allow", "shell", "*"),
            rule("deny", "shell", "git *"),
            rule("allow", "shell", "git status *"),
            rule("deny", "shell", "npm publish *"),
            rule("allow", "shell", "npm *"),
            rule("ask", "shell", "rm *"),
            rule("allow", "shell", "cargo *"),
            rule("deny", "shell", "cargo publish *"),
            rule("deny", "shell", "ls"),
            rule("deny", "shell", "l? *"),
            rule("deny", "edit", "*"),
            json!("odd"),
        ]);
        // `cargo publish` is denied in Servo as well, whatever `cargo` alone has.
        assert_eq!(
            copied(&rules),
            [
                "allow git status",
                "allow npm",
                "ask rm",
                "allow cargo",
                "deny cargo publish"
            ]
        );
        assert_eq!(
            left(&rules),
            [
                ("allow shell *", WIDER),
                ("deny shell git *", OVERRULED),
                ("deny shell npm publish *", OVERRULED),
                ("deny shell ls", WIDER),
                ("deny shell l? *", WIDER),
                ("deny edit *", OTHER_TOOLS),
                ("odd", UNREADABLE),
            ]
        );
        let all = Rules::of_opencode(&[rule("deny", "shell", "rm *"), rule("allow", "*", "*")]);
        assert_eq!(copied(&all), [""; 0]);
    }

    #[test]
    fn two_patterns_overlap_when_one_command_matches_both() {
        for (one, other, both) in [
            ("git *", "git status *", true),
            ("git *", "git", true),
            ("git *", "gi? push", true),
            ("git push *", "git pull *", false),
            ("*", "anything", true),
            ("a*c", "*b", false),
            ("a*c", "*bc", true),
            ("npm *", "npmx", false),
        ] {
            assert_eq!(overlap(one, other), both, "{one} and {other}");
            assert_eq!(overlap(other, one), both, "{other} and {one}");
        }
    }
}
