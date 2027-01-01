use servo_agent_plugin_sdk::{Row, RowScript};

use super::*;
use crate::figures::Lines;

/// `source` filled in from `facts`, as it reads.
fn reads(source: &str, facts: &Facts) -> String {
    let template = RowTemplate::parse(source).expect("a template");
    filled(&template, facts)
        .iter()
        .map(|word| word.text.as_str())
        .collect()
}

fn role(source: &str, facts: &Facts) -> Role {
    let template = RowTemplate::parse(source).expect("a template");
    filled(&template, facts).first().expect("a word").role
}

fn facts() -> Facts {
    Facts {
        cwd: "~/src/servo".to_owned(),
        folder: "/home/ada/src/servo".to_owned(),
        branch: Some("main".to_owned()),
        vim: Some("INSERT"),
        ahead: Some("Anthropic".to_owned()),
        model: "Sonnet 5".to_owned(),
        model_id: "anthropic/claude-sonnet-5".to_owned(),
        provider: "Anthropic".to_owned(),
        effort: Some("High".to_owned()),
        permission_mode: "Manual",
        context: Some(
            ContextUse::default()
                .with_used(Some(42_000))
                .with_window(Some(200_000)),
        ),
        figures: Figures {
            cost: Some(420_000_000_000),
            cost_limit: None,
            lines: Some(Lines {
                added: 18,
                removed: 4,
                files: 2,
            }),
        },
        jobs: 2,
        agents: 1,
        ..Facts::default()
    }
}

#[test]
fn a_template_reads_as_config_wrote_it() {
    let facts = facts();
    for (source, wanted) in [
        ("{cwd} {branch}", "~/src/servo ⤷ main"),
        ("{context.percent} context", "21% context"),
        ("{context.used}/{context.window}", "42.0k/200k"),
        ("{cost}", "$0.42"),
        ("{diff.added} {diff.removed}", "+18 −4"),
        ("{model}", "Anthropic / Sonnet 5"),
        ("{model.id}", "anthropic/claude-sonnet-5"),
        ("{permission_mode} permissions", "Manual permissions"),
        ("{jobs}, {agents}", "2 jobs, 1 agent"),
        ("on call", "on call"),
    ] {
        assert_eq!(reads(source, &facts), wanted, "{source}");
    }
}

/// What is not known leaves no hole, and words are not left to stand for it.
#[test]
fn a_value_with_nothing_to_say_takes_its_space_with_it() {
    let facts = Facts {
        cwd: "~/src".to_owned(),
        model: "Sonnet 5".to_owned(),
        ..Facts::default()
    };
    assert_eq!(reads("{context.percent} context", &facts), "");
    assert_eq!(reads("{cwd} {branch}", &facts), "~/src");
    assert_eq!(reads("{cwd} {branch} {model}", &facts), "~/src Sonnet 5");
    assert_eq!(reads("{vim} {effort}", &facts), "");
    let none = Filled::default();
    let rows = Rows::default();
    let drawn = fill(Which::Title, &rows, &facts, &script::Printed::default());
    assert_eq!(drawn.right, none.right, "neither context nor cost");
    assert_eq!(drawn.left.len(), 1);
}

#[test]
fn a_value_has_its_own_color_until_the_template_names_one() {
    let mut facts = facts();
    assert_eq!(role("{vim}", &facts), Role::User);
    facts.vim = Some("NORMAL");
    assert_eq!(role("{vim}", &facts), Role::Accent);
    assert_eq!(role("{vim:red}", &facts), Role::Alert);
    assert_eq!(role("{context.percent}", &facts), Role::Dim);
    facts.context = Some(
        ContextUse::default()
            .with_used(Some(160_000))
            .with_window(Some(200_000)),
    );
    assert_eq!(role("{context.percent}", &facts), Role::Warn);
    assert_eq!(role("{cost}", &facts), Role::Dim);
    facts.figures.cost_limit = Some(500_000_000_000);
    assert_eq!(role("{cost}", &facts), Role::Warn);
}

/// A program does the arithmetic itself, so it gets numbers, and nothing for the unknown.
#[test]
fn a_program_reads_plain_numbers() {
    let mut facts = facts();
    for (value, wanted) in [
        (RowValue::Cwd, "/home/ada/src/servo"),
        (RowValue::Branch, "main"),
        (RowValue::ContextPercent, "21"),
        (RowValue::ContextUsed, "42000"),
        (RowValue::Cost, "0.4200"),
        (RowValue::DiffRemoved, "4"),
        (RowValue::Jobs, "2"),
        (RowValue::PermissionMode, "Manual"),
    ] {
        assert_eq!(facts.raw(value), wanted, "{}", value.name());
    }
    facts.context = None;
    facts.figures = Figures::default();
    for value in [
        RowValue::ContextPercent,
        RowValue::Cost,
        RowValue::DiffAdded,
    ] {
        assert_eq!(facts.raw(value), "", "{}", value.name());
    }
}

/// A program that printed nothing yet must not leave the person without the model and keys.
#[test]
fn a_line_of_a_program_is_the_default_until_it_prints() {
    let mut rows = Rows::default();
    rows.statusline = Row::Script(RowScript::new("/bin/state"));
    let facts = facts();
    let before = fill(Which::Status, &rows, &facts, &script::Printed::default());
    let plain = fill(
        Which::Status,
        &Rows::default(),
        &facts,
        &script::Printed::default(),
    );
    assert_eq!(before, plain);
    assert!(before.teaches());

    let said = vec![Word::new("all mine", Role::Prose)];
    let printed = script::Printed::default().with(Place::whole(Which::Status), said.clone());
    let after = fill(Which::Status, &rows, &facts, &printed);
    assert_eq!(after.left, [Item::Said(said)]);
    assert!(!after.teaches());
}

#[test]
fn a_cost_is_in_cents() {
    let cent = 10_000_000_000;
    for (units, wanted) in [
        (0, "$0.00"),
        (cent / 5, "<$0.01"),
        (cent * 4, "$0.04"),
        (cent * 123_456, "$1,234.56"),
    ] {
        assert_eq!(dollars(units), wanted);
    }
}

#[test]
fn only_what_a_line_shows_is_asked_for() {
    let mut rows = Rows::default();
    assert!(wants(&rows, &[RowValue::ContextPercent]));
    assert!(!wants(&rows, &[RowValue::Title, RowValue::PermissionMode]));
    rows.titleline = Row::Script(RowScript::new("/bin/state"));
    assert!(wants(&rows, &[RowValue::Title]), "a program reads it all");
}

/// Which machine a folder is on is the first thing to know about it, so it stands out.
#[test]
fn a_folder_of_another_machine_says_whose_it_is() {
    let facts = Facts {
        machine: Some("mini".to_owned()),
        ..facts()
    };
    assert_eq!(reads("{cwd} {branch}", &facts), "mini:~/src/servo ⤷ main");
    assert_eq!(role("{cwd}", &facts), Role::Steer);
    let nowhere = Facts {
        cwd: String::new(),
        ..facts
    };
    assert_eq!(reads("{cwd}", &nowhere), "");
}
