use super::*;
use crate::testing::{Fake, Said};

fn prompt_report() -> PromptReport {
    let mut report = PromptReport::default();
    report.text = "You are servo.\n\nCommands:\n- bash".to_owned();
    report.contributions = vec![
        PromptSize::new("core.base", 376, 94),
        PromptSize::new("skills.index", 1_200, 300),
    ];
    report.sections = vec![
        PromptSection::new("core.base", 0, 14),
        PromptSection::new("core.index", 16, 32),
    ];
    report.tools = vec![PromptSize::new("bash", 600, 150)];
    report.total_tokens = 394;
    report.base_tokens = 94;
    report.base_budget_tokens = 100;
    report.system_prompt_warn_limit = 4_000;
    report
}

/// What the page says about the prompt, above the first line across it.
fn about(report: &PromptReport) -> String {
    match prompt_page(report).first() {
        Some(PagePart::Note { text }) => text.clone(),
        other => panic!("the page opens on words about the prompt: {other:?}"),
    }
}

fn part(marker: &str, text: &str) -> PagePart {
    PagePart::Text {
        text: text.to_owned(),
        marker: Some(marker.to_owned()),
    }
}

/// The page opens on the size and where it comes from, and the prompt itself
/// follows between two lines, each contribution's block named.
#[test]
fn the_prompt_page_says_what_it_costs_before_it_says_what_it_is() {
    let page = prompt_page(&prompt_report());
    assert_eq!(
        page[1..],
        [
            PagePart::Rule,
            part("[core.base]", "You are servo.\n"),
            part("[core.index]", "Commands:\n- bash"),
            PagePart::Rule,
        ]
    );
    assert_eq!(
        about(&prompt_report()),
        "Prompt  ~394 tokens · base ~94 of 100 · warning limit 4000\n\
         \n\
         Contributions\n\
         \x20 core.base         376 B       ~94 tok\n\
         \x20 skills.index     1200 B      ~300 tok\n\
         \n\
         Tools\n\
         \x20 bash              600 B      ~150 tok\n\
         \n\
         The prompt, exactly as the model reads it"
    );
}

/// A report with no sections, or with ones that do not each begin a line of it,
/// shows the prompt whole and names nothing.
#[test]
fn a_prompt_with_no_sections_to_trust_is_shown_unnamed() {
    let unnamed = [
        PagePart::Rule,
        PagePart::Text {
            text: prompt_report().text,
            marker: None,
        },
        PagePart::Rule,
    ];
    let cases = [
        Vec::new(),
        vec![PromptSection::new("core.base", 3, 5)],
        vec![
            PromptSection::new("core.index", 16, 32),
            PromptSection::new("core.base", 0, 14),
        ],
        vec![PromptSection::new("core.base", 999, 1_000)],
    ];
    for sections in cases {
        let mut report = prompt_report();
        report.sections = sections.clone();
        assert_eq!(prompt_page(&report)[1..], unnamed, "{sections:?}");
    }
}

/// A prompt over its limit says so under the size, as startup does, and a
/// session with no tools says that rather than listing nothing.
#[test]
fn the_prompt_page_carries_the_warning_and_says_when_there_are_no_tools() {
    let mut report = prompt_report();
    report.warning = Some("system prompt is about 394 tokens, over the limit".to_owned());
    report.warning_hint = Some(
        "lower budgets.system_prompt_warn_limit or reduce the size of the prompt contributors, then restart servo"
            .to_owned(),
    );
    report.tools.clear();
    let page = about(&report);
    assert!(
        page.contains(
            "warning limit 4000\nWarning: system prompt is about 394 tokens, over the limit\nHint: lower budgets.system_prompt_warn_limit or reduce the size of the prompt contributors, then restart servo\n\nContributions"
        ),
        "{page}"
    );
    assert!(
        page.contains("Tools\n  None: this session sends the prompt alone\n"),
        "{page}"
    );
}

/// An id longer than the column widens it for every row of both tables, so the
/// numbers stay in their columns.
#[test]
fn a_long_contribution_id_widens_the_column_for_every_row() {
    let mut report = prompt_report();
    report.contributions = vec![
        PromptSize::new("plugin.a-very-long-contribution-id", 8, 2),
        PromptSize::new("core.base", 376, 94),
    ];
    let page = about(&report);
    let columns: Vec<usize> = page
        .lines()
        .filter(|line| line.ends_with(" tok"))
        .map(|line| line.find(" B ").expect("a size column"))
        .collect();
    assert_eq!(columns.len(), 3, "{page}");
    assert!(columns.windows(2).all(|pair| pair[0] == pair[1]), "{page}");
}

/// `/system-prompt` opens the session's prompt as a page and prints nothing to
/// the conversation.
#[tokio::test]
async fn system_prompt_opens_the_sessions_prompt_as_a_page() {
    let said = Said::new();
    let session = Fake::prompting(prompt_report());
    SystemPrompt
        .run("", &said, session)
        .await
        .expect("the prompt is shown");
    let pages = said.pages();
    assert_eq!(pages.len(), 1);
    assert_eq!(
        pages[0],
        Page::parts("System prompt", prompt_page(&prompt_report()))
    );
    assert!(said.said().is_empty(), "the conversation is left alone");
}

/// A session that cannot say its prompt is a command that fails with the
/// session's reason, and shows no page.
#[tokio::test]
async fn system_prompt_fails_with_the_sessions_reason_when_it_has_none() {
    let said = Said::new();
    let error = SystemPrompt
        .run("", &said, Fake::ready())
        .await
        .expect_err("the session has no prompt to show");
    assert!(error.to_string().contains("system prompt"), "{error}");
    assert!(said.pages().is_empty());
}

/// A surface with nowhere to show a page refuses, and the person is told so
/// rather than shown nothing.
#[tokio::test]
async fn system_prompt_fails_on_a_surface_that_cannot_show_a_page() {
    let said = Said::new().without_pages();
    let error = SystemPrompt
        .run("", &said, Fake::prompting(prompt_report()))
        .await
        .expect_err("the surface has no page");
    assert!(error.to_string().contains("cannot show a page"), "{error}");
}
