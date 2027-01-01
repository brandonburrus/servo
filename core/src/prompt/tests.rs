use async_trait::async_trait;
use servo_agent_plugin_sdk::Redactor as _;
use servo_agent_plugin_sdk::{PromptBlock, Registry};

use super::changes::difference;
use super::*;

fn env() -> PromptEnv {
    PromptEnv::new("macos", "aarch64", "/Users/u/src/repo")
}

/// The core base alone, which is what a build with no optional plugins has.
fn base_only() -> Contributions {
    register("core", vec![base()])
}

/// Another plugin's blocks on top of the core base, the way a real build has them.
fn with_base(other: Registry) -> Contributions {
    let mut contributions = base_only();
    contributions.add(other);
    contributions
}

fn registry(plugin: &str, priority: i32, blocks: Vec<Arc<dyn PromptContribution>>) -> Registry {
    let mut registry = Registry::prioritized(plugin, priority.into());
    for block in blocks {
        registry.prompt(block);
    }
    registry
}

fn register(plugin: &str, blocks: Vec<Arc<dyn PromptContribution>>) -> Contributions {
    let mut contributions = Contributions::default();
    contributions.add(registry(plugin, 0, blocks));
    contributions
}

struct Stub {
    id: &'static str,
    order: i32,
    text: Option<String>,
}

impl Stub {
    fn text(id: &'static str, order: i32) -> Arc<dyn PromptContribution> {
        Arc::new(Self {
            id,
            order,
            text: Some(id.to_owned()),
        })
    }

    fn silent(id: &'static str, order: i32) -> Arc<dyn PromptContribution> {
        Arc::new(Self {
            id,
            order,
            text: None,
        })
    }
}

#[async_trait]
impl PromptContribution for Stub {
    fn id(&self) -> &'static str {
        self.id
    }

    fn order(&self) -> i32 {
        self.order
    }

    async fn render(&self, _: &PromptEnv) -> Option<PromptBlock> {
        self.text.clone().map(PromptBlock::new)
    }
}

fn commands() -> Vec<IndexEntry> {
    vec![
        IndexEntry::new("jobs", "Run and inspect background jobs."),
        IndexEntry::new("index", "List the commands available this session."),
    ]
}

#[tokio::test]
async fn the_prompt_is_the_draft_filled_in() {
    let prompt = render(&env(), &base_only(), &[], SYSTEM_PROMPT_WARN_LIMIT).await;
    insta::assert_snapshot!(prompt.text());
}

#[tokio::test]
async fn the_environment_block_lists_one_field_per_line() {
    let prompt = render(&env(), &base_only(), &[], SYSTEM_PROMPT_WARN_LIMIT).await;
    assert!(
        prompt.text().contains(
            "Environment:\n- os: macos (aarch64)\n- cwd: /Users/u/src/repo\n\nPrefer plain language"
        ),
        "{}",
        prompt.text()
    );
}

#[tokio::test]
async fn the_base_prompt_fits_its_budget() {
    // The workspace path is the one valid input with no natural length bound.
    let long_path = format!("/Users/someone/{}", "checkout-name/".repeat(18));
    assert!(long_path.len() > 250, "{}", long_path.len());
    let long = PromptEnv::new("macos", "aarch64", long_path);
    let prompt = render(&long, &base_only(), &[], SYSTEM_PROMPT_WARN_LIMIT).await;
    assert!(
        prompt.base_tokens() <= BASE_PROMPT_MAX_TOKENS,
        "base prompt is about {} tokens",
        prompt.base_tokens()
    );
    let cwd = prompt
        .text()
        .lines()
        .find_map(|line| line.strip_prefix("- cwd: "))
        .expect("the environment block names the cwd");
    assert_eq!(cwd.len(), CWD_MAX_BYTES, "{cwd}");
    assert!(cwd.starts_with('…'), "{cwd}");
    assert!(cwd.ends_with("checkout-name/"), "{cwd}");
}

#[test]
fn a_long_cwd_is_cut_on_a_character_boundary() {
    let unicode = format!("/{}", "é".repeat(100));
    let cwd = clip_cwd(&unicode);
    assert!(cwd.len() <= CWD_MAX_BYTES, "{}", cwd.len());
    assert!(cwd.starts_with('…'));
}

