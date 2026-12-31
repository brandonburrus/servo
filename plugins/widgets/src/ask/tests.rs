use super::*;
use crate::testing::{Owner, World, widget};

const WHOLE: &str =
    r#","line":"above_field","reads":["project","messages"],"sites":["status.example.com"]"#;

fn said(lines: &[QuestionLine]) -> String {
    let lines = lines.iter().map(|line| match line {
        QuestionLine::Text { text, .. } | QuestionLine::Note { text } => text.clone(),
        QuestionLine::Field { name, value, warns } => {
            format!("{name}: {value}{}", if *warns { " (!)" } else { "" })
        }
        QuestionLine::Row { row, .. } => crate::rows::plain(row),
        other => format!("{other:?}"),
    });
    lines.collect::<Vec<_>>().join("\n")
}

fn wants<'a>(files: &'a Folder, before: Option<&'a Folder>, is_wished: bool) -> Wants<'a> {
    Wants {
        name: "staging",
        files,
        before,
        place: WidgetPlace::AboveField,
        preview: vec![vec![piece("Staging is up", None)]],
        is_wished,
    }
}

#[tokio::test]
async fn the_question_says_all_that_it_may_do() {
    let world = World::new();
    let files = widget(WHOLE, "");
    world.owner([Owner::Chooses(LOOK), Owner::Chooses(ON_WITHOUT)]);
    let decided = wants(&files, None, true)
        .decide(&mut InSession(&*world.session))
        .await
        .unwrap();
    assert_eq!(
        decided,
        Decision::On {
            without_messages: true
        }
    );
    let questions = world.session.questions.lock().unwrap();
    assert_eq!(questions[0].question, "Turn on staging?");
    assert_eq!(questions[0].choices, [ON, ON_WITHOUT, LOOK, NO]);
    let look = &questions[0].look;
    assert_eq!(
        said(&look.lines),
        "Staging is up\n\n\
         Shows: A line above the message field\n\
         Reads: This project and your messages and the replies\n\
         Reaches: status.example.com (!)\n\
         Runs: sh main.sh, in the sandbox\n\n\
         It reads this project and your messages and the replies and reaches a site, so it \
         could send what it reads there.\n\
         It can't answer permission questions, read keys, or send a message for you."
    );
    // Every file of it is there to read.
    let page = questions[1].page.as_ref().unwrap();
    let titles: Vec<&str> = page.sections.iter().map(|it| it.title.as_str()).collect();
    assert_eq!(titles, ["main.sh", "widget.json"]);
}

#[tokio::test]
async fn one_that_changed_says_what_is_new_and_starts_on_no() {
    let world = World::new();
    let before = widget(r#","line":"top""#, "  :");
    let files = widget(
        r#","line":"top","reads":["turns"],"sites":["api.example.com"]"#,
        "  true",
    );
    world.owner([Owner::Chooses(LOOK_CHANGES), Owner::Chooses(KEEP_OFF)]);
    let wants = wants(&files, Some(&before), false);
    let decided = wants.decide(&mut InSession(&*world.session)).await.unwrap();
    assert_eq!(decided, Decision::No);
    let questions = world.session.questions.lock().unwrap();
    assert_eq!(questions[0].question, "Turn on staging again?");
    assert_eq!(questions[0].choices, [KEEP_OFF, LOOK_CHANGES, ON]);
    assert_eq!(questions[1].choices, [ON, KEEP_OFF]);
    let said = said(&questions[0].look.lines);
    assert!(said.contains("main.sh  +1  -1"), "{said}");
    assert!(
        said.contains("New: it now wants to reach api.example.com"),
        "{said}"
    );
    assert!(
        said.contains("New: it now wants to read when a turn starts and ends"),
        "{said}"
    );
}

#[tokio::test]
async fn silence_is_a_no() {
    let world = World::new();
    let files = widget(r#","line":"top""#, "");
    world.owner([Owner::Declines]);
    let wants = wants(&files, None, true);
    let decided = wants.decide(&mut InSession(&*world.session)).await.unwrap();
    assert_eq!(decided, Decision::No);
    // Nothing private, so there is no second yes.
    let questions = world.session.questions.lock().unwrap();
    assert_eq!(questions[0].choices, [ON, LOOK, NO]);
}

#[test]
fn what_it_shows_is_said_in_words() {
    let shows = |more: &str| shows(&widget(more, "").manifest, WidgetPlace::Bottom);
    let command = r#""command":{"name":"x","about":"X"}"#;
    assert_eq!(shows(&format!(",{command}")), "An answer to its command");
    assert_eq!(
        shows(&format!(
            r#","line":"top","entry":true,"page":"X",{command}"#
        )),
        "A line at the very bottom, an entry beside the model and the effort, and a page"
    );
    assert_eq!(
        whole("a.bin", &[0xff]),
        [QuestionLine::Note {
            text: "1 bytes that are not text".to_owned()
        }]
    );
}
