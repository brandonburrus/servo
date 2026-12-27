use super::*;

const TEXT: &str = "You are servo.\n\nCommands:\n- bash";

#[test]
fn a_prompt_is_cut_before_each_section() {
    let sections = [
        PromptSection::new("core.base", 0, 14),
        PromptSection::new("core.index", 16, 32),
    ];
    assert_eq!(
        pieces(TEXT, &sections),
        [
            (Some("core.base"), "You are servo.\n"),
            (Some("core.index"), "Commands:\n- bash"),
        ]
    );
}

/// No sections, or ones that do not each begin a line of the text in order, name nothing.
#[test]
fn a_prompt_with_no_sections_to_trust_is_one_unnamed_piece() {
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
        assert_eq!(pieces(TEXT, &sections), [(None, TEXT)], "{sections:?}");
    }
}
