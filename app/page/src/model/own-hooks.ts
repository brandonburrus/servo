import type { Json } from "./settings";

/** A hook as the config has it. */
export interface Handler {
  event: string;
  type: "command" | "http";
  command?: string;
  args?: string[];
  url?: string;
  headers?: Record<string, Json>;
  matcher?: string;
  timeout_s?: number;
}

/** When a hook can run, in words, with what it may do then, and what `matcher` is held against. */
export const EVENTS: { id: string; name: string; may: string; group: string; of?: string; hint?: string }[] = [
  { id: "user_message", name: "You send a message", may: "It can refuse the message, or tell Servo something", group: "Conversation", of: "Your message", hint: "deploy" },
  { id: "pre_turn_end", name: "Servo is about to finish", may: "It can send Servo back to work, and say why", group: "Conversation", of: "The reply" },
  { id: "turn_end", name: "A turn ended", may: "It can’t change anything", group: "Conversation", of: "How it ended", hint: "completed" },
  { id: "interrupt", name: "You stop a turn", may: "It can’t change anything", group: "Conversation" },
  { id: "tool_before", name: "A command is about to run", may: "It can refuse the command", group: "Commands" },
  { id: "tool_after", name: "A command ran", may: "It can tell Servo something", group: "Commands" },
  { id: "permission_request", name: "A command needs your approval", may: "It can allow or refuse it for you, once", group: "Commands" },
  { id: "session_start", name: "A session starts", may: "It can tell Servo something", group: "Sessions", of: "How it starts", hint: "startup|resume" },
  { id: "session_end", name: "A session ends", may: "It can’t change anything", group: "Sessions", of: "How it ended", hint: "completed" },
  { id: "headless", name: "A session has nobody to ask", may: "It can’t change anything", group: "Sessions" },
  { id: "instructions_loaded", name: "A file with instructions is read", may: "It can’t change anything", group: "Sessions", of: "The file", hint: "AGENTS\\.md$" },
  { id: "pre_compaction", name: "The conversation is about to be compacted", may: "It can stop that", group: "Sessions", of: "Who asked", hint: "manual|auto" },
  { id: "post_compaction", name: "The conversation was compacted", may: "It can’t change anything", group: "Sessions", of: "Who asked", hint: "manual|auto" },
  { id: "pre_model_switch", name: "The model is about to change", may: "It can stop that", group: "Sessions", of: "The new model", hint: "^anthropic/" },
  { id: "post_model_switch", name: "The model changed", may: "It can’t change anything", group: "Sessions", of: "The new model", hint: "^anthropic/" },
  { id: "worktree_create", name: "A worktree is about to be made", may: "It can stop that", group: "Worktrees and servers", of: "Its name" },
  { id: "worktree_remove", name: "A worktree is about to be removed", may: "It can stop that", group: "Worktrees and servers", of: "Its folder" },
  { id: "mcp_elicitation", name: "An MCP server asks you something", may: "It can refuse the question", group: "Worktrees and servers", of: "The server" },
  { id: "mcp_elicitation_result", name: "An MCP server got its answer", may: "It can’t change anything", group: "Worktrees and servers", of: "The server" },
];
export const eventOf = (id: string) => EVENTS.find((it) => it.id === id);

const QUOTED = /[\s"'\\]/;
/** A program with its arguments in one line, as it is typed. No shell reads it. */
export const lineOf = (it: Handler): string =>
  it.type === "http" ? (it.url ?? "") : [it.command ?? "", ...(it.args ?? [])].map((one) => (!one || QUOTED.test(one) ? `"${one.replace(/["\\]/g, "\\$&")}"` : one)).join(" ");
/** The words of `line`, or `null` while a quote is open. */
export function wordsOf(line: string): string[] | null {
  const words: string[] = [];
  let [word, quote, has] = ["", "", false];
  for (let at = 0; at < line.length; at += 1) {
    const it = line[at]!;
    if (it === "\\" && quote !== "'" && at + 1 < line.length) {
      word += line[(at += 1)]!;
      has = true;
    } else if (quote) {
      if (it === quote) quote = "";
      else word += it;
    } else if (it === '"' || it === "'") [quote, has] = [it, true];
    else if (/\s/.test(it)) {
      if (has) words.push(word);
      [word, has] = ["", false];
    } else [word, has] = [word + it, true];
  }
  if (quote) return null;
  return has ? [...words, word] : words;
}

/** Whether two are the same. Servo keeps the names in another order than the form writes them. */
export function isSame(one: Json, other: Json): boolean {
  if (one === null || other === null || typeof one !== "object" || typeof other !== "object") return one === other;
  const [a, b] = [one, other] as [Record<string, Json>, Record<string, Json>];
  const names = Object.keys(a);
  return Array.isArray(one) === Array.isArray(other) && names.length === Object.keys(b).length && names.every((it) => it in b && isSame(a[it]!, b[it]!));
}

/** What the form for a hook holds. */
export interface HookDraft { event: string; type: Handler["type"]; line: string; only: string; seconds: number }
export const NEW_HOOK: HookDraft = { event: "tool_before", type: "command", line: "", only: "", seconds: 30 };
export const draftOf = (it: Handler): HookDraft => ({ event: it.event, type: it.type, line: lineOf(it), only: it.matcher ?? "", seconds: it.timeout_s ?? 30 });
/** What goes into the config, or `null` while it isn't whole. What the form doesn't show stays as `old` has it. */
export function writtenOf(draft: HookDraft, old: Handler | null): Handler | null {
  const only = draft.only.trim();
  const both = { event: draft.event, type: draft.type, ...(only ? { matcher: only } : {}), ...(draft.seconds === 30 ? {} : { timeout_s: draft.seconds }) };
  if (draft.type === "http") {
    const url = draft.line.trim();
    if (!/^(https:\/\/[^\s/]|http:\/\/(localhost|127\.0\.0\.1|\[::1\])([:/]|$))/.test(url)) return null;
    return { ...both, url, ...(old?.headers ? { headers: old.headers } : {}) };
  }
  const [command, ...args] = wordsOf(draft.line) ?? [];
  // A path that isn't whole would mean something else in each folder.
  if (!command || (command.includes("/") && !command.startsWith("/"))) return null;
  return { ...both, command, ...(args.length ? { args } : {}) };
}
