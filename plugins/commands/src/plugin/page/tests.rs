use servo_agent_plugin_sdk::PluginContributionsListing;

use super::*;

fn plugin(id: &str, typed: &[&str], model: &[&str]) -> PluginListing {
    let owned = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect();
    PluginListing::new(id.to_owned(), "1.2.3", "Does one thing.")
        .with_enabled(true)
        .with_contributions(
            PluginContributionsListing::default()
                .with_slash_commands(owned(typed))
                .with_commands(owned(model)),
        )
}

fn page() -> Plugins {
    Plugins::new(
        vec![
            plugin("voice", &[], &[]).with_enabled(false),
            plugin("tui", &["help", "new"], &[]).with_needed(Some("You see it.".to_owned())),
            plugin("btw", &["btw"], &[]).with_enabled(false),
            plugin("agents", &["agents"], &["agent"]),
        ],
        [
            "agents.disabled",
            "agents.hook_timeout_s",
            "agents.max_depth",
            "voice.language",
        ]
        .map(str::to_owned)
        .to_vec(),
    )
}

fn field(parts: &[PagePart], name: &str) -> Option<String> {
    parts.iter().find_map(|part| match part {
        PagePart::Field {
            name: one, value, ..
        } if one == name => Some(value.clone()),
        _ => None,
    })
}

#[test]
fn the_plugins_that_are_off_are_at_the_bottom() {
    let page = page();
    let browser = page.browser();

    let rows: Vec<&str> = browser.rows.iter().map(|row| &*row.text).collect();
    assert_eq!(
        rows,
        [
            "Built in",
            "agents            Does one thing.",
            "tui               Does one thing.",
            "btw               Does one thing.",
            "voice             Does one thing.",
        ]
    );
    let marks: Vec<&str> = browser.rows.iter().map(|row| &*row.mark.text).collect();
    assert_eq!(marks, ["", "✓", "✓", "–", "–"]);
    assert!(page.plugin(0).is_none(), "the heading is no plugin");
    assert_eq!(page.plugin(4).unwrap().id, "voice");
    assert!(page.plugin(5).is_none());
}

#[test]
fn a_plugin_says_what_it_is_for() {
    let page = page();

    let agents = page.read(1, Sheet::Details);
    assert_eq!(agents[0], PagePart::text("Does one thing."));
    assert_eq!(field(&agents, "State").as_deref(), Some("on"));
    assert_eq!(field(&agents, "From").as_deref(), Some("Servo, built in"));
    assert_eq!(field(&agents, "For you").as_deref(), Some("/agents"));
    assert_eq!(field(&agents, "For the model").as_deref(), Some("agent"));
    assert_eq!(
        field(&agents, "Settings").as_deref(),
        Some("agents.max_depth"),
        "the ones every plugin has are left out"
    );
    let tui = page.read(2, Sheet::Details);
    assert_eq!(field(&tui, "For you").as_deref(), Some("/help, /new"));
    assert_eq!(field(&tui, "Settings"), None);
    assert_eq!(tui.last(), Some(&PagePart::note("You see it.")));
    let voice = page.read(4, Sheet::Details);
    assert_eq!(field(&voice, "State").as_deref(), Some("off"));
    assert_eq!(field(&voice, "For you"), None);
    assert_eq!(page.read(0, Sheet::Details), []);
    let quiet = Plugins::new(vec![plugin("hooks", &[], &[])], Vec::new());
    assert_eq!(
        field(&quiet.read(1, Sheet::Details), "For you").as_deref(),
        Some("no commands")
    );
}

#[test]
fn a_plugin_that_was_just_turned_off_is_still_found_by_its_command() {
    let on = Plugins::new(vec![plugin("btw", &["btw"], &[])], Vec::new());
    let off = plugin("btw", &[], &[]).with_enabled(false);

    let page = Plugins::new(vec![off], Vec::new()).since(&on);

    assert_eq!(page.find("/btw"), [1]);
    let details = page.read(1, Sheet::Details);
    assert_eq!(field(&details, "State").as_deref(), Some("off"));
    assert_eq!(field(&details, "For you").as_deref(), Some("/btw"));
}

#[test]
fn a_required_plugin_is_needed_even_where_no_session_was_asked_about() {
    let core = plugin("core", &[], &[]).with_required(true);
    assert_eq!(needed(&core), Some("Servo does not start without it."));
    assert_eq!(needed(&plugin("hooks", &[], &[])), None);
}

#[test]
fn turning_one_off_says_what_goes_with_it() {
    let kept = |lost: &str| format!("{lost} Your settings for it are kept.");

    for (plugin, lost) in [
        (plugin("hooks", &[], &[]), "This session stops using it."),
        (plugin("btw", &["btw"], &[]), "/btw goes away."),
        (
            plugin("worktree", &["branch", "worktree"], &[]),
            "/branch and /worktree go away.",
        ),
        (
            plugin("agents", &["agents"], &["agent"]),
            "/agents goes away, and the model loses agent.",
        ),
        (
            plugin("mcp", &[], &["mcp-a", "mcp-b", "mcp-c"]),
            "The model loses mcp-a, mcp-b and mcp-c.",
        ),
        (
            plugin("checkpoints", &["undo"], &[]),
            "/undo goes away, and nothing you change from now on is recorded.",
        ),
        (
            plugin("commands", &["plugin", "config"], &[]),
            "You lose /plugin and /config with it. Turn it on again with servo plugin enable \
             commands in a shell.",
        ),
    ] {
        assert_eq!(loses(&plugin), kept(lost));
    }
}

#[test]
fn a_search_finds_a_plugin_by_its_commands_and_settings() {
    let page = page();
    assert_eq!(page.find("/NEW"), [2]);
    assert_eq!(page.find("agent"), [1]);
    assert_eq!(page.find("language"), [4]);
    assert_eq!(page.find("one thing"), [1, 2, 3, 4]);
    assert!(page.find("built").is_empty());
}

#[test]
fn a_row_says_what_can_be_done_to_it() {
    let browser = page().browser();
    let can: Vec<Vec<&str>> = browser
        .rows
        .iter()
        .map(|row| row.actions.iter().map(|action| &*action.label).collect())
        .collect();
    assert_eq!(
        can,
        [
            vec![],
            vec!["Turn off", "Settings"],
            vec![],
            vec!["Turn on"],
            vec!["Turn on", "Settings"],
        ]
    );
}

#[test]
fn a_plugin_that_reads_other_sessions_says_so() {
    let reads = plugin("reflection", &["reflect"], &[]).with_reads_sessions(true);
    let page = Plugins::new(vec![reads, plugin("tui", &[], &[])], Vec::new());
    let said = |row| field(&page.read(row, Sheet::Details), "Reads");
    assert_eq!(said(1).as_deref(), Some("this project's other sessions"));
    assert_eq!(said(2), None);
}