#[tokio::test]
async fn no_commands_means_no_index_section_at_all() {
    let prompt = render(&env(), &base_only(), &[], SYSTEM_PROMPT_WARN_LIMIT).await;
    assert!(
        !prompt.text().contains("installed on PATH"),
        "{}",
        prompt.text()
    );
    assert_eq!(
        prompt
            .sizes()
            .iter()
            .map(|size| size.id.as_str())
            .collect::<Vec<_>>(),
        vec![CORE_BASE, CORE_ENVIRONMENT]
    );
}

#[tokio::test]
async fn the_index_lists_one_line_per_command_in_order() {
    let prompt = render(&env(), &base_only(), &commands(), SYSTEM_PROMPT_WARN_LIMIT).await;
    assert!(
        prompt.text().contains(
            "The commands below are installed on PATH for this session. Run them with the `bash` tool,\n\
                 and run `<name> --help` before first use.\n\n\
                 - jobs: Run and inspect background jobs.\n\
                 - index: List the commands available this session."
        ),
        "{}",
        prompt.text()
    );
    assert_eq!(
        prompt
            .sizes()
            .iter()
            .map(|size| size.id.as_str())
            .collect::<Vec<_>>(),
        vec![CORE_BASE, CORE_INDEX, CORE_ENVIRONMENT]
    );
}

#[tokio::test]
async fn the_sizes_account_for_every_byte() {
    for commands in [Vec::new(), commands()] {
        let prompt = render(&env(), &base_only(), &commands, SYSTEM_PROMPT_WARN_LIMIT).await;
        let summed: usize = prompt.sizes().iter().map(|size| size.bytes).sum();
        assert_eq!(summed, prompt.text().len());
    }
}

#[tokio::test]
async fn a_contribution_below_the_index_renders_between_the_base_and_it() {
    let contributions = with_base(registry("jobs", 0, vec![Stub::text("status", 50)]));
    let prompt = render(
        &env(),
        &contributions,
        &commands(),
        SYSTEM_PROMPT_WARN_LIMIT,
    )
    .await;
    let text = prompt.text();
    let base = text.find(INTRODUCTION).expect("the base");
    let block = text.find("\n\nstatus").expect("the contribution");
    let index = text.find("installed on PATH").expect("the index");
    assert!(base < block && block < index, "{text}");

    let ids: Vec<&str> = prompt.sizes().iter().map(|size| size.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![CORE_BASE, "jobs.status", CORE_INDEX, CORE_ENVIRONMENT]
    );
}

#[tokio::test]
async fn a_contribution_above_the_index_renders_before_the_closing_line() {
    let contributions = with_base(registry("agents_md", 0, vec![Stub::text("root", 150)]));
    let prompt = render(
        &env(),
        &contributions,
        &commands(),
        SYSTEM_PROMPT_WARN_LIMIT,
    )
    .await;
    let text = prompt.text();
    let index = text.find("installed on PATH").expect("the index");
    let block = text.find("\n\nroot").expect("the contribution");
    let closing = text.find(CLOSING).expect("the closing line");
    assert!(index < block && block < closing, "{text}");
}

#[tokio::test]
async fn a_contribution_that_renders_nothing_leaves_no_separator_but_keeps_its_neighbours() {
    let contributions = with_base(registry(
        "skills",
        0,
        vec![Stub::silent("none", 40), Stub::text("list", 60)],
    ));
    let prompt = render(&env(), &contributions, &[], SYSTEM_PROMPT_WARN_LIMIT).await;
    assert!(!prompt.text().contains("\n\n\n"), "{}", prompt.text());
    let ids: Vec<&str> = prompt.sizes().iter().map(|size| size.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![CORE_BASE, "skills.list", CORE_ENVIRONMENT],
        "a silent block costs nothing, not even a separator"
    );
}

