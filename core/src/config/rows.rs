//! `tui.components`: what the terminal's title line and status line show.

use std::path::Path;

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{Row, RowEntry, RowScript, RowTemplate, Rows};

use super::error::ConfigError;
use super::extract::located;
use super::files::{KeyPath, Origins};

/// The two lines, by the name config gives each.
const LINES: [&str; 2] = ["titleline", "statusline"];
/// The lists of a line, from left to right.
const GROUPS: [&str; 3] = ["left", "center", "right"];
/// The keys of an entry that runs a program.
const SCRIPT_KEYS: [&str; 5] = ["command", "args", "refresh_s", "every_s", "timeout_s"];
/// How many entries a list holds.
pub(super) const ENTRIES: usize = 8;
/// The most seconds that `refresh_s` and `every_s` can be.
pub(super) const SLOWEST: u32 = 3600;
/// The most seconds that `timeout_s` can be.
pub(super) const LONGEST_RUN: u32 = 30;
/// How many programs the two lines run together.
const SCRIPTS: usize = 4;

/// A project may arrange the values Servo knows, and only the person names a program:
/// a cloned repository must not start one. A line the person gave to a program stays
/// that program's.
pub(super) fn narrow_project_rows(
    layer: &mut Value,
    base: &Value,
    source: &Path,
) -> Result<(), ConfigError> {
    let Some(lines) = layer
        .pointer_mut("/tui/components")
        .and_then(Value::as_object_mut)
    else {
        return Ok(());
    };
    for name in LINES {
        let Some(line) = lines.get(name).and_then(Value::as_object) else {
            continue;
        };
        for group in GROUPS {
            let entries = line.get(group).and_then(Value::as_array);
            let program = entries
                .into_iter()
                .flatten()
                .position(|entry| entry.get("command").is_some());
            if let Some(at) = program {
                return Err(ConfigError::file(
                    source,
                    format!(
                        "sets tui.components.{name}.{group}[{at}].command, which only user \
                         config may set"
                    ),
                    "move the entry to ~/.servo/config.json; a cloned repository must not be \
                     able to run a program on your machine",
                ));
            }
        }
        if base
            .pointer(&format!("/tui/components/{name}/command"))
            .is_some()
        {
            lines.remove(name);
        }
    }
    Ok(())
}

/// Read the two lines out of the merged `tui.components`.
pub(super) fn extract_rows(components: &Value, origins: &Origins) -> Result<Rows, ConfigError> {
    let defaults = Rows::default();
    let reader = Reader { origins };
    let title = reader.line(components, "titleline", defaults.titleline)?;
    let status = reader.line(components, "statusline", defaults.statusline)?;
    if title.scripts().chain(status.scripts()).count() > SCRIPTS {
        return Err(reader.wrong(
            &[],
            "to more than four programs",
            "the title line and the status line run at most four together",
        ));
    }
    Ok(Rows::default()
        .with_titleline(title)
        .with_statusline(status))
}

struct Reader<'a> {
    origins: &'a Origins,
}

