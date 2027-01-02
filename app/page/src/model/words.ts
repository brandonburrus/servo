import type * as Servo from "servo-protocol";

const two = (n: number) => String(n).padStart(2, "0");

/** A time that something took: `320ms`, `4.2s`, or `3m 05s`. */
export function took(ms: number): string {
  if (ms < 1000) return `${ms}ms`;
  if (ms < 60_000) return `${Math.floor(ms / 1000)}.${Math.floor((ms % 1000) / 100)}s`;
  return `${Math.floor(ms / 60_000)}m ${two(Math.floor((ms % 60_000) / 1000))}s`;
}

/** A time in whole seconds, for what still counts. */
export function clock(seconds: number): string {
  const s = Math.max(Math.floor(seconds), 0);
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m ${two(s % 60)}s`;
  return `${Math.floor(s / 3600)}h ${two(Math.floor((s % 3600) / 60))}m`;
}

/** How long ago, for a row of the sidebar. */
export function ago(at: number, now = Date.now()): string {
  const s = Math.floor((now - at) / 1000);
  if (s < 60) return "now";
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86_400) return `${Math.floor(s / 3600)}h`;
  if (s < 86_400 * 7) return `${Math.floor(s / 86_400)}d`;
  if (s < 86_400 * 365) return `${Math.floor(s / 86_400 / 7)}w`;
  return `${Math.floor(s / 86_400 / 365)}y`;
}

/** A cost in trillionths of a dollar, as Servo counts it. */
export function cost(units: number): string {
  const cent = 10_000_000_000;
  if (units > 0 && units < cent) return "<$0.01";
  const cents = Math.round(units / cent);
  return `$${Math.floor(cents / 100).toLocaleString("en-US")}.${two(cents % 100)}`;
}

const LANGUAGES: Record<string, string> = {
  bash: "Shell", sh: "Shell", shell: "Shell", zsh: "Shell", console: "Shell", js: "JavaScript",
  javascript: "JavaScript", jsx: "JSX", ts: "TypeScript", typescript: "TypeScript", tsx: "TSX",
  py: "Python", rs: "Rust", rb: "Ruby", cpp: "C++", "c++": "C++", cs: "C#", csharp: "C#",
  objc: "Objective-C", objectivec: "Objective-C", html: "HTML", css: "CSS", scss: "SCSS",
  json: "JSON", jsonc: "JSON", xml: "XML", yaml: "YAML", yml: "YAML", toml: "TOML", sql: "SQL",
  md: "Markdown", graphql: "GraphQL", php: "PHP", txt: "Text", ini: "INI", llvm: "LLVM",
  wasm: "WebAssembly", wat: "WebAssembly", wast: "WebAssembly", jsonl: "JSON Lines", ndjson: "JSON Lines", json5: "JSON", latex: "LaTeX", tex: "LaTeX", syslog: "Syslog", bibtex: "BibTeX", bib: "BibTeX", biblatex: "BibLaTeX", crontab: "Crontab",
  cron: "Crontab", hcl: "HCL", terraform: "Terraform", tf: "Terraform", tfvars: "Terraform", opentofu: "OpenTofu", nginx: "nginx", gitignore: "Git ignore", dockerignore: "Docker ignore", mime: "MIME", eml: "Email", rst: "reStructuredText",
  restructuredtext: "reStructuredText", asciidoc: "AsciiDoc", adoc: "AsciiDoc", matlab: "MATLAB", sol: "Solidity", gdscript: "GDScript", gd: "GDScript", sas: "SAS", plsql: "PL/SQL", "pl/sql": "PL/SQL", pgsql: "PostgreSQL", postgresql: "PostgreSQL",
  mysql: "MySQL", abap: "ABAP", apl: "APL", hx: "Haxe", fth: "Forth", dot: "Graphviz", graphviz: "Graphviz", gv: "Graphviz", plantuml: "PlantUML", puml: "PlantUML", uml: "PlantUML", mermaid: "Mermaid", mmd: "Mermaid", pem: "PEM", crt: "Certificate",
  pgp: "PGP", jwt: "JWT", env: ".env", dotenv: ".env", envrc: ".envrc", npmrc: ".npmrc", netrc: ".netrc", pgpass: ".pgpass", htpasswd: ".htpasswd", go: "Go", golang: "Go", http: "HTTP", csv: "CSV", tsv: "TSV", svg: "SVG", vbnet: "VB.NET", glsl: "GLSL",
  cmake: "CMake", fsharp: "F#", ocaml: "OCaml", powershell: "PowerShell", ps1: "PowerShell", haml: "Haml", vhdl: "VHDL", coffeescript: "CoffeeScript",
};

/** What a person calls the language that a fence names. */
export const language = (name: string) =>
  Object.hasOwn(LANGUAGES, name.toLowerCase()) ? LANGUAGES[name.toLowerCase()]! : capital(name);

/** Words that are not written like others in a name, since they are short for something or have a spelling of their own. */
const SPELLED: Record<string, string> = Object.fromEntries([
  ..."ADR AI API AWS CD CI CLI CSS CSV DB E2E FAQ GCP HTML HTTP ID JS JSON JWT LLM MCP PDF PR QA README RFC SDK SEO SQL SSH TS TUI UI URL UX XML YAML".split(" "),
  "APIs", "GitHub", "GitLab", "iOS", "JavaScript", "LaTeX", "macOS", "npm", "OAuth", "PRs", "TypeScript", "URLs",
].map((it) => [it.toLowerCase(), it]));
const SMALL = new Set("a an and as at by for from in of on or the to with".split(" "));
/** A name such as `review-the-pr` as a person writes it: Review the PR. */
export const titled = (name: string) => name.split(/[-_\s]+/).filter(Boolean)
  .map((it, n) => (Object.hasOwn(SPELLED, it) ? SPELLED[it]! : n && SMALL.has(it) ? it : capital(it))).join(" ");

export const capital = (text: string) => text.slice(0, 1).toUpperCase() + text.slice(1);

/** Programs, whose names stay as they are typed. */
const PROGRAMS = new Set(["cargo", "gh", "git", "node", "npm", "npx", "servo", "uv"]);
/**
 * A text of Servo's as it stands by itself in the app. Servo writes them for the middle of a line in the terminal, so they
 * begin small. What begins with a name, such as `gh`, `src/a.rs`, `macOS`, or `` `ls` ``, stays.
 */
export function sentence(text: string): string {
  const [word = ""] = /^\S+/.exec(text) ?? [];
  // `cd, pwd, ls` are commands.
  const isName = PROGRAMS.has(word) || /^[a-z]+, [a-z]+, /u.test(text) || !/^[a-z]+(['’-][a-z]+)*[.,:;!?)…]*$/.test(word);
  return isName ? text : capital(text);
}

/** What went wrong and what helps, as sentences in a line. */
export function told({ message, hint }: { message: string; hint?: string | null | undefined }): string {
  if (!hint) return message;
  return `${message}${/[.!?…]$/.test(message) ? "" : "."} ${hint}`;
}

/** A size as people read it. */
export function sized(bytes: number): string {
  if (bytes < 1e6) return `${Math.max(1, Math.round(bytes / 1000))} KB`;
  if (bytes < 1e9) return `${(bytes / 1e6).toFixed(bytes < 1e7 ? 1 : 0)} MB`;
  return `${(bytes / 1e9).toFixed(1)} GB`;
}

export type Kind =
  | "thought" | "command" | "job" | "question" | "skill" | "memory" | "mcp" | "agent" | "hook"
  | "browser" | "picture" | "download" | "new" | "edit" | "gone" | "files";

/** One part of the line that stands for folded blocks, such as `Ran 3 commands`. */
export interface Part {
  kind: Kind;
  text: string;
  /** The lines that came and went, for files that changed. */
  lines?: Servo.LineCounts;
}

/** What commands changed in files: whether all of them are new or gone, how many there are, and their lines. */
export interface Edit {
  kind: "new" | "edit" | "gone";
  files: number;
  counts: Servo.LineCounts;
}
const filesOf = (n: number) => (n === 1 ? "1 file" : `${n.toLocaleString("en-US")} files`);
/** Commands that were not allowed to run. */
export const refused = (n: number): Part => ({ kind: "command", text: n === 1 ? "1 command refused" : `${n} commands refused` });
export const edited = ({ kind, files, counts }: Edit): Part =>
  ({ kind, text: `${kind === "new" ? "Created" : kind === "gone" ? "Deleted" : "Changed"} ${filesOf(files)}`, lines: counts });

export function parts(counts: Servo.Counts): Part[] {
  const out: Part[] = [];
  const add = (
    kind: Kind, n: number | undefined, one: string, many: string, say: (what: string) => string,
  ) => {
    if (n) out.push({ kind, text: capital(say(n === 1 ? `1 ${one}` : `${n} ${many}`)) });
  };
  if (counts.thought_ms) out.push({ kind: "thought", text: `Thought for ${took(counts.thought_ms)}` });
  add("command", counts.commands, "command", "commands", (x) => `ran ${x}`);
  // `fetch` is a command too, so it has the icon of one.
  add("command", counts.web_pages, "web page", "web pages", (x) => `read ${x}`);
  if (counts.browser) out.push({ kind: "browser", text: `Used the browser${counts.browser === 1 ? "" : ` ${counts.browser} times`}` });
  add("picture", counts.pictures, "picture", "pictures", (x) => `took ${x}`);
  add("download", counts.downloads, "file", "files", (x) => `downloaded ${x}`);
  add("job", counts.jobs, "background job", "background jobs", (x) => `started ${x}`);
  add("question", counts.questions, "question", "questions", (x) => `asked ${x}`);
  add("skill", counts.skills, "skill", "skills", (x) => `loaded ${x}`);
  const kept = counts.memories ?? {};
  for (const [n, did] of [
    [kept.loaded, "loaded"], [kept.saved, "saved"], [kept.changed, "changed"],
    [kept.removed, "removed"], [kept.asked_to_save, "asked to save"],
    [kept.asked_to_change, "asked to change"], [kept.asked_to_remove, "asked to remove"],
  ] as const) {
    add("memory", n, "memory", "memories", (x) => `${did} ${x}`);
  }
  add("mcp", counts.mcp_calls, "MCP tool", "MCP tools", (x) => `called ${x}`);
  add("agent", counts.agents_started, "agent", "agents", (x) => `started ${x}`);
  add("agent", counts.agents_finished, "agent", "agents", (x) => `${x} completed`);
  return out;
}

/** The line that stands for folded blocks: `Thought for 4.2s, ran 3 commands`. */
export function folded(counts: Servo.Counts): string {
  return parts(counts).map((it, at) => (at === 0 ? it.text : it.text.slice(0, 1).toLowerCase() + it.text.slice(1))).join(", ");
}

/** How a turn ended: `Completed in 21s`. */
export function ended(turn: Servo.TurnEndBlock): string {
  const did =
    turn.reason === "completed" ? "Completed in"
    : turn.reason === "interrupted" || turn.reason === "stopped" ? "Stopped after"
    : "Failed after";
  const time = turn.took_ms;
  if (time == null) return did.split(" ")[0]!;
  return `${did} ${time < 1000 ? took(time) : clock(time / 1000)}`;
}

const NIGHT = [
  "Ready to start a midnight project?", "Up late. What are we building?",
  "Can’t sleep? Let’s fix something.", "One more commit before bed?",
];
const MORNING = [
  "Good morning. What are we building?", "What should today’s first commit be?",
  "Fresh start. What’s first?", "Coffee’s ready. What’s the plan?",
];
const AFTERNOON = [
  "Good afternoon. What are we working on?", "What do you want to finish today?",
  "Time for one more feature?",
];
const EVENING = [
  "Good evening. What are we working on?", "Got an evening project in mind?",
  "One more thing before you call it a day?",
];
const WEEKEND = [
  "Got a weekend project in mind?", "What are we building this weekend?",
  "No meetings today. What do you want to make?",
];
const ANY = [
  "What do you want to build today?", "What are we working on?",
  "Ready to start your next project?", "What should we make?", "What’s on your list?",
  "Where do we start?",
];
const BETWEEN = [
  "What’s next?", "Anything to change?", "Where to from here?", "What should we look at next?",
];
const MEANWHILE = ["Anything to add?", "Thought of something else?"];
const CHAT = ["What’s on your mind?", "Ask me anything", "What are you curious about?"];
const pickOf = (words: string[], pick: number) => words[Math.abs(pick) % words.length]!;

/** What a new conversation asks at `hour` of the day. */
export function opener(hour: number, isWeekend: boolean, pick: number): string {
  const time =
    hour >= 5 && hour < 12 ? MORNING
    : hour >= 12 && hour < 17 ? AFTERNOON
    : hour >= 17 && hour < 22 ? EVENING
    : NIGHT;
  // Late at night is itself on a weekend too.
  return pickOf([...(isWeekend && time !== NIGHT ? WEEKEND : time), ...ANY], pick);
}

/** What a new chat asks. */
export const curious = (pick: number) => pickOf(CHAT, pick);

export const nudge = (isWorking: boolean, pick: number) =>
  pickOf(isWorking ? MEANWHILE : BETWEEN, pick);

/** `XHigh` has two capitals, unlike its name in the config. */
export const effortName = (level: string) => (level === "xhigh" ? "XHigh" : capital(level));

/** The permission modes: their ID, name, and icon, and what each does. */
export const MODES = [
  ["all", "All", "shield-off", "Every command runs without a question, unless a rule asks."],
  ["auto", "Auto", "shield-check", "A second model checks each command. Safe ones run, and it asks you about risky ones."],
  ["manual", "Manual", "hand", "You are asked before any command that does more than read."],
] as const;

const hours = (at: Date) => at.toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" });
const dayOf = (at: Date) => new Date(at.getFullYear(), at.getMonth(), at.getDate()).getTime();
/** How many days `at` is after today, by the calendar. */
const daysTo = (at: Date, now: Date) => Math.round((dayOf(at) - dayOf(now)) / 86_400_000);
/** The year of a day is said once the day alone could be taken for another. */
export const needsYear = (days: number) => Math.abs(days) > 300;
const dated = (at: Date, now: Date) =>
  at.toLocaleDateString("en-US", { month: "short", day: "numeric", ...(needsYear(daysTo(at, now)) ? { year: "numeric" } : {}) });

/** When something was: `9:02 AM`, `Yesterday`, or `Dec 26`. */
export function moment(iso: string, now = new Date()): string {
  const at = new Date(iso);
  if (Number.isNaN(at.getTime())) return "";
  const days = daysTo(at, now);
  return days === 0 ? hours(at) : days === -1 ? "Yesterday" : dated(at, now);
}

/** The hour that something was, whatever the day: `9:02 AM`. */
export function hourOf(iso: string): string {
  const at = new Date(iso);
  return Number.isNaN(at.getTime()) ? "" : hours(at);
}
/** The day and the hour, for somebody who points at the hour: `Saturday, January 2 at 9:02 AM`. */
export function whenFully(iso: string, now = new Date()): string {
  const at = new Date(iso);
  if (Number.isNaN(at.getTime())) return "";
  return `${at.toLocaleDateString("en-US", { weekday: "long", month: "long", day: "numeric", ...(needsYear(daysTo(at, now)) ? { year: "numeric" } : {}) })} at ${hours(at)}`;
}
/** The day that something was, over what was said on it: `Today`, `Yesterday`, `Monday`, or `Dec 26`. */
export function dayLine(iso: string, now = new Date()): string {
  const at = new Date(iso);
  const days = daysTo(at, now);
  return days === 0 ? "Today" : days === -1 ? "Yesterday" : days < 0 && days > -7 ? at.toLocaleDateString("en-US", { weekday: "long" }) : dated(at, now);
}
/** Whether two times are on one day of this computer's calendar. */
export const isSameDay = (one: string, other: string) => dayOf(new Date(one)) === dayOf(new Date(other));

/** `text` with its times, such as `09:00`, as this app says them: `9:00 AM`. */
export const withHours = (text: string) =>
  text.replace(/\b([01]\d|2[0-3]):([0-5]\d)\b/gu, (_, hour: string, minute: string) => hours(new Date(2000, 0, 1, Number(hour), Number(minute))));

/** When something comes: `today at 9:00 AM`, `tomorrow at …`, `Monday at …`, or `Jan 12 at …`. */
export function coming(iso: string, now = new Date()): string {
  const at = new Date(iso);
  if (Number.isNaN(at.getTime())) return "";
  const days = daysTo(at, now);
  const day = days === 0 ? "today" : days === 1 ? "tomorrow" : days > 1 && days < 7 ? at.toLocaleDateString("en-US", { weekday: "long" }) : dated(at, now);
  return `${day} at ${hours(at)}`;
}

/** Text that has one thing on each line, as Markdown that keeps its lines. A line with only a check box is one of a list. */
export const lined = (text: string) =>
  text.replace(/^\[([ xX])\] (?=\S)/gmu, "- [$1] ").replace(/(?<!\n)\n(?!\n|- )/gu, "  \n");

/** A note of Servo's as Markdown that keeps its lines. A line after a list that is not indented ends the list. */
export const noted = (text: string) =>
  text.split(/(^ *```[^]*?(?:^ *```.*$|$(?![^])))/gmu).map((part, n) => (n % 2 ? part : lined(part.replace(/^( *(?:[-*+]|\d+[.)]) .*(?:\n +\S.*)*)\n(?=\S)(?![-*+] |\d+[.)] )/gmu, "$1\n\n")))).join("");

/** Whether `text` has every word of `typed` in it, in any order, as all that searches a list does. */
export function hasWords(text: string, typed: string): boolean {
  const all = text.toLowerCase();
  return typed.toLowerCase().split(/\s+/u).every((it) => all.includes(it));
}
