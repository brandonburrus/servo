//! What a command did to the memories of the owner, as the log keeps it and as people read it.

use serde::{Deserialize, Serialize};

use super::OutputAnnotation;

/// The plugin that keeps memories.
const PLUGIN: &str = "memory";
const KIND: &str = "notes";

/// What became of a memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MemoryDid {
    /// The model read it.
    Loaded,
    Saved,
    Changed,
    Removed,
}

/// One thing that a command did to a memory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct MemoryTouch {
    pub did: MemoryDid,
    /// Whether it only waits for the owner's approval.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waits: bool,
    /// Whether the memory is for every project.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub everywhere: bool,
    pub name: String,
    /// The one line that says the fact.
    pub about: String,
}

impl MemoryTouch {
    #[must_use]
    pub fn new(did: MemoryDid, name: impl Into<String>, about: impl Into<String>) -> Self {
        Self {
            did,
            waits: false,
            everywhere: false,
            name: name.into(),
            about: about.into(),
        }
    }

    /// The same, when it `waits` for the owner's approval.
    #[must_use]
    pub fn waiting(mut self, waits: bool) -> Self {
        self.waits = waits;
        self
    }

    /// The same, of a memory for `everywhere` or only for one project.
    #[must_use]
    pub fn everywhere(mut self, everywhere: bool) -> Self {
        self.everywhere = everywhere;
        self
    }

    /// The whole of it in one line, such as `Saved 1 memory: Staging is on port 8443`.
    #[must_use]
    pub fn sentence(&self) -> String {
        let mut counts = MemoryCounts::default();
        counts.add(self);
        let said = capital(counts.parts().pop().unwrap_or_default());
        let everywhere = match self.everywhere && self.did != MemoryDid::Loaded {
            true => " for every project",
            false => "",
        };
        format!("{said}{everywhere}: {}", self.about)
    }
}

/// What `touches` is in the log: an annotation of the result of the call that did it.
#[must_use]
pub fn memory_annotation(touches: &[MemoryTouch]) -> OutputAnnotation {
    OutputAnnotation::new(KIND, serde_json::json!(touches))
}

/// What the call with these annotations did to memories.
#[must_use]
pub fn memory_touches(annotations: &[OutputAnnotation]) -> Vec<MemoryTouch> {
    annotations
        .iter()
        .filter(|annotation| annotation.plugin == PLUGIN && annotation.kind == KIND)
        .filter_map(|annotation| Vec::deserialize(&annotation.data).ok())
        .flatten()
        .collect()
}

/// What a call of `command` that did `touches` has to say, when that is all it did.
///
/// One that did other work besides is told of by its own words, which would be lost here.
#[must_use]
pub fn memory_sentence(command: &str, touches: &[MemoryTouch]) -> Option<String> {
    if !is_memory_alone(command) {
        return None;
    }
    match touches {
        [] => None,
        [touch] => Some(touch.sentence()),
        _ => Some(capital(MemoryCounts::of(touches).parts().join(", "))),
    }
}

/// Whether `command` is one `memory` command, with or without a here-document.
///
/// It only decides how a line of the transcript reads, so a line it can't be sure of counts
/// as more than that.
#[must_use]
pub fn is_memory_alone(command: &str) -> bool {
    let command = command.trim();
    let (line, rest) = command.split_once('\n').unwrap_or((command, ""));
    if !line.starts_with("memory ") {
        return false;
    }
    let mut quote = None;
    let mut document = None;
    for (at, c) in line.char_indices() {
        match (quote, c) {
            (None, '\'' | '"') => quote = Some(c),
            (Some(open), _) if open == c => quote = None,
            (Some('"') | None, '`' | '$') | (None, ';' | '|' | '&' | '>') => return false,
            (None, '<') if document.is_none() => {
                let Some(word) = line[at..].strip_prefix("<<") else {
                    return false;
                };
                document = Some(word.trim().trim_matches(['\'', '"', '-']));
            }
            _ => {}
        }
    }
    let ends = |word: &str| {
        let mut lines = rest.lines().map(str::trim);
        lines.any(|line| line == word) && lines.next().is_none()
    };
    match document {
        Some(word) => ends(word),
        None => rest.is_empty() && quote.is_none(),
    }
}

fn capital(mut said: String) -> String {
    said.get_mut(..1).map(str::make_ascii_uppercase);
    said
}

/// How many memories were loaded, saved, changed, and removed. What is left out is 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
#[non_exhaustive]
pub struct MemoryCounts {
    #[serde(skip_serializing_if = "is_none")]
    pub loaded: u64,
    #[serde(skip_serializing_if = "is_none")]
    pub saved: u64,
    #[serde(skip_serializing_if = "is_none")]
    pub changed: u64,
    #[serde(skip_serializing_if = "is_none")]
    pub removed: u64,
    /// Those that wait for the owner to approve that they are saved.
    #[serde(skip_serializing_if = "is_none")]
    pub asked_to_save: u64,
    #[serde(skip_serializing_if = "is_none")]
    pub asked_to_change: u64,
    #[serde(skip_serializing_if = "is_none")]
    pub asked_to_remove: u64,
}