impl Reader<'_> {
    /// `sets tui.components.<path> <what>`, laid to the file that wrote it.
    fn wrong(&self, path: &[&str], what: &str, hint: &str) -> ConfigError {
        let mut key: KeyPath = vec!["tui".to_owned(), "components".to_owned()];
        // An entry of a list has no origin of its own.
        key.extend(
            path.iter()
                .map(|part| part.split('[').next().unwrap_or(part).to_owned()),
        );
        let shown: String = path.iter().map(|part| format!(".{part}")).collect();
        located(
            self.origins,
            &key,
            format!("sets tui.components{shown} {what}"),
            hint,
        )
    }

    fn line(&self, components: &Value, name: &str, default: Row) -> Result<Row, ConfigError> {
        let Some(line) = components.get(name).and_then(Value::as_object) else {
            return Ok(default);
        };
        if SCRIPT_KEYS.iter().any(|key| line.contains_key(*key)) {
            if GROUPS.iter().any(|group| line.contains_key(*group)) {
                return Err(self.wrong(
                    &[name],
                    "to lists and a program",
                    "a line is left, center, and right lists or one command, not both",
                ));
            }
            return Ok(Row::Script(self.script(line, &[name])?));
        }
        let Row::Parts {
            left,
            center,
            right,
        } = default
        else {
            return Ok(default);
        };
        Ok(Row::Parts {
            left: self.group(line, name, "left", left)?,
            center: self.group(line, name, "center", center)?,
            right: self.group(line, name, "right", right)?,
        })
    }

    fn group(
        &self,
        line: &Map<String, Value>,
        name: &str,
        group: &str,
        default: Vec<RowEntry>,
    ) -> Result<Vec<RowEntry>, ConfigError> {
        let Some(value) = line.get(group) else {
            return Ok(default);
        };
        let Some(entries) = value.as_array() else {
            return Err(self.wrong(
                &[name, group],
                "to something that is not a list",
                "write a list of templates, such as [\"{branch}\"]",
            ));
        };
        if entries.len() > ENTRIES {
            return Err(self.wrong(
                &[name, group],
                &format!("to {} entries", entries.len()),
                &format!("a list holds at most {ENTRIES}; one template can hold several values"),
            ));
        }
        entries
            .iter()
            .enumerate()
            .map(|(at, entry)| {
                let place = format!("{group}[{at}]");
                let path = [name, place.as_str()];
                match entry {
                    Value::String(source) => RowTemplate::parse(source)
                        .map(RowEntry::Template)
                        .map_err(|error| {
                            let what = format!("to \"{source}\", {}", error.problem);
                            self.wrong(&path, &what, &error.hint)
                        }),
                    Value::Object(program) => {
                        if let Some(key) = program
                            .keys()
                            .find(|key| !SCRIPT_KEYS.contains(&key.as_str()))
                        {
                            return Err(self.wrong(
                                &[name, &place, key],
                                "to something this build does not read",
                                "a program takes command, args, refresh_s, every_s, and timeout_s",
                            ));
                        }
                        self.script(program, &path).map(RowEntry::Script)
                    }
                    _ => Err(self.wrong(
                        &path,
                        "to something that is not a template",
                        "write a template, such as \"{branch}\", or an object with command",
                    )),
                }
            })
            .collect()
    }

    fn script(&self, block: &Map<String, Value>, path: &[&str]) -> Result<RowScript, ConfigError> {
        let command = match block.get("command") {
            Some(Value::String(command)) => command,
            Some(_) => {
                return Err(self.at(path, "command", "to something that is not text", ABSOLUTE));
            }
            None => {
                return Err(self.wrong(
                    path,
                    "without a command",
                    "a program is an object with command, and maybe args, refresh_s, every_s, \
                     and timeout_s",
                ));
            }
        };
        if !Path::new(command).is_absolute() {
            return Err(self.at(path, "command", &format!("to \"{command}\""), ABSOLUTE));
        }
        let script = RowScript::new(command);
        let args = match block.get("args") {
            None => Vec::new(),
            Some(args) => args
                .as_array()
                .and_then(|args| {
                    args.iter()
                        .map(|arg| arg.as_str().map(str::to_owned))
                        .collect::<Option<Vec<_>>>()
                })
                .ok_or_else(|| {
                    self.at(
                        path,
                        "args",
                        "to something that is not a list of text",
                        "write a list of strings",
                    )
                })?,
        };
        let refresh = self.seconds(block, path, "refresh_s", SLOWEST)?;
        let every = self.seconds(block, path, "every_s", SLOWEST)?;
        let timeout = self.seconds(block, path, "timeout_s", LONGEST_RUN)?;
        let (refresh_s, timeout_s) = (script.refresh_s, script.timeout_s);
        Ok(script
            .with_args(args)
            .with_refresh_s(refresh.unwrap_or(refresh_s))
            .with_every_s(every)
            .with_timeout_s(timeout.unwrap_or(timeout_s)))
    }

    fn at(&self, path: &[&str], key: &str, what: &str, hint: &str) -> ConfigError {
        let path: Vec<&str> = path.iter().copied().chain([key]).collect();
        self.wrong(&path, what, hint)
    }

    fn seconds(
        &self,
        block: &Map<String, Value>,
        path: &[&str],
        key: &str,
        most: u32,
    ) -> Result<Option<u32>, ConfigError> {
        let Some(value) = block.get(key) else {
            return Ok(None);
        };
        value
            .as_u64()
            .and_then(|seconds| u32::try_from(seconds).ok())
            .filter(|seconds| (1..=most).contains(seconds))
            .map(Some)
            .ok_or_else(|| {
                self.at(
                    path,
                    key,
                    &format!("to {value}"),
                    &format!("use 1 to {most} seconds"),
                )
            })
    }
}

const ABSOLUTE: &str = "write the absolute path of a program";

#[cfg(test)]
mod tests {
    use serde_json::json;
    use servo_agent_plugin_sdk::{RowPart, RowValue};

    use super::*;

    fn read(components: &Value) -> Result<Rows, ConfigError> {
        extract_rows(components, &Origins::new())
    }

