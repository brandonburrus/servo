import type * as Servo from "servo-protocol";
import logos from "../design/server-logos.json";
import { Problem, type Server } from "./server";

type Def = { [key: string]: Servo.JsonValue };
const isObject = (it: unknown): it is Def => typeof it === "object" && it !== null && !Array.isArray(it);
const textOf = (it: unknown) => (typeof it === "string" ? it : "");

/** A header or a variable. */
export interface Pair {
  name: string;
  value: string;
  isSecret: boolean;
  /** What Servo has there now, which stays while nothing else is typed. */
  was?: Servo.JsonValue;
}
/** What the form for a server holds. */
export interface ServerDraft {
  name: string;
  kind: "web" | "mac";
  url: string;
  isSse: boolean;
  isPlain: boolean;
  /** Whether the owner registered an app of their own for signing in. */
  hasOwnApp: boolean;
  clientId: string;
  clientSecret: Pair;
  scopes: string;
  port: string;
  headers: Pair[];
  command: string;
  args: string;
  folder: string;
  variables: Pair[];
  about: string;
  isEager: boolean;
  /** Seconds that a call may take. */
  wait: number;
  /** The definition that the draft began with, whose other fields stay. */
  old: Def;
}

const WAIT = 120;
export const NEW_SERVER: ServerDraft = {
  name: "", kind: "web", url: "", isSse: false, isPlain: false, hasOwnApp: false, clientId: "", clientSecret: { name: "client_secret", value: "", isSecret: true },
  scopes: "", port: "", headers: [], command: "", args: "", folder: "", variables: [], about: "", isEager: false, wait: WAIT, old: {},
};

