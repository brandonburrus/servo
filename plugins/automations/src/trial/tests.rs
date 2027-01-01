use servo_agent_plugin_sdk::{Checked, GitHubProblem};

use crate::check::script::{Approved, Scripts};
use crate::desk::tests::{Office, clock, python};
use crate::listing::{Form, plain_table};
use crate::manage::Automations;
use crate::words::uncolored;

const TEXT: &str = "#!/usr/bin/env python3\nprint()\n";
const TWO: &str = "{\"id\":\"a\",\"title\":\"One\"}\n{\"id\":\"b\",\"title\":\"Two\"}\n";

fn owner(printed: Vec<Checked>) -> (Office, Automations) {
    let office = Office::new();
    *office.host.checked.lock().expect("checked") = printed;
    let store = &office.desk.store;
    let path = store.script("prices.py");
    store.write(&path, TEXT.as_bytes()).expect("written");
    let desk = office.desk.clone();
    (office, Automations { desk })
}

fn turn_on(office: &Office) {
    let script = Approved {
        text: TEXT.to_owned(),
        runner: python(),
    };
    let scripts = Scripts::from([("prices.py".to_owned(), script)]);
    office.turn_on_with("check: prices.py", scripts, "28 08:00");
}

async fn test(automations: &Automations, form: Form<'_>) -> super::Trial {
    let now = clock("28 08:02");
    let unseen = automations.unseen("news", &now).await.expect("it is there");
    let trial = automations.test("news", unseen.as_ref(), &now, form).await;
    trial.expect("a trial")
}

const PLAIN: Form<'static> = Form::Text(&uncolored, plain_table);

#[tokio::test]
async fn a_trial_says_what_is_new_and_leaves_it_new() {
    let (one, two) = (TWO.lines().next().expect("a line"), TWO);
    let (office, automations) = owner(vec![
        Checked::Printed(one.to_owned()),
        Checked::Printed(two.to_owned()),
    ]);
    turn_on(&office);
    office.tick("28 08:00").await;
    let before = office.desk.store.memories("news").expect("memories");
    for _ in 0..2 {
        let trial = test(&automations, PLAIN).await;
        assert_eq!(
            trial.text,
            "2 found, 1 new\n\nSTATE  ID  TITLE\nnew    b   Two\nseen   a   One\n"
        );
        assert!(trial.problems.is_empty());
    }
    let said = test(&automations, Form::Json).await.text;
    let said: serde_json::Value = serde_json::from_str(&said).expect("JSON");
    assert_eq!(said["found"][0]["state"], "new");
    assert_eq!(said["found"][0]["id"], "b");
    assert_eq!(
        office.desk.store.memories("news").expect("memories"),
        before
    );
    assert_eq!(office.host.count(), 0);
    let checks = office.host.checks.lock().expect("checks");
    assert!(checks[1..].iter().all(|check| check.trial));
}

#[tokio::test]
async fn one_that_was_never_approved_is_shown_first() {
    let (office, automations) = owner(vec![Checked::Printed(TWO.to_owned())]);
    office.write("check: prices.py", "");
    let now = clock("28 08:02");
    let unseen = automations.unseen("news", &now).await.expect("it is there");
    let page = unseen.expect("a page").text(&uncolored);
    assert!(
        page.contains("Script: prices.py\n  #!/usr/bin/env python3\n"),
        "{page}"
    );
    let trial = test(&automations, PLAIN).await;
    assert!(
        trial.text.starts_with("2 found. The first check"),
        "{}",
        trial.text
    );
    assert!(trial.text.contains("first  a   One"), "{}", trial.text);

    // What runs nothing of its own is not asked about.
    office.write("every: 2h", "");
    let unseen = automations.unseen("news", &now).await.expect("it is there");
    assert!(unseen.is_none());
    let trial = test(&automations, PLAIN).await;
    assert_eq!(
        trial.text,
        "Next: Mon Dec 28 10:02, Mon Dec 28 12:02, Mon Dec 28 14:02\n"
    );
}

#[tokio::test]
async fn a_script_that_fails_says_all_that_it_said() {
    let (office, automations) = owner(vec![Checked::Failed {
        how: "failed with exit code 1".to_owned(),
        said: "Traceback\n  HTTP Error 503".to_owned(),
    }]);
    turn_on(&office);
    let trial = test(&automations, PLAIN).await;
    assert_eq!(
        trial.problems,
        ["prices.py failed with exit code 1 after 0.0 s\n  Traceback\n    HTTP Error 503"]
    );
    assert!(trial.text.is_empty(), "{}", trial.text);
}

#[tokio::test]
async fn a_trial_on_github_lists_what_is_there() {
    let office = Office::new();
    let hub = &office.host.hub;
    let id = "9b1f02c".to_owned() + &"0".repeat(33);
    hub.pull("ada", &id, "28 07:00", "ada", &["Lint"]);
    let on = "github: { repo: ada/news, event: ci_failed }";
    office.turn_on(on, "", "28 08:00");
    let desk = office.desk.clone();
    let trial = test(&Automations { desk }, PLAIN).await;
    assert_eq!(
        trial.text,
        "1 found. The first check after it is on starts nothing.\n\nSTATE  ID       TITLE\n\
         first  9b1f02c  #7 Fix the timer: Lint failed\n"
    );
    assert_eq!(office.host.count(), 0);
    assert!(!trial.needs_login);

    hub.fails(GitHubProblem::NotSignedIn("github.com".to_owned()));
    let desk = office.desk.clone();
    let trial = test(&Automations { desk }, PLAIN).await;
    assert_eq!(trial.problems, ["gh is not logged in to github.com"]);
    assert!(trial.needs_login);
}