fn is_none(count: &u64) -> bool {
    *count == 0
}

impl MemoryCounts {
    /// What `touches` come to.
    #[must_use]
    pub fn of(touches: &[MemoryTouch]) -> Self {
        let mut counts = Self::default();
        touches.iter().for_each(|touch| counts.add(touch));
        counts
    }

    pub fn add(&mut self, touch: &MemoryTouch) {
        *match (touch.did, touch.waits) {
            (MemoryDid::Loaded, _) => &mut self.loaded,
            (MemoryDid::Saved, false) => &mut self.saved,
            (MemoryDid::Changed, false) => &mut self.changed,
            (MemoryDid::Removed, false) => &mut self.removed,
            (MemoryDid::Saved, true) => &mut self.asked_to_save,
            (MemoryDid::Changed, true) => &mut self.asked_to_change,
            (MemoryDid::Removed, true) => &mut self.asked_to_remove,
        } += 1;
    }

    #[must_use]
    pub fn total(&self) -> u64 {
        self.each().iter().map(|(_, count)| count).sum()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn each(&self) -> [(&'static str, u64); 7] {
        [
            ("loaded", self.loaded),
            ("saved", self.saved),
            ("changed", self.changed),
            ("removed", self.removed),
            ("asked to save", self.asked_to_save),
            ("asked to change", self.asked_to_change),
            ("asked to remove", self.asked_to_remove),
        ]
    }

    /// What there is to say of them, as parts of a sentence: `loaded 2 memories`.
    #[must_use]
    pub fn parts(&self) -> Vec<String> {
        let some = self.each().into_iter().filter(|(_, count)| *count > 0);
        some.map(|(did, count)| match count {
            1 => format!("{did} 1 memory"),
            _ => format!("{did} {count} memories"),
        })
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved() -> MemoryTouch {
        MemoryTouch::new(MemoryDid::Saved, "staging-port", "Staging is on port 8443")
    }

    #[test]
    fn a_lone_memory_says_what_it_holds() {
        let said = |touch: MemoryTouch| touch.sentence();
        assert_eq!(said(saved()), "Saved 1 memory: Staging is on port 8443");
        assert_eq!(
            said(saved().everywhere(true)),
            "Saved 1 memory for every project: Staging is on port 8443"
        );
        assert_eq!(
            said(saved().waiting(true)),
            "Asked to save 1 memory: Staging is on port 8443"
        );
        let loaded = MemoryTouch::new(MemoryDid::Loaded, "a", "A fact").everywhere(true);
        assert_eq!(said(loaded), "Loaded 1 memory: A fact");
    }

    #[test]
    fn counts_name_only_what_there_is() {
        let other = |did| MemoryTouch::new(did, "a", "A fact");
        let counts = MemoryCounts::of(&[
            saved(),
            other(MemoryDid::Loaded),
            other(MemoryDid::Loaded),
            other(MemoryDid::Removed).waiting(true),
        ]);
        assert_eq!(
            counts.parts(),
            [
                "loaded 2 memories",
                "saved 1 memory",
                "asked to remove 1 memory"
            ]
        );
        assert_eq!(counts.total(), 4);
        assert!(MemoryCounts::default().is_empty());
    }

    #[test]
    fn a_call_that_did_more_is_told_of_by_its_own_words() {
        for alone in [
            "memory show a",
            "memory save a 'x; y && $z' --everywhere",
            "memory save a \"it's\" <<'END'\nwhy; not\nEND\n",
            "memory save a x <<END\n\nEND",
        ] {
            assert!(is_memory_alone(alone), "{alone}");
        }
        for more in [
            "cargo test",
            "cargo test && memory show a",
            "memory show a; ls",
            "memory show a | wc -l",
            "memory show a\nls",
            "memory show \"$(ls)\"",
            "memory show `ls`",
            "memory save a x < notes",
            "memory show a > notes",
            "memory save a 'x",
            "memory save a x <<END\nwhy\nEND\nls",
            "memory save a x <<END\nwhy",
        ] {
            assert!(!is_memory_alone(more), "{more}");
            assert_eq!(memory_sentence(more, &[saved()]), None);
        }
        let said = |touches: &[MemoryTouch]| memory_sentence("memory show a b", touches);
        assert_eq!(said(&[]), None);
        assert_eq!(said(&[saved()]), Some(saved().sentence()));
        let loaded = MemoryTouch::new(MemoryDid::Loaded, "a", "A fact");
        assert_eq!(
            said(&[loaded.clone(), loaded.clone()]).as_deref(),
            Some("Loaded 2 memories")
        );
        assert_eq!(
            said(&[loaded, saved()]).as_deref(),
            Some("Loaded 1 memory, saved 1 memory")
        );
    }

    #[test]
    fn the_log_gives_back_what_a_call_did() {
        let touches = [saved().everywhere(true), saved().waiting(true)];
        let mut annotation = memory_annotation(&touches);
        assert!(memory_touches(std::slice::from_ref(&annotation)).is_empty());
        annotation.plugin = "memory".to_owned();
        assert_eq!(memory_touches(&[annotation]), touches);
    }
}
