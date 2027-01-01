import type * as Servo from "servo-protocol";
import { ROOTS, ROWS } from "./scene-data";

const HOME = "/Users/sam/.servo";
const API = ROOTS.find((it) => it.endsWith("api")) ?? ROOTS[0]!;
const HASH = "0".repeat(64);

const agent = (name: string, description: string, more: Partial<Servo.DefinedAgent> = {}): Servo.AgentText => ({
  hash: HASH, instructions: "Read the diff first.\nReport only problems you can explain with a failing case.",
  agent: { name, description, editable: true, path: `${HOME}/agents/${name}.md`, scope: "user", ...more },
});
const AGENTS = [
  agent("fixer", "Fixes one failing test. Use when the cause is known.", { model: "anthropic/claude-sonnet-5-6", worktree: true, limits: { cost_micros: 2e6 } }),
  agent("reviewer", "Reviews a diff for bugs. Use after a change is complete.", { read_only: true }),
  agent("house-style", "Checks texts against the style guide.", { editable: false, path: "/Users/sam/.claude/agents/house-style.md" }),
];
const THEIRS = agent("test-writer", "Writes tests for one module. Use before a refactor.", { scope: "project", path: `${API}/.servo/agents/test-writer.md` });

const ABOUT: Servo.PackageAbout = {
  name: "release-helper", version: "1.4.0", from: "github.com/acme/agent-plugins", at: "main, b41c9e2", author: "acme", description: "Prepares a release, from the notes to the tag.",
  skills: ["release-notes", "changelog", "version-bump"].map((name) => ({ name: `release-helper:${name}` })), agents: [{ name: "release-checker" }],
  runs: [
    { command: "mcp-release-helper-release", line: "npx -y release-mcp@2.1.0", notes: ["with RELEASE_TOKEN=${RELEASE_TOKEN}"] },
    { line: "scripts/check-tag.sh", notes: ["a hook at PreToolUse"] },
  ],
  variables: [{ name: "RELEASE_TOKEN", in_environment: true, given: { environment: "RELEASE_TOKEN" } }],
  skipped: [{ what: "the PreToolUse hook for Edit|Write", why: "it is for tools that Servo does not have, so it would never run" }],
};
const PDF: Servo.PackageAbout = {
  name: "pdf-tools", version: "0.10.0", from: "github.com/acme/agent-plugins", at: "main, 7c1de04", skills: [{ name: "fill-form" }, { name: "join-pages" }], commands: [{ name: "pdf" }],
  runs: [
    { command: "mcp-pdf-tools-pdf", line: "npx -y pdf-mcp@latest", notes: ["This gets its code from the network when it starts, and no version is fixed, so what runs can change"] },
    { line: "python3 scripts/index.py --quiet", notes: ["a hook at Stop"] },
  ],
  variables: [{ name: "PDF_LICENSE_KEY", in_environment: true }, { name: "PDF_CACHE", has_default: true }], npm: Array.from({ length: 14 }, (_, n) => `package-${n}`),
};
const PACKAGES: Servo.PackageListing[] = [
  { about: ABOUT, state: "on", saved: 2e6, wait_days: 7, follows: true },
  { about: { ...PDF, version: "0.9.2", runs: PDF.runs!.slice(0, 1) }, state: "on", saved: 0, wait_days: 7, follows: true, update: { since: "2026-12-20", version: "0.10.0", waits: true } },
  { about: { name: "team-style", version: "2.0.1", from: "~/work/team-style", at: "", skills: [{ name: "style" }] }, state: "changed", saved: 0, wait_days: 7 },
];
const file = (path: string, added: number, removed: number): Servo.PackageFile => ({ file: { path, content: [null, null], counts: { added, removed } } as Servo.PackageFile["file"] });

