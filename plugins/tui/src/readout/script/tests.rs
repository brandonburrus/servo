use servo_agent_plugin_sdk::{Presentation, Rows};

use super::*;
use crate::app::Block;
use crate::history::History;

fn words(said: &[Word]) -> Vec<(&str, Role, bool)> {
    said.iter()
        .map(|word| (word.text.as_str(), word.role, word.bold))
        .collect()
}

#[test]
fn a_program_colors_its_words_and_does_nothing_else_to_the_terminal() {
    let line = "plain \u{1b}[1;32mgood\u{1b}[0m \u{1b}[38;5;1mbad\u{1b}[39m\u{1b}[2J\u{1b}[H\
                \u{1b}]0;title\u{7}\tend\u{8}";
    assert_eq!(
        words(&read(line, WHOLE)),
        [
            ("plain ", Role::Dim, false),
            ("good", Role::User, true),
            (" ", Role::Dim, false),
            ("bad", Role::Alert, false),
            (" end", Role::Dim, false),
        ]
    );
    // A color of 24 bits is none of the theme's, and its numbers are not codes.
    let exact = "\u{1b}[38;2;31;32;33mwords";
    assert_eq!(words(&read(exact, WHOLE)), [("words", Role::Dim, false)]);
    assert_eq!(words(&read("abcdef", 4)), [("abcd", Role::Dim, false)]);
    assert!(read("  \t ", WHOLE).is_empty());
}

fn surface(script: RowScript) -> App {
    let mut app = App::new("a/model".to_owned(), History::at(None));
    let presentation =
        Presentation::default().with_rows(Rows::default().with_statusline(Row::Script(script)));
    app.present(&presentation);
    app.line_width = 100;
    app
}

/// What the program printed last.
fn shown(app: &App) -> Option<String> {
    let said = app.printed.line(Place::whole(Which::Status))?;
    Some(said.iter().map(|word| word.text.as_str()).collect())
}

fn warnings(app: &App) -> Vec<String> {
    app.blocks
        .iter()
        .filter_map(|block| match block {
            Block::Warning { message, hint } => Some(format!("{message} | {hint}")),
            _ => None,
        })
        .collect()
}

#[cfg(unix)]
fn shell(line: &str) -> RowScript {
    RowScript::new("/bin/sh").with_args(vec!["-c".to_owned(), line.to_owned()])
}

#[cfg(unix)]
async fn runs(scripts: &mut Scripts, app: &mut App) -> bool {
    scripts.follow(app);
    let ended = tokio::time::timeout(Duration::from_secs(20), scripts.next());
    let ended = ended.await.expect("the program ends");
    scripts.heard(app, ended)
}

#[cfg(unix)]
#[tokio::test]
async fn a_program_reads_the_session_from_its_environment() {
    let line = "echo \"$SERVO_LINE_ROW $SERVO_LINE_COLUMNS $SERVO_LINE_MODEL_ID\"; echo more";
    let mut app = surface(shell(line));
    let mut scripts = Scripts::default();
    assert_eq!(shown(&app), None);
    assert!(runs(&mut scripts, &mut app).await);
    assert_eq!(shown(&app).as_deref(), Some("statusline 100 a/model"));
}

/// It runs again for something new, and no more often than config lets it.
#[cfg(unix)]
#[tokio::test]
async fn a_program_runs_again_when_what_it_reads_changed() {
    let mut app = surface(shell("echo $SERVO_LINE_JOBS").with_refresh_s(1));
    let mut scripts = Scripts::default();
    runs(&mut scripts, &mut app).await;
    app.background_jobs = 3;
    scripts.follow(&mut app);
    assert!(scripts.runs.is_empty(), "it ran a moment ago");

    let entry = &mut scripts.entries[0];
    entry.started = entry
        .started
        .and_then(|at| at.checked_sub(Duration::from_secs(2)));
    app.background_jobs = 0;
    scripts.follow(&mut app);
    assert!(scripts.runs.is_empty(), "nothing it reads has changed");
    app.background_jobs = 3;
    assert!(runs(&mut scripts, &mut app).await);
    assert_eq!(shown(&app).as_deref(), Some("3"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_program_that_keeps_failing_is_turned_off_and_says_so_once() {
    let mut app = surface(shell("exit 3"));
    let mut scripts = Scripts::default();
    for failures in 1..=PATIENCE {
        assert!(warnings(&app).is_empty(), "{failures}");
        assert_eq!(runs(&mut scripts, &mut app).await, failures == PATIENCE);
        scripts.entries[0].started = None;
    }
    assert_eq!(
        warnings(&app),
        ["/bin/sh exited with 3 | tui.components.statusline is off until /reload"]
    );
    scripts.follow(&mut app);
    assert!(scripts.runs.is_empty());

    // Config that is read again gives it another chance.
    let again = surface(shell("echo back"));
    app.look = again.look;
    assert!(runs(&mut scripts, &mut app).await);
    assert_eq!(shown(&app).as_deref(), Some("back"));
}

#[tokio::test]
async fn a_program_that_is_not_there_is_not_tried_again() {
    let mut app = surface(RowScript::new("/nonesuch/state"));
    let mut scripts = Scripts::default();
    scripts.follow(&mut app);
    let ended = scripts.next().await;
    assert!(scripts.heard(&mut app, ended));
    let [said] = warnings(&app).try_into().expect("one warning");
    assert!(
        said.starts_with("/nonesuch/state could not be started"),
        "{said}"
    );
}

/// A program that hangs is stopped with everything it started.
#[cfg(unix)]
#[tokio::test]
async fn a_program_that_hangs_is_stopped() {
    let started = std::time::Instant::now();
    let came = run(
        shell("sleep 60 & sleep 60").with_timeout_s(1),
        Vec::new(),
        None,
        WHOLE,
    )
    .await;
    assert_eq!(came, Err(Failure::Run("timed out after 1s".to_owned())));
    assert!(started.elapsed() < Duration::from_secs(20));
}

/// Keys and settings of the person's shell are not the program's to read.
#[cfg(unix)]
#[tokio::test]
async fn a_program_gets_none_of_the_rest_of_the_environment() {
    let came = run(
        shell("env | cut -d= -f1 | tr '\\n' ' '"),
        Vec::new(),
        None,
        WHOLE,
    )
    .await;
    let said = came.expect("it runs");
    let names: String = said.iter().map(|word| word.text.as_str()).collect();
    // What the shell itself sets.
    let own = ["PWD", "SHLVL", "_", "OLDPWD"];
    for name in names.split_whitespace() {
        assert!(FORWARDED.contains(&name) || own.contains(&name), "{name}");
    }
}
