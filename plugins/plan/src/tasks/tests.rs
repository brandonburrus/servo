use super::*;

fn listed(tasks: &[&str]) -> Vec<Listed> {
    let lines: Vec<String> = tasks.iter().map(|task| format!("  {task}\n")).collect();
    let file = format!("---\ntitle: x\ntasks:\n{}---\n", lines.concat());
    parse::read(&file).expect("a list").items
}

fn tasks() -> Tasks {
    Tasks::new(&listed(&[
        "- Add the store:",
        "    - any order:",
        "        - Write the schema",
        "        - Create samples",
        "    - Add a migration",
        "- Read from it",
    ]))
}

fn mark(tasks: &mut Tasks, number: &str, state: TaskState, why: Option<&str>) -> Vec<Task> {
    tasks
        .mark(&[number.to_owned()], state, why)
        .expect("a mark")
}

#[test]
fn a_list_is_numbered_by_level() {
    let tasks = tasks();
    assert_eq!(
        tasks.list(),
        "1. Add the store\n   In any order:\n      1.1 Write the schema\n      1.2 Create \
         samples\n   1.3 Add a migration\n2. Read from it"
    );
    assert_eq!(
        listed(&["- a"]),
        parse::read("---\ntitle: x\ntasks:\n  - a\n---")
            .unwrap()
            .items
    );
    // What it prints as its source is the same list again.
    let source = format!("---\ntitle: x\n{}---\n", tasks.source());
    assert_eq!(Tasks::new(&parse::read(&source).unwrap().items), tasks);
}

#[test]
fn one_with_tasks_below_it_stands_as_they_do() {
    let mut tasks = tasks();
    mark(&mut tasks, "1.1", TaskState::Done, None);
    assert_eq!(
        tasks.counts(),
        Counts {
            total: 4,
            done: 1,
            ..Counts::default()
        }
    );
    assert_eq!(tasks.next().unwrap(), "1.2 Create samples");
    mark(&mut tasks, "1.2", TaskState::Failed, Some("no"));
    let whole = mark(&mut tasks, "1", TaskState::Dropped, Some("why"));
    assert_eq!(whole[0].state(), TaskState::Failed);
    assert_eq!(
        tasks.counts(),
        Counts {
            total: 3,
            done: 1,
            failed: 1,
            waiting: 0
        }
    );
    mark(&mut tasks, "1", TaskState::Done, None);
    assert!(
        tasks.list().starts_with("1. Add the store (done)\n2. "),
        "{}",
        tasks.list()
    );
    mark(&mut tasks, "1", TaskState::Open, None);
    assert_eq!(tasks.counts().total, 4);
}

#[test]
fn an_unknown_number_marks_nothing() {
    let mut tasks = tasks();
    let both = ["2".to_owned(), "2.1".to_owned()];
    let problem = tasks.mark(&both, TaskState::Done, None).unwrap_err();
    assert!(
        problem.starts_with("there is no task 2.1. The tasks are:\n1. "),
        "{problem}"
    );
    assert_eq!(tasks.counts().done, 0);
}

#[test]
fn a_new_task_gets_a_number_that_none_had() {
    let mut tasks = tasks();
    let number = |tasks: &mut Tasks, place| tasks.add("New", &place).unwrap().number;
    assert_eq!(number(&mut tasks, Place::End), "3");
    assert_eq!(number(&mut tasks, Place::Before("1.2".to_owned())), "1.4");
    mark(&mut tasks, "2", TaskState::Done, None);
    assert_eq!(number(&mut tasks, Place::Under("2.".to_owned())), "2.1");
    assert_eq!(tasks.counts().done, 0, "it goes by what is below it");
    assert_eq!(number(&mut tasks, Place::Under("2.1".to_owned())), "2.1.1");
    assert!(tasks.add("New", &Place::Under("2.1.1".to_owned())).is_err());
    assert!(tasks.add("New", &Place::Under("9".to_owned())).is_err());
    assert!(
        tasks
            .list()
            .contains("1.1 Write the schema\n      1.4 New\n      1.2 Create")
    );
}

#[test]
fn a_changed_plan_keeps_what_is_finished_and_drops_the_rest() {
    let mut tasks = tasks();
    mark(&mut tasks, "1.1", TaskState::Done, None);
    let changed = tasks.changed(&listed(&[
        "- Add the store:",
        "    - Create samples",
        "    - Convert the times",
        "- Test it",
    ]));
    assert_eq!(changed.changes(), (2, 2));
    assert_eq!(
        changed.clone().settled().list(),
        "1. Add the store\n   1.1 Write the schema (done)\n   1.2 Create samples\n   1.3 Add a \
         migration (dropped: replaced by the changed plan)\n   1.4 Convert the times\n2. Read \
         from it (dropped: replaced by the changed plan)\n3. Test it"
    );
    assert_eq!(changed.settled().changes(), (0, 0));
    assert_eq!(
        tasks.changed(&listed(&["- Read from it"])).counts().total,
        2
    );
}

#[test]
fn giving_up_leaves_what_is_done() {
    let mut tasks = tasks();
    mark(&mut tasks, "1", TaskState::Done, None);
    tasks.give_up("replaced by plan 2");
    assert!(tasks.counts().is_over() && tasks.counts().total == 3);
    assert!(
        tasks
            .list()
            .ends_with("2. Read from it (dropped: replaced by plan 2)")
    );
}
