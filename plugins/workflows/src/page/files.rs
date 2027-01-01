//! The files that a workflow is made of, as they are written.

use std::path::Path;
use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::workflow_title;
use servo_agent_plugin_sdk::{
    Browser, BrowserCell, BrowserRow, BrowserRowKind, BrowserSource, BrowserView, Page, PagePart,
    Role, Sheet,
};

use super::Redact;
use crate::folder::Shown;

#[derive(Clone)]
pub(super) struct Files {
    /// What the workflow is called on the screen.
    name: String,
    rows: Vec<BrowserRow>,
    /// The file of each row, unless it is a heading.
    shown: Vec<Option<Shown>>,
    /// The line of `WORKFLOW.md` that the person comes from.
    line: Option<usize>,
}

impl Files {
    /// The files in the folder of the workflow `name`, those from elsewhere, and how many more
    /// there are.
    pub(super) fn new(
        name: &str,
        (own, others, left_out): (Vec<Shown>, Vec<Shown>, usize),
        line: Option<usize>,
        redact: Arc<Redact>,
    ) -> Self {
        let mut files = Self {
            name: workflow_title(name),
            rows: Vec::new(),
            shown: Vec::new(),
            line,
        };
        let clean = |mut shown: Shown| {
            shown.name = redact(&shown.name);
            shown.text = shown.text.map(|text| redact(&text));
            shown
        };
        let has_heads = !others.is_empty();
        for (title, group) in [("In the workflow", own), ("From elsewhere", others)] {
            if group.is_empty() {
                continue;
            }
            let label = has_heads.then(|| files.label(title));
            for shown in group {
                files.add(clean(shown), label);
            }
        }
        if left_out > 0 {
            files.label(&format!("{left_out} more files are not shown"));
        }
        files
    }

    fn label(&mut self, title: &str) -> usize {
        let row = BrowserRow::new(title, BrowserCell::default(), vec![0]);
        self.rows.push(row.with_kind(BrowserRowKind::Label));
        self.shown.push(None);
        self.rows.len() - 1
    }

    fn add(&mut self, shown: Shown, under: Option<usize>) {
        let count = shown.text.as_ref().map(|text| text.lines().count());
        let says = match count {
            Ok(1) => "1 line".to_owned(),
            Ok(count) => format!("{count} lines"),
            Err(_) => String::new(),
        };
        let row = BrowserRow::new(&shown.name, BrowserCell::new("·", Role::Faint), vec![0])
            .with_id(shown.name.clone())
            .with_under(under)
            .with_cells(vec![BrowserCell::new(says, Role::Dim)]);
        self.rows.push(row);
        self.shown.push(Some(shown));
    }

    pub(super) fn page(self) -> Page {
        // The heading is no place to be.
        let start = self.shown.iter().position(Option::is_some).unwrap_or(0);
        let is_one = self.shown.iter().flatten().count() == 1;
        let columns = vec![servo_agent_plugin_sdk::BrowserColumn::new("Lines")];
        let browser = Browser::new(
            vec![BrowserView::new("", vec![0])],
            columns,
            self.rows.clone(),
        )
        .with_start(start)
        .with_open(is_one)
        .with_workflow(Some(self.name.clone()));
        Page::browser(format!("{} workflow", self.name), browser, self)
    }
}

/// The language that a file is colored as.
fn language(name: &str) -> Option<String> {
    let ending = Path::new(name).extension()?.to_str()?;
    Some(ending.to_ascii_lowercase())
}

impl BrowserSource for Files {
    fn read(&self, row: usize, _: Sheet) -> Vec<PagePart> {
        let Some(Some(shown)) = self.shown.get(row) else {
            return Vec::new();
        };
        let is_first = self.shown.iter().position(Option::is_some) == Some(row);
        vec![match &shown.text {
            Ok(text) if text.is_empty() => PagePart::note("It is empty."),
            Ok(text) => PagePart::Source {
                text: text.clone(),
                language: language(&shown.name),
                line: self.line.filter(|_| is_first),
            },
            Err(why) => PagePart::note(why),
        }]
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let has = |said: &str| said.to_lowercase().contains(&text);
        let says = |shown: &Shown| has(&shown.name) || shown.text.as_deref().is_ok_and(has);
        let rows = self.shown.iter().enumerate();
        rows.filter(|(_, shown)| shown.as_ref().is_some_and(says))
            .map(|(row, _)| row)
            .collect()
    }
}