const server = (name: string, definition: Servo.JsonValue, more: Partial<Servo.McpServerInfo> = {}): Servo.McpServerInfo => ({
  name, definition, scope: "user", state: "on", file: `${HOME}/config.json`, ...more,
});
const SERVERS = [
  server("github", { type: "http", url: "https://api.githubcopilot.com/mcp", description: "Issues, pull requests and code on GitHub", headers: { Authorization: { secret: "mcp-github" }, "X-Team": "api" } }, { signed_in: true }),
  server("linear", { type: "http", url: "https://mcp.linear.app/mcp" }),
  server("errors", { command: "npx", args: ["-y", "errors-mcp@1.2.0"], env: { STAGE: "production" } }, { state: "off" }),
  server("release-mcp", { command: "npx", args: ["-y", "release-mcp@2.1.0"] }, { package: "release-helper" }),
];
const PAYMENTS = server("payments", { command: "./tools/payments-mcp", args: ["--sandbox"] }, { scope: "project", state: "needs_approval", file: `${API}/.servo.json` });
const CHECKED: Servo.McpChecked = {
  state: "ready",
  tools: ["Reads one issue with its comments", "Finds code in every repository you can see", "Opens an issue", "Lists commits", "Lists pull requests", "Reads a file"]
    .map((description, n) => ({ name: ["get_issue", "search_code", "create_issue", "list_commits", "list_pull_requests", "get_file_contents"][n]!, description })),
  prompts: [{ name: "triage", title: "Triage an issue", description: "Type /triage in the message field" }, { name: "summary", title: "Summarize a pull request", description: "" }],
};

const MB = 1024 * 1024;
const part = (name: string, size: number, note = ""): Servo.StoragePart => ({ name, bytes: size * MB, note });
const STORAGE: Servo.StorageReport = {
  total: 1848 * MB, limit: 16 * 1024 * MB, next: "Next trim: 41 sessions unused for 30 days, about 380 MiB",
  parts: [part("snapshots", 300), part("checkpoints", 820), part("outputs", 402), part("jobs", 190), part("conversations", 96), part("temporary", 30), part("other", 10)],
  outside: [part("worktrees", 6349, "4 folders"), part("voice model", 640), part("logs", 12)],
  largest: ["rate", "bill", "night"].map((id) => ROWS.find((it) => it.id === id)!).map((it, n) => ({ id: it.id, title: it.title ?? null, bytes: [412, 186, 140][n]! * MB, removable: [380, 150, 0][n]! * MB, kept: n === 2, last_used: it.updated_at })),
};

/** What is the owner's own in the settings, in a browser: agents, Agent Plugins, MCP servers, and what the sessions take. */
export function owned(method: string, params: Record<string, unknown>): object | undefined {
  const isProject = params.cwd !== undefined;
  switch (method) {
    case "agents.list": return { agents: (isProject ? [THEIRS] : AGENTS).map((it) => it.agent) } satisfies Servo.DefinedAgents;
    case "agents.read": return [...AGENTS, THEIRS].find((it) => it.agent.path === params.path);
    case "packages.list": return { packages: PACKAGES } satisfies Servo.InstalledPackages;
    case "packages.find": return { kind: "one", seen: "1", about: { ...PDF, version: "0.9.2" } } satisfies Servo.PackageFinding;
    case "packages.find_update":
      if (params.name === "release-helper") return { kind: "current" } satisfies Servo.PackageUpdateFinding;
      return {
        kind: "ready", seen: "1", about: params.name === "pdf-tools" ? PDF : PACKAGES[2]!.about,
        difference: params.name === "pdf-tools"
          ? { before: PACKAGES[1]!.about, files: [file("hooks/hooks.json", 12, 0), file("scripts/index.py", 48, 3)] }
          : { before: { name: "team-style", from: "", at: "" }, restores: true, files: [file("skills/style/SKILL.md", 4, 9)] },
      } satisfies Servo.PackageUpdateFinding;
    case "mcp.list": return { servers: isProject ? [PAYMENTS] : SERVERS } satisfies Servo.McpServers;
    case "mcp.check": return params.name === "linear" ? ({ state: "needs_sign_in" } satisfies Servo.McpChecked) : CHECKED;
    case "storage": return STORAGE;
    case "storage.trim": return {
      total: 1468 * MB,
      freed: [{ id: ROWS[0]!.id, kinds: [{ kind: "checkpoints", bytes: 213 * MB }, { kind: "outputs", bytes: 118 * MB }, { kind: "jobs", bytes: 49 * MB }] }],
    } satisfies Servo.TrimReport;
    case "packages.approve": case "packages.set": case "packages.remove": case "agents.write": case "agents.delete": case "mcp.save": case "mcp.remove": case "sessions.keep": return {};
    default: return undefined;
  }
}