#[tokio::test]
async fn priority_orders_blocks_that_chose_the_same_order() {
    let mut contributions = base_only();
    contributions.add(registry("late", 10, vec![Stub::text("late", 50)]));
    contributions.add(registry("early", -10, vec![Stub::text("early", 50)]));
    let prompt = render(&env(), &contributions, &[], SYSTEM_PROMPT_WARN_LIMIT).await;
    let ids: Vec<&str> = prompt.sizes().iter().map(|size| size.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![CORE_BASE, "early.early", "late.late", CORE_ENVIRONMENT],
        "the lower priority renders first, whatever order they registered in"
    );
}

#[tokio::test]
async fn a_base_handed_in_replaces_the_registered_one_where_it_sat() {
    let contributions = with_base(registry("other", 0, vec![Stub::text("block", 0)]));
    let prompt = render_with(
        &env(),
        &contributions,
        &commands(),
        SYSTEM_PROMPT_WARN_LIMIT,
        Some("You are a child agent."),
    )
    .await;
    assert!(prompt.text().starts_with("You are a child agent."));
    assert!(!prompt.text().contains(INTRODUCTION));
    assert!(
        prompt.text().ends_with(CLOSING),
        "the closing line is not the caller's to replace"
    );
    let ids: Vec<&str> = prompt.sizes().iter().map(|size| size.id.as_str()).collect();
    assert_eq!(ids, vec![CORE_BASE, "other.block", CORE_INDEX]);
}

#[tokio::test]
async fn a_base_handed_in_reaches_a_set_with_no_base_block() {
    let prompt = render_with(
        &env(),
        &Contributions::default(),
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
        Some("You are a child agent."),
    )
    .await;
    assert_eq!(
        prompt.text(),
        format!("You are a child agent.\n\n{CLOSING}"),
        "the base is the one block a prompt cannot do without"
    );
}

#[tokio::test]
async fn output_instructions_of_the_users_own_take_the_place_of_the_closing_line() {
    let contributions = with_base(registry("other", 0, vec![Stub::text("block", 150)]));
    let render = async |own| {
        let limit = SYSTEM_PROMPT_WARN_LIMIT;
        let said = Said {
            output_instructions: own,
            ..Said::default()
        };
        render_with_blocks(&env(), &contributions, &commands(), limit, said).await
    };
    let default = render(None).await;
    let own = render(Some("Answer in rhymes.\n")).await;
    let nothing = render(Some(" ")).await;

    let rest = nothing.text();
    assert_eq!(
        blocks(&nothing).last().map(|(id, _)| *id),
        Some(CORE_ENVIRONMENT)
    );
    assert_eq!(default.text(), format!("{rest}\n\n{CLOSING}"));
    assert_eq!(own.text(), format!("{rest}\n\nAnswer in rhymes."));
    assert_eq!(
        blocks(&own).last(),
        Some(&(CORE_OUTPUT_INSTRUCTIONS, "Answer in rhymes."))
    );
    assert_eq!(own.base_tokens(), nothing.base_tokens());
    let known = own.layout().expect("rendered here").parts;
    let gone = difference(&known, nothing.pieces().expect("rendered here"));
    let gone = gone.expect("they no longer apply").text;
    assert!(gone.contains("begins \"Answer in rhymes.\""), "{gone}");
    assert_eq!(default.pieces(), nothing.pieces());
    for prompt in [&default, &own, &nothing] {
        let bytes: usize = prompt.sizes().iter().map(|size| size.bytes).sum();
        assert_eq!(bytes, prompt.text().len());
    }
}

#[tokio::test]
async fn a_set_with_no_blocks_renders_the_closing_line_alone() {
    let prompt = render(
        &env(),
        &Contributions::default(),
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
    )
    .await;
    assert_eq!(prompt.text(), CLOSING);
    let sizes = prompt.sizes();
    assert_eq!(sizes.len(), 1);
    assert_eq!(sizes[0].id, CORE_BASE);
    assert_eq!(sizes[0].bytes, CLOSING.len());
}

#[tokio::test]
async fn two_blocks_with_one_id_share_a_budget_line() {
    let contributions = with_base(registry(
        "context",
        0,
        vec![Stub::text("meter", 20), Stub::text("meter", 30)],
    ));
    let prompt = render(&env(), &contributions, &[], SYSTEM_PROMPT_WARN_LIMIT).await;
    let ids: Vec<&str> = prompt.sizes().iter().map(|size| size.id.as_str()).collect();
    assert_eq!(ids, vec![CORE_BASE, "context.meter", CORE_ENVIRONMENT]);
    let summed: usize = prompt.sizes().iter().map(|size| size.bytes).sum();
    assert_eq!(summed, prompt.text().len());
}

