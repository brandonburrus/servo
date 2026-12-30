//! A page that draws boxes and the arrows between them, from left to right.
//!
//! A command says what the boxes are and what follows what, and the surface places them. The
//! description is plain data, so a surface in another process draws the same page.

use serde::{Deserialize, Serialize};

use crate::browser::BrowserCell;
use crate::page_actions::PageAction;
use crate::theme::Role;

/// What a [`PageContent::Diagram`](crate::PageContent::Diagram) draws.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Diagram {
    pub boxes: Vec<DiagramBox>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<DiagramGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<DiagramLink>,
    /// The box the page opens on, by its place. When the page is shown anew, one other than
    /// the first takes the person there.
    #[serde(default)]
    pub start: usize,
    /// What can be done whatever box the person is on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PageAction>,
    /// The workflow that the title of its page begins with, as it is written there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
}

/// One box.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DiagramBox {
    /// What stays the same when the page is shown anew, and what
    /// [`PageAct::rows`](crate::PageAct::rows) calls it.
    pub id: String,
    /// The line at its top.
    pub name: String,
    /// The line under that, such as how it stands. A space goes between two cells.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub state: Vec<BrowserCell>,
    /// What does its work, which its Mermaid shows by the shape.
    #[serde(default, skip_serializing_if = "DiagramKind::is_agent")]
    pub kind: DiagramKind,
    /// The group that it is in, by its place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inside: Option<usize>,
    /// What is said of it under the diagram while the person is on it.
    #[serde(default)]
    pub about: BrowserCell,
    /// What can be done to it, the most likely first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PageAction>,
}

impl DiagramBox {
    #[must_use]
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            state: Vec::new(),
            kind: DiagramKind::Agent,
            inside: None,
            about: BrowserCell::new("", Role::Dim),
            actions: Vec::new(),
        }
    }

    with_fields!(
        with_state => state: Vec<BrowserCell>,
        with_kind => kind: DiagramKind,
        with_inside => inside: Option<usize>,
        with_about => about: BrowserCell,
        with_actions => actions: Vec<PageAction>,
    );

    /// The line that says how it stands.
    #[must_use]
    pub fn standing(&self) -> String {
        let cells: Vec<&str> = self.state.iter().map(|cell| cell.text.as_str()).collect();
        cells.join(" ")
    }
}

/// What does the work of a box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DiagramKind {
    #[default]
    Agent,
    Command,
    /// It asks the owner.
    Question,
}

impl DiagramKind {
    #[allow(clippy::trivially_copy_pass_by_ref)] // What serde calls it with.
    fn is_agent(&self) -> bool {
        *self == Self::Agent
    }

    /// What a box of this kind is written between.
    fn shape(self) -> (&'static str, &'static str) {
        match self {
            Self::Agent => ("[", "]"),
            Self::Command => ("{{", "}}"),
            Self::Question => ("{", "}"),
        }
    }
}

/// A frame around boxes that belong together.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DiagramGroup {
    /// What stands in its edge.
    pub title: String,
    /// The group that it is in, by its place, which is before its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inside: Option<usize>,
}

impl DiagramGroup {
    #[must_use]
    pub fn new(title: impl Into<String>, inside: Option<usize>) -> Self {
        Self {
            title: title.into(),
            inside,
        }
    }
}

/// What an arrow begins or ends at, by its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DiagramEnd {
    Box(usize),
    Group(usize),
}

impl DiagramEnd {
    fn name(self) -> String {
        match self {
            Self::Box(at) => format!("b{at}"),
            Self::Group(at) => format!("g{at}"),
        }
    }
}

/// An arrow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DiagramLink {
    pub from: DiagramEnd,
    pub to: DiagramEnd,
}

impl DiagramLink {
    #[must_use]
    pub const fn new(from: DiagramEnd, to: DiagramEnd) -> Self {
        Self { from, to }
    }
}

/// `text` as a label of Mermaid, on one line.
fn label(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '#' => out.push_str("#35;"),
            '"' => out.push_str("#quot;"),
            '<' => out.push_str("#lt;"),
            '>' => out.push_str("#gt;"),
            letter if letter.is_whitespace() => out.push(' '),
            letter => out.push(letter),
        }
    }
    out
}

impl Diagram {
    #[must_use]
    pub fn new(boxes: Vec<DiagramBox>, groups: Vec<DiagramGroup>, links: Vec<DiagramLink>) -> Self {
        Self {
            boxes,
            groups,
            links,
            start: 0,
            actions: Vec::new(),
            workflow: None,
        }
    }

    with_fields!(
        with_start => start: usize,
        with_actions => actions: Vec<PageAction>,
        with_workflow => workflow: Option<String>,
    );

    /// The diagram in Mermaid, which other programs draw too.
    #[must_use]
    pub fn mermaid(&self) -> String {
        let mut lines = vec!["flowchart LR".to_owned()];
        self.inside(None, 1, &mut lines);
        for link in &self.links {
            lines.push(format!("  {} --> {}", link.from.name(), link.to.name()));
        }
        lines.join("\n")
    }

    fn inside(&self, group: Option<usize>, depth: usize, lines: &mut Vec<String>) {
        let indent = "  ".repeat(depth);
        for (at, each) in self.boxes.iter().enumerate() {
            if each.inside != group {
                continue;
            }
            let state = match each.state.is_empty() {
                true => String::new(),
                false => format!("<br/>{}", label(&each.standing())),
            };
            let (open, close) = each.kind.shape();
            let name = label(&each.name);
            lines.push(format!("{indent}b{at}{open}\"{name}{state}\"{close}"));
        }
        // A group comes before those in it, so this ends.
        let from = group.map_or(0, |group| group + 1);
        for (at, each) in self.groups.iter().enumerate().skip(from) {
            if each.inside != group {
                continue;
            }
            lines.push(format!(
                "{indent}subgraph g{at}[\"{}\"]",
                label(&each.title)
            ));
            self.inside(Some(at), depth + 1, lines);
            lines.push(format!("{indent}end"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diagram_is_written_as_mermaid() {
        let state = vec![
            BrowserCell::new("✓4", Role::User),
            BrowserCell::new("◆2", Role::Agent),
        ];
        let boxes = vec![
            DiagramBox::new("find", "Find \"it\""),
            DiagramBox::new("test", "Test#2: <a>")
                .with_state(state)
                .with_inside(Some(1)),
        ];
        let groups = vec![
            DiagramGroup::new("Convert", None),
            DiagramGroup::new("a.js", Some(0)),
        ];
        let link = DiagramLink::new(DiagramEnd::Box(0), DiagramEnd::Group(0));
        let diagram = Diagram::new(boxes, groups, vec![link]);
        assert_eq!(
            diagram.mermaid(),
            "flowchart LR\n  \
               b0[\"Find #quot;it#quot;\"]\n  \
               subgraph g0[\"Convert\"]\n    \
                 subgraph g1[\"a.js\"]\n      \
                   b1[\"Test#35;2: #lt;a#gt;<br/>✓4 ◆2\"]\n    \
                 end\n  \
               end\n  \
               b0 --> g0"
        );
    }
}
