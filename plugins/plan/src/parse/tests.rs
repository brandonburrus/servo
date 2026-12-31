use super::*;

fn plan(tasks: &str) -> String {
    format!("---\ntitle: A title\ntasks:\n{tasks}---\n\nThe text.\n")
}

fn task(words: &str, below: Vec<Listed>) -> Listed {
    Listed::Task {
        words: words.to_owned(),
        below,
    }
}

fn leaf(words: &str) -> Listed {
    task(words, Vec::new())
}

fn items(tasks: &str) -> Vec<Listed> {
    read(&plan(tasks)).unwrap().items
}

fn refused(tasks: &str) -> String {
    read(&plan(tasks)).unwrap_err()
}

#[test]
fn a_plan_has_a_title_nested_tasks_and_a_text() {
    let file = "---
title: Keep sessions in SQLite: the whole of it
tasks:
  - Add the store:
      - any order:
          - Write the schema in `src/store/schema.sql`
          - Create 2,000 sample sessions
      - Add a migration that can run twice
  - Read from SQLite
---

# Why

It is slow.
";
    let draft = read(file).unwrap();
    assert_eq!(draft.title, "Keep sessions in SQLite: the whole of it");
    assert_eq!(draft.text, "# Why\n\nIt is slow.");
    assert_eq!(
        draft.items,
        [
            task(
                "Add the store",
                vec![
                    Listed::AnyOrder(vec![
                        leaf("Write the schema in `src/store/schema.sql`"),
                        leaf("Create 2,000 sample sessions"),
                    ]),
                    leaf("Add a migration that can run twice"),
                ]
            ),
            leaf("Read from SQLite"),
        ]
    );
    let windows = file.replace('\n', "\r\n");
    assert_eq!(read(&windows).unwrap(), draft);
}

#[test]
fn a_task_is_kept_as_it_is_written() {
    let words = [
        "`cargo test` passes",
        "**Both** stores",
        "Fix issue #12 # and this",
        "\"Yes\"",
        "Yes",
        "Say why: it matters:",
        "- a dash",
    ];
    let lines: String = words.iter().map(|words| format!("- {words}\n")).collect();
    assert_eq!(items(&lines), words.map(leaf));
}

#[test]
fn a_group_is_no_level_and_one_with_one_task_is_none() {
    assert_eq!(items("- any order:\n  - One\n"), [leaf("One")]);
    assert_eq!(
        items("- any order:\n  - One\n  - any order:\n    - Two\n    - Three\n"),
        [Listed::AnyOrder(vec![
            leaf("One"),
            leaf("Two"),
            leaf("Three")
        ])]
    );
    let deep = "- One\n  - any order:\n    - Two\n      - any order:\n        - Three\n        - Four\n    - Five\n";
    assert_eq!(items(deep).len(), 1);
}

#[test]
fn what_is_no_plan_says_what_to_change() {
    for (file, says) in [
        ("# A plan\n", "no front matter"),
        ("---\ntitle: x\ntasks:\n- a\n", "no end"),
        ("---\ntasks:\n- a\n---\n", "no `title:`"),
        ("---\ntitle:\ntasks:\n- a\n---\n", "no `title:`"),
        ("---\ntitle: x\n---\n", "no tasks"),
        ("---\ntitle: x\nauthor: me\n---\n", "line 3 is neither"),
        ("---\ntitle: x\ntitle: y\n---\n", "a second title"),
    ] {
        let error = read(file).unwrap_err();
        assert!(error.contains(says), "{file}: {error}");
    }
    for (tasks, says) in [
        ("", "no tasks"),
        ("  - One\n    more of it\n", "line 5 is no task"),
        ("    - One\n  - Two\n", "line 5 is indented as no task"),
        ("  - One\n\t- Two\n", "line 5 is indented with a tab"),
        ("- any order:\n- Two\n", "has no tasks below it"),
        ("- 1\n - 2\n  - 3\n   - 4\n", "line 7 is below 3 levels"),
    ] {
        let error = refused(tasks);
        assert!(error.contains(says), "{tasks}: {error}");
    }
    let long = "x".repeat(LONGEST + 1);
    assert!(refused(&format!("- {long}\n")).contains("longer than 200"));
    assert!(refused(&"- a\n".repeat(MOST + 1)).contains("has 101 tasks"));
    assert_eq!(items(&"- a\n".repeat(MOST)).len(), MOST);
}