#[tokio::test]
async fn the_closing_line_is_attributed_to_the_base() {
    let prompt = render(&env(), &base_only(), &[], SYSTEM_PROMPT_WARN_LIMIT).await;
    let base = prompt
        .sizes()
        .iter()
        .find(|size| size.id == CORE_BASE)
        .expect("the base line");
    assert!(
        base.bytes > CLOSING.len(),
        "the base includes the closing line"
    );
}

#[test]
fn a_token_is_four_bytes() {
    assert_eq!(estimate_tokens(0), 0);
    assert_eq!(estimate_tokens(4), 1);
    assert_eq!(estimate_tokens(7), 1);
    assert_eq!(estimate_tokens(4096), 1024);
}

#[tokio::test]
async fn the_same_inputs_render_the_same_bytes() {
    let first = render(&env(), &base_only(), &commands(), SYSTEM_PROMPT_WARN_LIMIT).await;
    let second = render(&env(), &base_only(), &commands(), SYSTEM_PROMPT_WARN_LIMIT).await;
    assert_eq!(first, second);
}

#[tokio::test]
async fn a_prompt_inside_the_budget_has_no_warning() {
    let prompt = render(&env(), &base_only(), &commands(), SYSTEM_PROMPT_WARN_LIMIT).await;
    assert!(!prompt.over_system_prompt_warn_limit());
    assert_eq!(prompt.budget_warning(), None);
}

#[tokio::test]
async fn an_over_budget_prompt_names_its_largest_contributions() {
    let prompt = render(&env(), &base_only(), &commands(), 10).await;
    assert!(prompt.over_system_prompt_warn_limit());
    let warning = prompt.budget_warning().expect("over budget");
    assert!(
        warning.contains("over budgets.system_prompt_warn_limit of 10")
            && warning.contains("core.base")
            && warning.contains("core.index"),
        "{warning}"
    );

    // Largest first, and the base prompt is larger than this command index.
    let top: Vec<String> = prompt
        .top_contributors(2)
        .iter()
        .map(|size| size.id.clone())
        .collect();
    assert_eq!(top, [CORE_BASE, CORE_INDEX]);
}

/// A rendered prompt says which budget it was measured against, so a caller
/// can print the limit it was judged by rather than the default.
#[tokio::test]
async fn a_prompt_reports_the_budget_it_was_measured_against() {
    let prompt = render(&env(), &base_only(), &commands(), 12_345).await;
    assert_eq!(prompt.system_prompt_warn_limit(), 12_345);
}

/// A contribution that gives up its thread before answering, the way one reading
/// from a slow source would, and names the file it read.
struct Slow(&'static str, i32);

#[async_trait]
impl PromptContribution for Slow {
    fn id(&self) -> &'static str {
        self.0
    }

    fn order(&self) -> i32 {
        self.1
    }

    async fn render(&self, _: &PromptEnv) -> Option<PromptBlock> {
        for _ in 0..3 {
            tokio::task::yield_now().await;
        }
        Some(
            PromptBlock::new(self.0).with_instructions(vec![InstructionSource::new(
                format!("/repo/{}.md", self.0),
                format!("plugin.{}", self.0),
                "rules",
                1,
            )]),
        )
    }
}

#[tokio::test]
async fn blocks_are_placed_by_order_however_long_each_takes() {
    let contributions = with_base(registry(
        "plugin",
        0,
        vec![Arc::new(Slow("slow", -10)), Stub::text("quick", -5)],
    ));

    let prompt = render(&env(), &contributions, &[], SYSTEM_PROMPT_WARN_LIMIT).await;

    let text = prompt.text();
    assert!(
        text.find("slow").unwrap() < text.find("quick").unwrap(),
        "{text}"
    );
    assert_eq!(prompt.sources().len(), 1);
    assert_eq!(prompt.sources()[0].path, "/repo/slow.md");
}

