use super::*;

fn read(line: &str) -> std::result::Result<Request, String> {
    let words: Vec<String> = line.split(' ').map(str::to_owned).collect();
    parse(&words)
}

#[test]
fn each_form_is_read() {
    assert_eq!(
        read("start it is large").unwrap(),
        Request::Start("it is large".to_owned())
    );
    assert_eq!(read("propose").unwrap(), Request::Propose(String::new()));
    let Request::Mark {
        numbers,
        state,
        why,
    } = read("done 1 1.2.").unwrap()
    else {
        panic!("a mark");
    };
    assert_eq!((numbers.len(), state, why), (2, TaskState::Done, None));
    let Request::Mark { state, why, .. } = read("fail 1.2 it broke").unwrap() else {
        panic!("a mark");
    };
    assert_eq!(
        (state, why.as_deref()),
        (TaskState::Failed, Some("it broke"))
    );
    let add = read("add --under 2 Try it").unwrap();
    let place = Place::Under("2".to_owned());
    assert_eq!(
        add,
        Request::Add {
            words: "Try it".to_owned(),
            place
        }
    );
    assert_eq!(
        read("show --source").unwrap(),
        Request::Show { source: true }
    );
}

#[test]
fn what_is_missing_is_named() {
    for (line, expected) in [
        ("start", "start needs to say why"),
        ("cancel", "cancel needs to say why"),
        ("done", "done needs the numbers"),
        ("done one", "one is no number"),
        ("fail 1", "fail needs to say why"),
        ("fail it broke", "it is no number"),
        ("add", "add needs the task"),
        ("add --after 1 x", "add has no --after"),
        ("show all", "show takes only --source"),
        ("approve", "there is no approve"),
    ] {
        let problem = read(line).unwrap_err();
        assert!(problem.contains(expected), "{line}: {problem}");
    }
}

#[test]
fn the_model_is_not_told_of_it_when_it_may_not_start_one() {
    let hub = Arc::new(Hub::default());
    let command = PlanCommand(Arc::clone(&hub));
    assert!(!command.spec().unlisted);
    hub.set_up(ModelStarts::Never, Default::default());
    assert!(command.spec().unlisted);
}
