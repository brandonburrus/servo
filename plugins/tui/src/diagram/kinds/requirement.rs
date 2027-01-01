//! A requirement diagram, laid out as a class diagram: a requirement and an element are
//! boxes with their fields under a rule.

use std::collections::HashMap;
use std::fmt::Write as _;

use servo_agent_plugin_sdk::palette::Code;

use super::super::labels::Labels;
use super::super::page::widest;
use super::super::read::{MOST, Source, line, word};
use super::{Part, Rows};

const RELATIONS: [&str; 7] = [
    "contains",
    "copies",
    "derives",
    "satisfies",
    "verifies",
    "refines",
    "traces",
];

/// A requirement or an element, with the kind it says over its name.
struct Node {
    name: String,
    kind: &'static str,
    fields: Vec<(String, String)>,
}

pub(super) fn draw(mut source: Source, width: usize) -> Rows {
    source.take_title();
    let mut nodes: Vec<Node> = Vec::new();
    let mut relations: Vec<(String, String, String)> = Vec::new();
    let mut direction = String::new();
    let mut lines = source.lines.iter();
    while let Some(entry) = lines.next() {
        let (first, rest) = word(entry);
        if let Some(kind) = kind_of(first).filter(|_| rest.ends_with('{')) {
            let mut fields = Vec::new();
            loop {
                let field = lines.next()?.trim();
                if field == "}" {
                    break;
                }
                let (name, value) = field.split_once(':')?;
                let name = match name.trim().to_lowercase().as_str() {
                    "verifymethod" => "verified by".to_owned(),
                    name => name.to_owned(),
                };
                fields.push((name, line(value)));
            }
            nodes.push(Node {
                name: name_of(rest.trim_end_matches('{')),
                kind,
                fields,
            });
            continue;
        }
        match first {
            "direction" if ["TB", "BT", "LR", "RL"].contains(&rest) => {
                rest.clone_into(&mut direction)
            }
            "classDef" | "class" | "style" => {}
            _ => relations.push(relation(entry)?),
        }
    }
    if nodes.is_empty() || nodes.len() > MOST || relations.len() > MOST {
        return None;
    }

    let mut labels = Labels::default();
    let mut written = String::from("classDiagram\n");
    if !direction.is_empty() {
        let _ = writeln!(written, "  direction {direction}");
    }
    let mut ids: HashMap<&str, usize> = HashMap::new();
    for (id, node) in nodes.iter().enumerate() {
        // The renderer keeps a class's name on one row, so the kind is a row of its own
        // over it, as an annotation is.
        let tone = if node.kind == "Element" {
            Part::Store
        } else {
            Part::Step
        };
        let name = labels.row(vec![(node.name.clone(), tone)]);
        let kind = labels.row(vec![(node.kind.to_owned(), Part::Line)]);
        labels.node(&name, tone);
        let _ = writeln!(written, "  class c{id}[\"{name}\"] {{\n    <<{kind}>>");
        let names = widest(node.fields.iter().map(|(name, _)| name.as_str()));
        for (name, value) in &node.fields {
            for (row, value) in super::super::page::wrapped(value, 36)
                .into_iter()
                .enumerate()
            {
                let name = if row == 0 { name.as_str() } else { "" };
                let tone = tone_of(name, &value);
                let row = vec![
                    (format!("{name:names$}  "), Part::Syntax(Code::Variable)),
                    (value, tone),
                ];
                let _ = writeln!(written, "    {}", labels.row(row));
            }
        }
        written.push_str("  }\n");
        ids.insert(&node.name, id);
    }
    for (from, to, relation) in &relations {
        let (from, to) = (ids.get(from.as_str())?, ids.get(to.as_str())?);
        let label = labels.row(vec![(relation.clone(), Part::Text)]);
        let _ = writeln!(written, "  c{from} ..> c{to} : {label}");
    }
    labels.draw(&written, source.title.as_deref(), width)
}

fn kind_of(word: &str) -> Option<&'static str> {
    Some(match word {
        "requirement" => "Requirement",
        "functionalRequirement" => "Functional requirement",
        "interfaceRequirement" => "Interface requirement",
        "performanceRequirement" => "Performance requirement",
        "physicalRequirement" => "Physical requirement",
        "designConstraint" => "Design constraint",
        "element" => "Element",
        _ => return None,
    })
}

/// A name without the class that styles it.
fn name_of(raw: &str) -> String {
    line(raw.split_once(":::").map_or(raw, |(name, _)| name))
}

/// `one - satisfies -> other`, or the same the other way round.
fn relation(entry: &str) -> Option<(String, String, String)> {
    let (from, relation, to) = if let Some((left, to)) = entry.split_once("->") {
        let (from, relation) = left.rsplit_once(" -")?;
        (from, relation, to)
    } else {
        let (to, right) = entry.split_once("<-")?;
        let (relation, from) = right.split_once("- ")?;
        (from, relation, to)
    };
    let relation = relation.trim().to_lowercase();
    let known = RELATIONS.contains(&relation.as_str());
    known.then(|| (name_of(from), name_of(to), relation))
}

fn tone_of(name: &str, value: &str) -> Part {
    match (name, value.to_lowercase().as_str()) {
        ("risk", "high") => Part::Critical,
        ("risk", "medium") => Part::Decision,
        ("risk", "low") => Part::Terminal,
        _ => Part::Text,
    }
}