#[tokio::test]
async fn a_replaced_base_reports_no_files_from_the_block_it_replaced() {
    let mut contributions = Contributions::default();
    let mut core = Registry::new("core");
    core.prompt(Arc::new(Slow("base", 0)));
    contributions.add(core);

    let prompt = render_with(
        &env(),
        &contributions,
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
        Some("chosen"),
    )
    .await;

    assert!(prompt.text().starts_with("chosen"), "{}", prompt.text());
    assert!(prompt.sources().is_empty());
}

/// Each section's text, under the id that names it.
fn blocks(prompt: &Prompt) -> Vec<(&str, &str)> {
    prompt
        .sections()
        .iter()
        .map(|section| {
            (
                section.id.as_str(),
                &prompt.text()[section.start..section.end],
            )
        })
        .collect()
}

/// The sections name each block where it stands, in order, leaving out the blank
/// lines that join them. The closing line is the base's second block.
#[tokio::test]
async fn sections_say_where_each_block_stands() {
    let contributions = with_base(registry("jobs", 0, vec![Stub::text("status", 50)]));
    let prompt = render(
        &env(),
        &contributions,
        &commands(),
        SYSTEM_PROMPT_WARN_LIMIT,
    )
    .await;

    let blocks = blocks(&prompt);
    let ids: Vec<&str> = blocks.iter().map(|(id, _)| *id).collect();
    assert_eq!(
        ids,
        [
            CORE_BASE,
            "jobs.status",
            CORE_INDEX,
            CORE_ENVIRONMENT,
            CORE_BASE
        ]
    );
    let joined: Vec<&str> = blocks.iter().map(|(_, block)| *block).collect();
    assert_eq!(joined.join("\n\n"), prompt.text());
}

/// What the host adds for an agent is named like what a plugin adds.
#[tokio::test]
async fn a_block_the_host_added_has_a_section() {
    let about = HostBlock {
        id: "agent.about".to_owned(),
        order: 1_000,
        text: "You are an agent.".to_owned(),
    };
    let prompt = render_with_blocks(
        &env(),
        &Contributions::default(),
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
        Said {
            base: Some("chosen"),
            added: &[about],
            ..Said::default()
        },
    )
    .await;

    assert_eq!(
        blocks(&prompt),
        [
            (CORE_BASE, "chosen"),
            ("agent.about", "You are an agent."),
            (CORE_BASE, CLOSING)
        ]
    );
}

/// A block with nothing in it has no line to name, so it has no section.
#[tokio::test]
async fn a_block_with_no_text_has_no_section() {
    let prompt = render_with(
        &env(),
        &Contributions::default(),
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
        Some(""),
    )
    .await;
    assert_eq!(blocks(&prompt), [(CORE_BASE, CLOSING)]);
}

/// A rewrite that changes a block's length moves the ranges after it with the
/// text, and leaves the measured sizes alone.
#[tokio::test]
async fn a_rewrite_inside_a_block_keeps_every_range_true() {
    let prompt = render(&env(), &base_only(), &commands(), SYSTEM_PROMPT_WARN_LIMIT).await;
    let rewritten = prompt.rewritten(|text| *text = text.replace("aarch64", "[redacted]"));

    assert!(rewritten.text().contains("- os: macos ([redacted])"));
    let after = blocks(&rewritten);
    assert_eq!(after.len(), prompt.sections().len());
    let joined: Vec<&str> = after.iter().map(|(_, block)| *block).collect();
    assert_eq!(joined.join("\n\n"), rewritten.text());
    assert_eq!(rewritten.sizes(), prompt.sizes());
}

/// A match that runs from one block into the next is still taken out of the
/// text, and no range is reported for what is left.
#[tokio::test]
async fn a_rewrite_across_two_blocks_leaves_no_range_to_trust() {
    let prompt = render(&env(), &base_only(), &commands(), SYSTEM_PROMPT_WARN_LIMIT).await;
    let rewritten =
        prompt.rewritten(|text| *text = text.replace("repo\n\nPrefer plain", "[redacted]"));

    assert!(
        rewritten.text().contains("[redacted]"),
        "{}",
        rewritten.text()
    );
    assert!(
        rewritten.sections().is_empty(),
        "{:?}",
        rewritten.sections()
    );
}

