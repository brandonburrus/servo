use async_trait::async_trait;
use servo_agent_sdk::{PromptBlock, Registry};

use super::*;

fn env() -> PromptEnv {
    PromptEnv::new("macos", "aarch64", "/Users/u/src/repo", "2026-12-09")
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

fn registry(plugin: &str, blocks: Vec<Arc<dyn PromptContribution>>) -> Registry {
    let mut registry = Registry::new(plugin);
    for block in blocks {
        registry.prompt(block);
    }
    registry
}

fn register(plugin: &str, blocks: Vec<Arc<dyn PromptContribution>>) -> Contributions {
    let mut contributions = Contributions::default();
    contributions.add(registry(plugin, blocks));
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
                "Environment:\n- os: macos\n- arch: aarch64\n- cwd: /Users/u/src/repo\n- date: 2026-12-09\n- shell: bash"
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
    let long = PromptEnv::new("macos", "aarch64", long_path, "2026-12-09");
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
        vec![CORE_BASE]
    );
}

#[tokio::test]
async fn the_index_lists_one_line_per_command_in_order() {
    let prompt = render(&env(), &base_only(), &commands(), SYSTEM_PROMPT_WARN_LIMIT).await;
    assert!(
        prompt.text().contains(
            "The commands below are installed on PATH for this session. Run `<name> --help`\n\
                 before first use.\n\n\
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
        vec![CORE_BASE, CORE_INDEX]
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
async fn a_contribution_below_the_index_renders_between_the_environment_and_it() {
    let contributions = with_base(registry("jobs", vec![Stub::text("status", 50)]));
    let prompt = render(
        &env(),
        &contributions,
        &commands(),
        SYSTEM_PROMPT_WARN_LIMIT,
    )
    .await;
    let text = prompt.text();
    let environment = text.find("- shell: bash").expect("environment block");
    let block = text.find("\n\nstatus").expect("the contribution");
    let index = text.find("installed on PATH").expect("the index");
    assert!(environment < block && block < index, "{text}");

    let ids: Vec<&str> = prompt.sizes().iter().map(|size| size.id.as_str()).collect();
    assert_eq!(ids, vec![CORE_BASE, "jobs.status", CORE_INDEX]);
}

#[tokio::test]
async fn a_contribution_above_the_index_renders_before_the_closing_line() {
    let contributions = with_base(registry("agents_md", vec![Stub::text("root", 150)]));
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
        vec![Stub::silent("none", 40), Stub::text("list", 60)],
    ));
    let prompt = render(&env(), &contributions, &[], SYSTEM_PROMPT_WARN_LIMIT).await;
    assert!(!prompt.text().contains("\n\n\n"), "{}", prompt.text());
    let ids: Vec<&str> = prompt.sizes().iter().map(|size| size.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![CORE_BASE, "skills.list"],
        "a silent block costs nothing, not even a separator"
    );
}

#[tokio::test]
async fn priority_orders_blocks_that_chose_the_same_order() {
    let mut contributions = base_only();
    contributions.add(registry("late", vec![Stub::text("late", 50)]).with_priority(10.into()));
    contributions.add(registry("early", vec![Stub::text("early", 50)]).with_priority((-10).into()));
    let prompt = render(&env(), &contributions, &[], SYSTEM_PROMPT_WARN_LIMIT).await;
    let ids: Vec<&str> = prompt.sizes().iter().map(|size| size.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![CORE_BASE, "early.early", "late.late"],
        "the lower priority renders first, whatever order they registered in"
    );
}

#[tokio::test]
async fn a_base_handed_in_replaces_the_registered_one_where_it_sat() {
    let contributions = with_base(registry("other", vec![Stub::text("block", 0)]));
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
        vec![Stub::text("meter", 20), Stub::text("meter", 30)],
    ));
    let prompt = render(&env(), &contributions, &[], SYSTEM_PROMPT_WARN_LIMIT).await;
    let ids: Vec<&str> = prompt.sizes().iter().map(|size| size.id.as_str()).collect();
    assert_eq!(ids, vec![CORE_BASE, "context.meter"]);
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

    // Largest first, and the base prompt is the largest part.
    let top = prompt.top_contributors(1);
    assert_eq!(top[0].id, CORE_BASE);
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
            PromptBlock::new(self.0).with_instructions(vec![InstructionSource {
                path: format!("/repo/{}.md", self.0),
                contribution: format!("plugin.{}", self.0),
                kind: "rules".to_owned(),
                bytes: 1,
                truncated: false,
            }]),
        )
    }
}

#[tokio::test]
async fn blocks_are_placed_by_order_however_long_each_takes() {
    let contributions = with_base(registry(
        "plugin",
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
