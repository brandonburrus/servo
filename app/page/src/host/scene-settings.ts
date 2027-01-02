import type * as Servo from "servo-protocol";
import { MODELS, REVIEWERS, ROOTS } from "./scene-data";

const setting = (key: string, more: Partial<Servo.ConfigSetting> = {}): Servo.ConfigSetting => ({
  key, about: "", apply: "reload", kind: "json", ...more,
});
const today = new Date();
const day = (before: number) => new Date(today.getTime() - before * 86_400_000).toISOString().slice(0, 10);
const used = (before: number, dollars: number): Servo.UsageRow => ({
  day: day(before), cost: dollars * 1e12, model: "anthropic/claude-opus-5-6", requests: 40, turns: 9,
  estimated: { requests: 0 }, usage: { input_tokens: 400_000, output_tokens: 20_000 },
});

const COPILOT: Servo.ProviderOffers = {
  name: "copilot", display_name: "GitHub Copilot", state: { is: "listed" },
  models: Array.from({ length: 20 }, (_, n) => ({ id: `gpt-${n}`, display_name: `GPT ${(7 - n / 10).toFixed(1)}`, featured: n < 4 })),
};

/** What the settings show in a browser, by the call that asks for it. */
export const SETTINGS: Record<string, unknown> = {
  "config.app": { bash_verbosity: "command", transcript_verbosity: "condensed", permission_mode: "auto" } satisfies Servo.AppSettings,
  "config.list": {
    settings: [
      setting("tui.submit_while_running", { default: "steer", apply: "next_session" }),
      setting("model.default", { set: "anthropic/claude-opus-5-6" }),
      setting("model.backup", { set: ["anthropic/claude-sonnet-5-6"] }),
      setting("model.summarizer", { set: "anthropic/claude-haiku-5-5" }),
      setting("model.permissions"),
      setting("compaction.auto", { default: false, set: true }),
      setting("permissions.mode", { default: "auto" }),
      setting("permissions.read_only_commands", { default: true }),
      setting("permissions.commands", { set: { "git push --force": "ask", "cargo test": "allow", "gh release": "deny" } }),
      setting("permissions.files", { set: { "**/.env*": { read: "deny", write: "deny" } } }),
      setting("sandbox.mode"),
      setting("sandbox.network.mode", { set: "allowlist" }),
      setting("sandbox.network.allow", { default: [], set: ["github.com", "*.crates.io"] }),
      setting("budgeting.limits.cost", { set: 25 }),
      setting("budgeting.limits.tokens"),
      setting("budgeting.limits.requests"),
      setting("budgeting.limits.turns"),
      setting("budgeting.predictive_stopping"),
      setting("agents.max_running", { default: 8 }),
      setting("agents.max_depth", { default: 2 }),
      setting("agents.caution_at", { default: 4 }),
      setting("agents.limits.cost"),
      setting("agents.limits.tokens"),
      setting("agents.limits.requests"),
      setting("packages.auto_update", { default: false }),
      setting("packages.min_age_days", { default: 7 }),
      setting("hooks.disabled", { default: false, set: true }),
      setting("hooks.handlers"),
      setting("worktree.auto", { default: false }), setting("worktree.default_prefix", { default: "agents", set: "sam" }),
      setting("auto_merge.merge", { default: "ask" }), setting("auto_merge.resolve", { default: true, set: false }),
      ...["ci", "conflicts", "comments", "reply"].map((name) => setting(`auto_merge.${name}`, { default: true })),
      setting("auto_merge.limits.fixes", { default: 5 }), setting("auto_merge.limits.cost", { default: 10 }), setting("auto_merge.limits.same_check", { default: 3 }),
      setting("checkpoints.max_history", { default: 50 }),
      setting("session.output_instructions", { set: "Lead with the answer, in two or three short sentences.\nUse a table only for numbers." }),
      setting("context_files.read_nested", { default: true }), setting("context_files.claude_rules.enabled", { default: true }),
      setting("context_files.rule_files.enabled", { default: true }), setting("context_files.instruction_files.enabled", { default: true }),
      setting("context_files.max_context_read_lines", { default: 200 }), setting("context_files.max_context_read_tokens", { default: 3500 }),
      setting("session.storage.limit", { default: "16GiB" }),
      setting("session.storage.session_limit", { default: "1GiB" }),
      setting("session.storage.trim_after_days", { default: 30 }),
    ],
  } satisfies Servo.Settings,
  "providers.list": {
    needs_setup: false,
    providers: [
      { name: "anthropic", title: "Anthropic", preset: "anthropic", api: "messages", key: "", base_url: "https://api.anthropic.com" },
      { name: "ollama", title: "Ollama", preset: "ollama", api: "chat", key: "", base_url: "http://localhost:11434/v1" },
      { name: "localwork", title: "llama.cpp", preset: "llamacpp", api: "chat", key: "", base_url: "http://localhost:8080/v1" },
      { name: "copilot", title: "GitHub Copilot", preset: "copilot", api: "responses", key: "", base_url: "https://api.githubcopilot.com" },
      { name: "openrouter", title: "OpenRouter", preset: "openrouter", api: "chat", key: "", base_url: "https://openrouter.ai/api/v1" },
    ],
  } satisfies Servo.ProviderList,
  "models.list": {
    ...MODELS,
    providers: [...MODELS.providers, { name: "openrouter", display_name: "OpenRouter", state: { is: "key_refused", key: "$OPENROUTER_API_KEY" }, models: [] }, COPILOT],
  } satisfies Servo.ModelOffers,
  "providers.reviewers": REVIEWERS,
  "browser.projects": {
    projects: ROOTS.map((project): Servo.BrowserProject => {
      const own = { project, profile: "scene", bytes: 0, cache_bytes: 0 };
      if (project.endsWith("billing")) return {
        ...own, bytes: 212e6, cache_bytes: 128e6, cookies: ["northwind.example", "github.com", "grafana.northwind.example"],
        sites: [{ site: "staging.northwind.example", since: "2026-12-29T09:00:00Z" }, { site: "docs.northwind.example" }],
        config: [{ site: "admin.northwind.example", is_allowed: false, file: `${project}/.servo.json` }],
      };
      return project.endsWith("web") ? { ...own, bytes: 18e6, cache_bytes: 18e6 } : own;
    }),
  } satisfies Servo.BrowserProjects,
  usage: { sessions: 212, deleted: 0, unplaced: 0, rows: [used(12, 52.65), used(1, 25.19), used(0, 6.21)] } satisfies Servo.UsageReport,
};