#[tokio::test]
async fn a_rewrite_that_changes_nothing_keeps_the_prompt() {
    let prompt = render(&env(), &base_only(), &commands(), SYSTEM_PROMPT_WARN_LIMIT).await;
    assert_eq!(prompt.rewritten(|_| {}), prompt);
}

/// The pattern redactor ends a string it changed with a line saying so. That line
/// belongs to no block, and it is not a match across two of them.
#[tokio::test]
async fn the_redactors_notice_does_not_cost_the_sections() {
    let prompt = render_with(
        &env(),
        &Contributions::default(),
        &commands(),
        SYSTEM_PROMPT_WARN_LIMIT,
        Some("deploy with key-12345-abcde please"),
    )
    .await;
    let redactor = servo_agent_plugin_sdk::redaction::PatternRedactor::new();
    let known = ["key-12345-abcde".to_owned()];
    let rewrite = |text: &mut String| {
        let redaction = redactor.redact(text, &known);
        if redaction.count > 0 {
            *text = redaction.text;
        }
    };

    let rewritten = prompt.rewritten(rewrite);

    assert!(
        rewritten.text().ends_with("\n[redacted 1 secret(s)]"),
        "{}",
        rewritten.text()
    );
    assert!(!rewritten.text().contains("key-12345-abcde"));
    let after = blocks(&rewritten);
    assert_eq!(after.len(), 3, "{after:?}");
    assert_eq!(after[0].0, CORE_BASE);
    assert!(!after[0].1.contains("secret(s)"), "{after:?}");
    assert_eq!(after[2], (CORE_BASE, CLOSING));
    // Publishing redacts the stored prompt again, notice and all.
    assert_eq!(rewritten.rewritten(rewrite), rewritten);
}

#[tokio::test]
async fn a_command_that_comes_and_goes_moves_what_is_after_the_index() {
    let without = render(&env(), &base_only(), &commands(), SYSTEM_PROMPT_WARN_LIMIT).await;
    let browser = IndexEntry::new("browser", "Use a web page.");
    let all = [commands(), vec![browser.clone()]].concat();
    let with = render(&env(), &base_only(), &all, SYSTEM_PROMPT_WARN_LIMIT).await;
    let mut prompt = without.clone();
    prompt.lists(&browser, false);
    assert_eq!(prompt, without);
    prompt.lists(&browser, true);
    prompt.lists(&browser, true);
    // The text of the block as a whole is not compared, only what it lists.
    assert_eq!(
        (prompt.text(), prompt.sections(), prompt.sizes()),
        (with.text(), with.sections(), with.sizes())
    );
    assert_eq!(prompt.shared(), with.shared());
    prompt.lists(&browser, false);
    assert_eq!(prompt, without);
}

/// The first command brings the block of the index with it, and the last one takes it away.
#[tokio::test]
async fn the_index_comes_with_its_first_command_and_goes_with_its_last() {
    let contributions = with_base(registry("agents_md", 0, vec![Stub::text("root", 150)]));
    let about = HostBlock {
        id: "agent.about".to_owned(),
        order: 1_000,
        text: "You are an agent.".to_owned(),
    };
    let render = async |commands: &[IndexEntry]| {
        let said = Said {
            added: std::slice::from_ref(&about),
            ..Said::default()
        };
        let limit = SYSTEM_PROMPT_WARN_LIMIT;
        render_with_blocks(&env(), &contributions, commands, limit, said).await
    };
    let browser = IndexEntry::new("browser", "Use a web page.");
    let without = render(&[]).await;
    let with = render(std::slice::from_ref(&browser)).await;

    let mut prompt = without.clone();
    prompt.lists(&browser, true);
    assert_eq!(prompt.text(), with.text());
    assert_eq!(prompt.sections(), with.sections());
    assert_eq!(prompt.sizes(), with.sizes());
    assert_eq!(prompt.shared(), with.shared());
    prompt.lists(&browser, false);
    assert_eq!(prompt, without);

    let mut alone = render_with_blocks(
        &env(),
        &Contributions::default(),
        std::slice::from_ref(&browser),
        SYSTEM_PROMPT_WARN_LIMIT,
        Said::default(),
    )
    .await;
    alone.lists(&browser, false);
    assert_eq!(alone.text(), CLOSING);
    alone.lists(&browser, true);
    assert!(alone.text().starts_with(INDEX_INTRODUCTION));
    assert!(alone.text().ends_with(&format!("web page.\n\n{CLOSING}")));
}