    fn problem(components: &Value) -> String {
        read(components)
            .expect_err("a config that is wrong")
            .problem()
            .to_owned()
    }

    #[test]
    fn a_list_that_is_set_takes_the_place_of_that_list_alone() {
        let rows = read(&json!({ "titleline": { "right": ["{branch}"], "center": [] } }))
            .expect("one list");
        let Row::Parts { left, right, .. } = &rows.titleline else {
            panic!("lists");
        };
        assert_eq!(left.len(), 1, "the default stays");
        let [RowEntry::Template(template)] = right.as_slice() else {
            panic!("one template");
        };
        assert_eq!(template.parts(), [RowPart::Value(RowValue::Branch, None)]);
        assert_eq!(rows.statusline, Rows::default().statusline);
    }

    #[test]
    fn a_program_can_be_an_entry_or_the_whole_line() {
        let program = json!({ "command": "/bin/state", "args": ["-s"], "every_s": 30 });
        let rows = read(&json!({ "titleline": { "left": [program] }, "statusline": program }))
            .expect("programs");
        let wanted = RowScript::new("/bin/state")
            .with_args(vec!["-s".to_owned()])
            .with_every_s(Some(30));
        assert_eq!(rows.statusline, Row::Script(wanted.clone()));
        assert_eq!(rows.titleline.scripts().next(), Some(&wanted));
    }

    #[test]
    fn each_mistake_names_the_key_it_is_in() {
        let line = |value: Value| json!({ "statusline": value });
        for (components, wanted) in [
            (
                line(json!({ "left": ["{model}", "{modle}"] })),
                "sets tui.components.statusline.left[1] to \"{modle}\", and {modle} is not a value",
            ),
            (
                line(json!({ "right": ["tokens.in"] })),
                "sets tui.components.statusline.right[0] to \"tokens.in\", which is a word and \
                 not a value",
            ),
            (
                line(json!({ "command": "/bin/a", "left": [] })),
                "sets tui.components.statusline to lists and a program",
            ),
            (
                line(json!({ "command": "status.sh" })),
                "sets tui.components.statusline.command to \"status.sh\"",
            ),
            (
                line(json!({ "left": [{ "command": "/bin/a", "timeout_s": 90 }] })),
                "sets tui.components.statusline.left[0].timeout_s to 90",
            ),
            (
                line(json!({ "left": [{ "command": "/bin/a", "shell": true }] })),
                "sets tui.components.statusline.left[0].shell to something this build does not read",
            ),
            (
                line(json!({ "left": [{ "args": [] }] })),
                "sets tui.components.statusline.left[0] without a command",
            ),
            (
                line(json!({ "left": [{ "command": "/bin/a", "args": "x" }] })),
                "sets tui.components.statusline.left[0].args to something that is not a list of text",
            ),
            (
                line(json!({ "left": [{ "command": 1 }] })),
                "sets tui.components.statusline.left[0].command to something that is not text",
            ),
            (
                line(json!({ "left": "{model}" })),
                "sets tui.components.statusline.left to something that is not a list",
            ),
            (
                line(json!({ "left": [1] })),
                "sets tui.components.statusline.left[0] to something that is not a template",
            ),
            (
                line(json!({ "left": vec!["{cwd}"; 9] })),
                "sets tui.components.statusline.left to 9 entries",
            ),
            (
                line(json!({ "left": vec![json!({ "command": "/bin/a" }); 5] })),
                "sets tui.components to more than four programs",
            ),
        ] {
            assert_eq!(problem(&components), wanted);
        }
    }

    #[test]
    fn a_project_arranges_values_and_names_no_program() {
        let narrow = |mut layer: Value, base: Value| {
            narrow_project_rows(&mut layer, &base, Path::new("/p/.servo.json")).map(|()| layer)
        };
        let lists = json!({ "tui": { "components": { "statusline": { "left": ["{model}"] } } } });
        assert_eq!(
            narrow(lists.clone(), json!({})).expect("a list of values"),
            lists
        );
        let program = json!({ "tui": { "components": {
            "statusline": { "right": ["{cost}", { "command": "/bin/a" }] }
        } } });
        let error = narrow(program, json!({})).expect_err("a program");
        assert_eq!(
            error.problem(),
            "sets tui.components.statusline.right[1].command, which only user config may set"
        );
        let given = json!({ "tui": { "components": { "statusline": { "command": "/bin/a" } } } });
        let kept = narrow(lists, given).expect("a line that is not the project's");
        assert_eq!(kept, json!({ "tui": { "components": {} } }));
    }
}
