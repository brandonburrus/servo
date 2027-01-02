//! The cursor in the conversation, and clicks: what they open, find, and leave alone.

use super::*;

impl Surface {
    /// Press and let go of the left button on the last row that has `words`.
    pub(super) fn click(&mut self, words: &str) {
        let text = self.screen.text();
        let (row, line) = text
            .lines()
            .enumerate()
            .filter(|(_, line)| line.contains(words))
            .last()
            .unwrap_or_else(|| panic!("no row has `{words}`:\n{text}"));
        let before = line.find(words).expect("the row has them");
        let column = line[..before].chars().count() + 1;
        let row = row + 1;
        self.type_at(&format!(
            "\u{1b}[<0;{column};{row}M\u{1b}[<0;{column};{row}m"
        ));
    }
}

/// A folded line opens with keys and with a click, a search finds what is inside it, and
/// `Esc` brings the draft back.
#[test]
fn folded_work_is_browsed_searched_and_clicked() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    // Outside a git checkout the warning about checkpoints would come between the commands.
    let project = tempfile::TempDir::new().expect("a project directory");
    git_in(
        project.path(),
        &["init", "--quiet", "--initial-branch=main"],
    );
    let mock = Mock::start(vec![
        running("echo first; echo needle"),
        running("echo second"),
        saying("Both are done."),
    ]);
    let mut surface = Surface::start_in(project.path(), scratch.path(), &[], &mock);
    surface.trust_the_project();
    surface.wait_until_ready();
    turn(&mut surface, "run them", "Both are done.");
    surface.wait_for("Ran 2 commands");
    surface.type_at("a draft");
    surface.wait_for("a draft");

    // From the reply up to the folded line, and into it.
    surface.type_at("\u{f}");
    surface.wait_for("Esc Back");
    surface.type_at("\u{1b}[A");
    surface.wait_for("Enter Open");
    surface.type_at("\r");
    surface.wait_for("echo second");
    surface.type_at("\r");
    surface.wait_until_gone("echo second");

    surface.type_at("/needle");
    surface.wait_for("1 of 1");
    surface.wait_for("echo first; echo needle");
    surface.type_at("\r");
    surface.wait_for("Esc End search");
    surface.type_at("\u{1b}");
    surface.wait_for("Esc Back");
    surface.type_at("\u{1b}");
    surface.wait_until_gone("Esc Back");
    surface.wait_for("a draft");

    // What the search opened is open still. A click closes it, and the next opens it.
    surface.click("Ran 2 commands");
    surface.wait_until_gone("echo second");
    surface.click("Ran 2 commands");
    surface.wait_for("echo second");
    surface.click("Ctrl+O Browse");
    surface.wait_for("Esc Back");

    surface.type_at("\u{1b}");
    surface.wait_until_gone("Esc Back");
    surface.type_at("\u{3}\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}