/** The words of a command line, where quotes keep some together. */
export function wordsOf(line: string): string[] {
  return [...line.matchAll(/(?:"((?:\\.|[^"\\])*)"|'([^']*)'|((?:\\.|[^\s"'\\])+))+/g)].map(([whole]) =>
    whole.replace(/"((?:\\.|[^"\\])*)"|'([^']*)'|\\(.)/g, (_, double?: string, single?: string, one?: string) =>
      one ?? single ?? double!.replace(/\\(["\\])/g, "$1")));
}
export const lineOf = (words: string[]) => words.map((it) => (/^[^\s"'\\]+$/.test(it) ? it : `"${it.replace(/["\\]/g, "\\$&")}"`)).join(" ");

/** Whether Servo shows `value` with something hidden. */
const isHidden = (value: Servo.JsonValue) => isObject(value) || textOf(value).includes("[redacted");
const pairsOf = (all: unknown): Pair[] =>
  Object.entries(isObject(all) ? all : {}).map(([name, value]) => ({
    name, isSecret: isHidden(value), value: isHidden(value) ? "" : textOf(value), was: value,
  }));

export function draftOf(name: string, definition: unknown): ServerDraft {
  const it = isObject(definition) ? definition : {};
  const oauth = isObject(it.oauth) ? it.oauth : null;
  return {
    ...NEW_SERVER, name, old: it, kind: it.url === undefined ? "mac" : "web",
    url: textOf(it.url), isSse: it.type === "sse", isPlain: it.insecure === true, headers: pairsOf(it.headers),
    hasOwnApp: oauth !== null, clientId: textOf(oauth?.client_id),
    clientSecret: { ...NEW_SERVER.clientSecret, ...(oauth?.client_secret === undefined ? {} : { was: oauth.client_secret }) },
    scopes: Array.isArray(oauth?.scopes) ? oauth.scopes.join(" ") : "", port: oauth?.callback_port === undefined ? "" : String(oauth.callback_port),
    command: textOf(it.command), args: lineOf(Array.isArray(it.args) ? it.args.map(String) : []), folder: textOf(it.cwd), variables: pairsOf(it.env),
    about: textOf(it.description), isEager: it.start === "eager", wait: typeof it.timeout_s === "number" ? it.timeout_s : WAIT,
  };
}

/** What Servo keeps for one value. A secret goes to the keychain. */
const valueOf = ({ value, isSecret, was }: Pair): Servo.JsonValue => (was !== undefined && !value && isHidden(was) ? was : isSecret ? { given: value } : value);
const filled = (all: Pair[]) => Object.fromEntries(all.filter((it) => it.name.trim()).map((it) => [it.name.trim(), valueOf(it)]));

/** The entry of `mcp.servers` that `draft` stands for. */
export function definitionOf(draft: ServerDraft): Def {
  const { type: _, command, args, env, cwd, url, insecure, headers, oauth, description, start, timeout_s, ...others } = draft.old;
  const pairs = filled(draft.kind === "web" ? draft.headers : draft.variables);
  const hasPairs = Object.keys(pairs).length > 0;
  const shared = {
    ...others, ...(draft.about.trim() ? { description: draft.about.trim() } : {}), ...(draft.isEager ? { start: "eager" } : {}),
    ...(draft.wait === WAIT ? {} : { timeout_s: draft.wait }),
  };
  if (draft.kind === "mac") {
    const words = wordsOf(draft.args);
    return {
      command: draft.command.trim(), ...(words.length ? { args: words } : {}), ...(hasPairs ? { env: pairs } : {}),
      ...(draft.folder.trim() ? { cwd: draft.folder.trim() } : {}), ...shared,
    };
  }
  const scopes = draft.scopes.split(/[\s,]+/).filter(Boolean);
  const { clientSecret } = draft;
  const app = {
    client_id: draft.clientId.trim(), ...(clientSecret.value || clientSecret.was !== undefined ? { client_secret: valueOf(clientSecret) } : {}),
    ...(scopes.length ? { scopes } : {}), ...(draft.port.trim() ? { callback_port: Number(draft.port) } : {}),
  };
  return {
    type: draft.isSse ? "sse" : "http", url: draft.url.trim(), ...(draft.isPlain ? { insecure: true } : {}), ...(hasPairs ? { headers: pairs } : {}),
    ...(draft.hasOwnApp ? { oauth: app } : {}), ...shared,
  };
}

const SECRET = /key|token|secret|password|auth|credential/i;
/** What the instructions of a server give to paste, in the ways that other programs have it. `null` when it is none. */
export function pasted(text: string): ServerDraft | null {
  let it: unknown;
  try {
    it = JSON.parse(text);
  } catch {
    try {
      // Some show only the entry, without the braces around it.
      it = JSON.parse(`{${text.trim().replace(/,$/, "")}}`);
    } catch {
      return null;
    }
  }
  if (!isObject(it)) return null;
  const all = [it.mcpServers, it.servers, isObject(it.mcp) ? it.mcp.servers : undefined].find(isObject) ?? it;
  const isServer = (it: unknown): it is Def => isObject(it) && (typeof it.command === "string" || typeof it.url === "string");
  const [name, entry] = isServer(all) ? ["", all] : (Object.entries(all).find(([, it]) => isServer(it)) ?? []);
  if (!isServer(entry)) return null;
  const { type, transport, timeout, disabled, oauth, ...rest } = entry;
  const draft = draftOf((name ?? "").toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^[^a-z]+|-+$/g, "").slice(0, 28), {
    ...rest, ...(type === "sse" || transport === "sse" ? { type: "sse" } : {}),
    ...(isObject(oauth) ? { oauth: { ...oauth, client_id: oauth.client_id ?? oauth.clientId ?? "" } } : {}),
  });
  // A value that stands for one of the shell is none that has to be hidden.
  const secret = (it: Pair): Pair => ({ name: it.name, value: it.value, isSecret: SECRET.test(it.name) && !it.value.includes("${") });
  return { ...draft, old: {}, headers: draft.headers.map(secret), variables: draft.variables.map(secret) };
}

const LOGOS = Object.entries(logos as Record<string, { hosts: string[]; words: string[] }>);
/** Whose logo a server has, by where it is, or by the name of the program. `null` for one that the app does not know. */
export function logoOf(definition: unknown): string | null {
  if (!isObject(definition)) return null;
  if (typeof definition.url === "string") {
    let host: string;
    try {
      host = new URL(definition.url).hostname;
    } catch {
      return null;
    }
    return LOGOS.find(([, it]) => it.hosts.some((one) => host === one || host.endsWith(`.${one}`)))?.[0] ?? null;
  }
  // A folder on the way to the program says nothing of it.
  const parts = [textOf(definition.command), ...(Array.isArray(definition.args) ? definition.args.map(String) : [])].filter((it) => !it.startsWith("-"));
  const words = new Set(parts.map((it) => (/^[/~.]/.test(it) ? it.split("/").at(-1)! : it)).flatMap((it) => it.toLowerCase().split(/[^a-z0-9]+/)));
  return LOGOS.find(([, it]) => it.words.some((one) => words.has(one)))?.[0] ?? null;
}

/** Where a server is, in a line. */
export function placeOf(definition: unknown): string {
  if (!isObject(definition)) return "";
  if (typeof definition.url === "string") return definition.url.replace(/^https:\/\//, "").replace(/\/$/, "");
  return lineOf([textOf(definition.command), ...(Array.isArray(definition.args) ? definition.args.map(String) : [])]);
}

/** What is known of a server since the window was opened. */
export interface Looked {
  isBusy: boolean;
  checked: Servo.McpChecked | null;
  problem: Problem | null;
  /** The browser is open for signing in. */
  isSigningIn: boolean;
}
const UNSEEN: Looked = { isBusy: false, checked: null, problem: null, isSigningIn: false };

/** The MCP servers of the owner, and of each project that was asked about. */
export class OwnServers {
  private lists = new Map<string, Servo.McpServers>();
  private problems = new Map<string, Problem>();
  private looks = new Map<string, Looked>();
  private lastRead = new Map<string, number>();
  private reading = 0;

  /** `isOther` hears when sessions have something else now. */
  constructor(private readonly server: Server, private readonly open: (url: string) => void, private readonly isOther: () => void, private readonly changed: () => void) {}

  /** Those of the project at `root`, or the owner's for `null`. It is `null` until they were read. */
  of(root: string | null): Servo.McpServerInfo[] | null {
    return this.lists.get(root ?? "")?.servers.filter((it) => (it.scope === "project") === (root !== null) && it.state !== "overridden") ?? null;
  }
  find = (root: string | null, name: string) => this.of(root)?.find((it) => it.name === name) ?? null;
  warnings = (root: string | null): Servo.Warning[] => this.lists.get(root ?? "")?.warnings ?? [];
  problem = (root: string | null) => this.problems.get(root ?? "");
  looked = (root: string | null, name: string): Looked => this.looks.get(keyOf(root, name)) ?? UNSEEN;

  async read(root: string | null = null) {
    const at = root ?? "";
    const mine = (this.reading += 1);
    this.lastRead.set(at, mine);
    try {
      const all = await this.server.ask("mcp.list", inside(root));
      if (this.lastRead.get(at) !== mine) return;
      this.lists.set(at, all);
      this.problems.delete(at);
    } catch (error) {
      const problem = Problem.of(error);
      if (this.lastRead.get(at) !== mine || problem.code === "gone") return;
      this.problems.set(at, problem);
    }
    this.changed();
  }

  private sees(root: string | null, name: string, change: Partial<Looked>) {
    this.looks.set(keyOf(root, name), { ...this.looked(root, name), ...change });
    this.changed();
  }
  /** Do something with a server, and keep why it did not work. */
  private async does(root: string | null, name: string, run: () => Promise<Partial<Looked> | void>): Promise<boolean> {
    if (this.looked(root, name).isBusy) return false;
    this.sees(root, name, { isBusy: true, problem: null });
    try {
      const change = await run();
      this.sees(root, name, { ...change, isBusy: false });
      return true;
    } catch (error) {
      this.sees(root, name, { isBusy: false, isSigningIn: false, problem: Problem.of(error) });
      return false;
    }
  }

  /** Start the server and ask what it offers. That runs a program, so only when the owner clicked. */
  check = (root: string | null, name: string) =>
    this.does(root, name, async () => {
      const checked = await this.server.ask("mcp.check", { name, ...inside(root) });
      void this.read(root);
      return { checked };
    });
  /** The same for one that is not saved. */
  tries = (root: string | null, draft: ServerDraft) => this.server.ask("mcp.check", { name: draft.name.trim(), definition: definitionOf(draft), ...inside(root) });

  async save(root: string | null, draft: ServerDraft, old: Servo.McpServerInfo | null) {
    const name = draft.name.trim();
    // The list leaves out that it is off, and what is saved is the whole entry.
    const definition = { ...definitionOf(draft), ...(old?.state === "off" ? { disabled: true } : {}) };
    await this.server.ask("mcp.save", { name, definition, ...(old ? { replace: true } : {}), ...where(root) });
    this.looks.delete(keyOf(root, name));
    this.isOther();
    await this.read(root);
  }

  turn = (root: string | null, name: string, on: boolean) =>
    this.does(root, name, async () => {
      const key = `mcp.servers.${name}.disabled`;
      await (on ? this.server.ask("config.unset", { key, ...where(root) }) : this.server.ask("config.set", { key, value: true, ...where(root) }));
      this.isOther();
      await this.read(root);
    });

  remove = (root: string | null, name: string) =>
    this.does(root, name, async () => {
      const { warning } = await this.server.ask("mcp.remove", { name, ...where(root) });
      this.looks.delete(keyOf(root, name));
      this.isOther();
      await this.read(root);
      if (warning) this.problems.set(root ?? "", new Problem(warning.message, warning.hint, "warning"));
      return { checked: null };
    });

  /** The page for signing in opens in the browser, and `signedIn` hears of it. */
  signIn = (root: string | null, name: string) =>
    this.does(root, name, async () => {
      const { url } = await this.server.ask("mcp.sign_in", { name, ...inside(root) });
      this.signing = { root, name };
      this.open(url);
      return { isSigningIn: true };
    });
  private signing: { root: string | null; name: string } | null = null;
  cancel(root: string | null, name: string) {
    this.sees(root, name, { isSigningIn: false });
    void this.server.ask("mcp.cancel", { name }).catch(() => {});
  }
  signedIn({ name, problem }: Servo.McpSignedIn) {
    const root = this.signing?.name === name ? this.signing.root : null;
    // One that was cancelled has nothing to say.
    if (!this.looked(root, name).isSigningIn) return;
    this.sees(root, name, { isSigningIn: false, checked: null, problem: problem ? new Problem(problem.message, problem.hint) : null });
    if (!problem) this.isOther();
    void this.read(root);
  }
  signOut = (root: string | null, name: string) =>
    this.does(root, name, async () => {
      await this.server.ask("mcp.sign_out", { name, ...inside(root) });
      this.isOther();
      await this.read(root);
      return { checked: null };
    });

  /** The connection is gone, and with it every sign-in. */
  lost() {
    for (const [key, it] of this.looks) if (it.isSigningIn) this.looks.set(key, { ...it, isSigningIn: false });
  }
}
const keyOf = (root: string | null, name: string) => `${root ?? ""}\n${name}`;
const inside = (root: string | null) => (root === null ? {} : { cwd: root });
const where = (root: string | null) => (root === null ? {} : { cwd: root, scope: "project" });