#[tokio::test]
async fn a_layout_that_does_not_fit_its_text_is_not_used() {
    let prompt = render(&env(), &base_only(), &commands(), SYSTEM_PROMPT_WARN_LIMIT).await;
    let layout = prompt.layout().expect("rendered here");
    let whole = prompt.recorded(prompt.text().to_owned(), &layout);
    assert_eq!(whole.expect("fits").sections(), prompt.sections());

    let cut = &prompt.text()[..prompt.text().len() / 2];
    assert_eq!(prompt.recorded(cut.to_owned(), &layout), None);
    let copy = prompt.copied("é", Some(&layout));
    assert_eq!(copy.shared(), None);
    assert_eq!(copy.rewritten(|_| {}), copy);

    let mut swapped = layout.clone();
    swapped.sections.reverse();
    assert_eq!(prompt.recorded(prompt.text().to_owned(), &swapped), None);
}

/// Two checkouts of a project are told the same up to where they work, so a provider
/// that has cached the prompt of one goes on from there for the other.
#[tokio::test]
async fn two_folders_share_everything_before_the_environment() {
    let contributions = with_base(registry("agents_md", 0, vec![Stub::text("root", 150)]));
    let about = HostBlock {
        id: "agent.about".to_owned(),
        order: 1_000,
        text: "You are an agent.".to_owned(),
    };
    let render = async |folder: &str| {
        let env = PromptEnv::new("macos", "aarch64", folder);
        let said = Said {
            added: std::slice::from_ref(&about),
            ..Said::default()
        };
        let limit = SYSTEM_PROMPT_WARN_LIMIT;
        render_with_blocks(&env, &contributions, &commands(), limit, said).await
    };
    let here = render("/src/repo").await;
    let there = render("/worktrees/a-longer-name").await;

    let shared = here.shared().expect("the folder has a block of its own");
    assert_eq!(there.shared(), Some(shared));
    assert_eq!(here.text()[..shared], there.text()[..shared]);
    assert!(here.text()[..shared].ends_with("You are an agent.\n\n"));
    assert!(here.text()[shared..].starts_with("Environment:\n- os: "));
    assert_eq!(here.pieces(), there.pieces());
}

/// What is shared is counted in the text as it is sent, and a text with no known parts
/// shares nothing that could be named.
#[tokio::test]
async fn the_shared_part_follows_the_text() {
    let prompt = render(&env(), &base_only(), &commands(), SYSTEM_PROMPT_WARN_LIMIT).await;
    let rewritten = prompt.rewritten(|text| *text = text.replace("helpful", "[redacted]"));
    let shared = rewritten.shared().expect("the sections still hold");
    assert!(rewritten.text()[shared..].starts_with("Environment:"));
    assert_ne!(Some(shared), prompt.shared());

    assert_eq!(prompt.with_text("another").shared(), None);
    let layout = prompt.layout().expect("rendered here");
    let copy = prompt.copied(prompt.text(), Some(&layout));
    assert_eq!(copy.shared(), prompt.shared());
    let scrubbed = copy.rewritten(|text| *text = text.replace("helpful", "[redacted]"));
    assert_eq!(scrubbed.shared(), Some(shared));
    let across = copy.rewritten(|text| *text = text.replace("\n\nEnvironment", "[redacted]"));
    assert_eq!(across.shared(), None);
    assert_eq!(prompt.copied(prompt.text(), None).shared(), None);
}

/// A base of the caller's own says itself what the model needs to know.
#[tokio::test]
async fn a_base_handed_in_gets_no_environment() {
    let limit = SYSTEM_PROMPT_WARN_LIMIT;
    let prompt = render_with(&env(), &base_only(), &[], limit, Some("Review.")).await;
    assert!(!prompt.text().contains("Environment:"), "{}", prompt.text());
    assert_eq!(prompt.shared(), None);
}
