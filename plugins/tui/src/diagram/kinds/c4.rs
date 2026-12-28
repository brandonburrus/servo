//! A C4 diagram, laid out as a flowchart: people, systems, and what they are inside of.

use std::collections::HashMap;
use std::fmt::Write as _;

use super::super::labels::Labels;
use super::super::read::{DEEPEST, MOST, Source, bracketed, line, split};
use super::{Part, Rows};

/// The arguments of a call, those with a name apart.
struct Call<'a> {
    name: &'a str,
    plain: Vec<String>,
    named: HashMap<&'a str, String>,
}

impl<'a> Call<'a> {
    fn read(entry: &'a str) -> Option<Self> {
        let (name, arguments) = bracketed(entry, '(', ')')?;
        let mut call = Self {
            name,
            plain: Vec::new(),
            named: HashMap::new(),
        };
        for argument in split(arguments, ',') {
            match argument
                .strip_prefix('$')
                .and_then(|named| named.split_once('='))
            {
                Some((name, value)) => {
                    call.named.insert(name.trim(), line(value));
                }
                None => call.plain.push(line(argument)),
            }
        }
        Some(call)
    }

    /// The argument at `place`, or the one named `name`.
    fn get(&self, place: usize, name: &str) -> &str {
        let named = self.named.get(name);
        named
            .or_else(|| self.plain.get(place))
            .map_or("", String::as_str)
    }
}

/// The rows of a call that is a node: its kind, and whether it is of a technology.
struct Kind {
    says: String,
    shape: (&'static str, &'static str),
    has_technology: bool,
}

pub(super) fn draw(mut source: Source, width: usize) -> Rows {
    source.take_title();
    let mut labels = Labels::default();
    let mut nodes = String::new();
    let mut edges = String::new();
    let mut ids: HashMap<String, String> = HashMap::new();
    let mut calls = 0;
    let mut open = 0_usize;
    for entry in &source.lines {
        let mut entry = entry.trim();
        if entry == "}" {
            open = open.checked_sub(1)?;
            nodes.push_str("end\n");
            continue;
        }
        if entry == "{" {
            continue;
        }
        calls += 1;
        let opens = entry.ends_with('{');
        entry = entry.trim_end_matches('{').trim_end();
        let call = Call::read(entry)?;
        if call.name.starts_with("Update") {
            continue;
        }
        if let Some(edge) = edge(&call, &ids, &mut labels) {
            edges.push_str(&edge?);
            continue;
        }
        let id = format!("n{calls}");
        if ids
            .insert(call.get(0, "alias").to_owned(), id.clone())
            .is_some()
            || calls > MOST
        {
            return None;
        }
        let label = Some(call.get(1, "label")).filter(|label| !label.is_empty());
        let label = label.unwrap_or_else(|| call.get(0, "alias")).to_owned();
        if let Some(says) = frame_of(&call) {
            let mut row = vec![(label, Part::GroupTitle)];
            if !says.is_empty() {
                row.push((format!(" · {says}"), Part::Line));
            }
            let title = labels.row(row);
            let _ = writeln!(nodes, "subgraph {id}[\"{title}\"]");
            if opens {
                open += 1;
            } else {
                nodes.push_str("end\n");
            }
            if open > DEEPEST {
                return None;
            }
            continue;
        }
        let kind = kind_of(call.name)?;
        let name = labels.text(&label, Part::Text);
        let mut rows = name;
        let (technology, description) = if kind.has_technology {
            (call.get(2, "techn"), call.get(3, "descr"))
        } else {
            ("", call.get(2, "descr"))
        };
        let says = if technology.is_empty() {
            kind.says
        } else {
            format!("{}: {technology}", kind.says)
        };
        // The name takes the tone of its node, which is known once it is drawn.
        labels.names(&rows);
        rows.extend(labels.text(&says, Part::Line));
        if !description.is_empty() {
            rows.extend(labels.text(description, Part::Text));
        }
        let (before, after) = kind.shape;
        let _ = writeln!(nodes, "{id}{before}\"{}\"{after}", rows.join("<br/>"));
    }
    if ids.is_empty() || open != 0 {
        return None;
    }
    let written = format!("flowchart TB\n{nodes}{edges}");
    labels.draw(&written, source.title.as_deref(), width)
}

/// What a call that is a frame says of itself beside its name.
fn frame_of(call: &Call<'_>) -> Option<String> {
    let says = |place, name| call.get(place, name).to_lowercase();
    Some(match call.name {
        "Enterprise_Boundary" => "enterprise".to_owned(),
        "System_Boundary" => "system".to_owned(),
        "Container_Boundary" => "container".to_owned(),
        "Boundary" => says(2, "type"),
        "Deployment_Node" | "Node" | "Node_L" | "Node_R" => call.get(2, "type").to_owned(),
        _ => return None,
    })
}

fn kind_of(name: &str) -> Option<Kind> {
    let (name, is_external) = name
        .strip_suffix("_Ext")
        .map_or((name, false), |name| (name, true));
    let (name, shape) = if let Some(name) = name.strip_suffix("Db") {
        (name, ("[(", ")]"))
    } else if let Some(name) = name.strip_suffix("Queue") {
        (name, ("[[", "]]"))
    } else if name == "Person" {
        (name, ("([", "])"))
    } else {
        (name, ("[", "]"))
    };
    if !matches!(name, "Person" | "System" | "Container" | "Component") {
        return None;
    }
    let says = match (shape.0, is_external) {
        ("[(", _) => format!("{name} database"),
        ("[[", _) => format!("{name} queue"),
        _ => name.to_owned(),
    };
    Some(Kind {
        says: if is_external {
            format!("External {}", says.to_lowercase())
        } else {
            says
        },
        shape,
        has_technology: matches!(name, "Container" | "Component"),
    })
}

/// The line that a call for a relation is: `Some(None)` when it is one that names
/// something unknown.
fn edge(
    call: &Call<'_>,
    ids: &HashMap<String, String>,
    labels: &mut Labels,
) -> Option<Option<String>> {
    let (skip, arrow, turns) = match call.name {
        "Rel" | "Rel_U" | "Rel_Up" | "Rel_D" | "Rel_Down" | "Rel_L" | "Rel_Left" | "Rel_R"
        | "Rel_Right" => (0, "-->", false),
        "Rel_Back" => (0, "-->", true),
        "BiRel" => (0, "<-->", false),
        "RelIndex" => (1, "-->", false),
        _ => return None,
    };
    let mut ends = [call.get(skip, "from"), call.get(skip + 1, "to")];
    if turns {
        ends.reverse();
    }
    let [Some(from), Some(to)] = ends.map(|end| ids.get(end)) else {
        return Some(None);
    };
    let label = call.get(skip + 2, "label");
    let technology = call.get(skip + 3, "techn");
    let mut rows = Vec::new();
    if !label.is_empty() {
        rows.extend(labels.text(label, Part::Text));
    }
    if !technology.is_empty() {
        rows.extend(labels.text(technology, Part::Line));
    }
    Some(Some(if rows.is_empty() {
        format!("{from} {arrow} {to}\n")
    } else {
        format!("{from} {arrow}|\"{}\"| {to}\n", rows.join("<br/>"))
    }))
}
