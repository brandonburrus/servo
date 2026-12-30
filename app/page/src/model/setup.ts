import type * as Servo from "servo-protocol";
import { Problem, type Server } from "./server";
import { Store } from "./store";

/** The APIs that a server at an address of the owner's can speak. */
export const APIS = [
  ["chat_completions", "OpenAI Chat Completions, which most providers speak"],
  ["messages", "Anthropic Messages"],
  ["responses", "OpenAI Responses"],
  ["generate_content", "Google Generate Content"],
  ["interactions", "Google Interactions"],
] as const;

/** How many providers are shown before one is searched for. */
const FIRST = 8;
/** A key that is shorter is still being typed. */
const LEAST_KEY = 8;
/** How long nothing is typed before a key is tried. */
const REST = 700;

export type Chosen = Servo.ProviderChoice & {
  /** The owner typed where it is. */
  isTyped?: boolean;
};

/** Where the key comes from. */
export type KeyWay = "shell" | "paste" | "variable" | "none";

export type Check =
  | { is: "none" }
  | { is: "asking" }
  | { is: "good"; note?: string | null | undefined }
  /** The owner goes on without an answer. */
  | { is: "skipped" }
  | { is: "bad"; problem: Problem };

/** Who checks commands: a model, none and the owner is asked, or none and nobody is. */
export type Checker = { model: string } | "manual" | "all";

export const isReady = (it: Servo.ProviderChoice) => !!it.running || !!it.key_env_set?.length;
const asksKey = (it: Chosen) => !it.local && !it.signs_in;

/** What is offered: those that are ready first, or else all that match what is searched for. */
export function offered(all: Servo.ProviderChoice[], search: string): Servo.ProviderChoice[] {
  const wanted = search.trim().toLowerCase();
  // It only decides whether commands may run, so no session can start on it.
  const models = all.filter((it) => it.preset !== "typesafe");
  if (wanted) return models.filter((it) => `${it.title} ${it.name}`.toLowerCase().includes(wanted)).slice(0, 40);
  const known = models.filter((it) => !it.untested);
  return [...known.filter(isReady), ...known.filter((it) => !isReady(it))].slice(0, FIRST);
}

/** The first `${NAME}` of an address. */
export const blankOf = (url: string) => /\$\{([^}]*)\}/.exec(url)?.[1] ?? null;
/** It is part of a host or a path, and must not become another one. */
export const fits = (value: string) => /^[A-Za-z0-9._-]+$/.test(value);

/** The host of an address that a provider can be at. */
export function hostOf(url: string): string | null {
  if (!/^https?:\/\/\S+$/.test(url)) return null;
  try {
    return new URL(url).hostname || null;
  } catch {
    return null;
  }
}

/** What a provider at `url` could be called: `example` of `api.example.com`, with a number when that is taken. */
export function freeName(url: string, taken: string[]): string {
  const host = hostOf(url) ?? "";
  const isAddress = /^[\d.]+$|^\[/.test(host) || host === "localhost";
  const part = isAddress ? "local" : (host.split(".").at(-2) ?? host);
  const base = part.replace(/[^A-Za-z0-9_-]/g, "") || "provider";
  let name = base;
  for (let n = 2; taken.includes(name); n += 1) name = `${base}-${n}`;
  return name;
}

/** The tokens that the checker of a short session is sent, and those of a long one. Then those of its answer. */
const SHORT = 3_500;
const LONG = 24_000;
const ANSWER = 150;

/** An amount in millionths of a dollar, as one says it: `4¢`, `$1.70`, `$10`. */
export function money(micros: number): string {
  const cents = Math.max(1, Math.round(micros / 10_000));
  if (cents < 100) return `${cents}¢`;
  return cents < 500 ? `$${(cents / 100).toFixed(2)}` : `$${Math.round(cents / 100)}`;
}

export function costOfChecks(price: Servo.OfferedPrice | null | undefined): string {
  if (!price) return "";
  const of = (tokens: number) => ((tokens * price.input_micros + ANSWER * price.output_micros) * 100) / 1e6;
  const [low, high] = [of(SHORT), of(LONG)];
  if (!high) return "Free";
  return money(low) === money(high) ? `About ${money(low)}` : `About ${money(low)} to ${money(high)}`;
}

/** `a`, `a and b`, or `a, b and c`. */
const listed = (names: string[]) =>
  names.length < 2 ? (names[0] ?? "") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;

export function checkerNote(it: Servo.ReviewerChoice, isMain: boolean): string {
  const isHere = !it.receives?.length;
  const time =
    isHere ? "on this computer" : it.decides ? "up to a second for each check"
    : isMain ? "a few seconds for each check" : "a second or two for each check";
  const what = isMain ? "Your main model, " : it.decides ? "Made for this, " : "";
  return (what + time).replace(/^./, (first) => first.toUpperCase());
}

/** Who gets the commands that gets none today, and through whom. */
export const receivers = (it: Servo.ReviewerChoice) => ({
  names: listed(it.new_to ?? []),
  through: (it.receives?.length ?? 0) > 1 ? `${it.receives![0]} passes them on to ${listed(it.receives!.slice(1))}.` : "",
});

export const idOf = (model: string) => model.split("/").slice(1).join("/");

/** A key, from where the owner has it, and whether the provider takes it. */
export class Key extends Store {
  way: KeyWay;
  /** The variable of the shell that is used. */
  from: string | undefined;
  /** What was pasted. It is never written to a file or shown. */
  pasted = "";
  variable = "";
  check: Check = { is: "none" };
  private timer: ReturnType<typeof setTimeout> | undefined;
  private turn = 0;

  constructor(
    /** The variables of the shell that hold one. */
    readonly found: string[],
    readonly keepsKeys: boolean,
    /** Try the key. It gives back what is to be said of it. `isCurrent` turns false when another is tried. */
    private readonly tries: (key: Servo.SetupKey, isCurrent: () => boolean) => Promise<string | null | undefined>,
    /** Whether a key is tried as soon as it is there. */
    private readonly isEager = true,
    way?: KeyWay,
  ) {
    super();
    this.from = found[0];
    this.way = way ?? (found.length ? "shell" : keepsKeys ? "paste" : "variable");
  }

  get value(): Servo.SetupKey | null {
    const pasted = this.pasted.trim();
    const variable = this.variable.trim().replace(/^\$/, "");
    if (this.way === "none") return "none";
    if (this.way === "shell") return this.from ? { env: this.from } : null;
    if (this.way === "paste") return pasted.length < LEAST_KEY ? null : { given: pasted };
    return variable ? { env: variable } : null;
  }

  use(way: KeyWay, from = this.from) {
    if (way === this.way && from === this.from) return;
    this.way = way;
    this.from = from;
    this.pasted = "";
    this.edited(0);
  }
  paste(key: string, isWhole = false) {
    this.pasted = key;
    this.edited(isWhole ? 0 : REST);
  }
  names(variable: string) {
    this.variable = variable;
    this.edited(REST);
  }

  private edited(wait: number) {
    this.stop();
    this.stands({ is: "none" });
    if (this.isEager && this.value) this.timer = setTimeout(() => void this.try(), wait);
  }

  /** What is on its way is not waited for. */
  stop() {
    clearTimeout(this.timer);
    this.turn += 1;
  }

  /** Whether it was taken. */
  async try(): Promise<boolean> {
    const { value } = this;
    if (!value) return false;
    this.stop();
    const mine = this.turn;
    this.stands({ is: "asking" });
    try {
      const note = await this.tries(value, () => mine === this.turn);
      if (mine !== this.turn) return false;
      this.stands({ is: "good", note });
      return true;
    } catch (error) {
      if (mine === this.turn) this.stands({ is: "bad", problem: Problem.of(error) });
      return false;
    }
  }

  skip() {
    this.stop();
    this.stands({ is: "skipped" });
  }

  private stands(check: Check) {
    this.check = check;
    this.changed();
  }
}

/** A provider that is being added, from its choice to the models that check commands. */
export class Setup extends Store {
  choices: Servo.ProviderChoices | null = null;
  taken: string[] = [];
  /** No model is set up, so one has to be chosen with the provider. */
  isFirst = false;
  problem: Problem | null = null;

  at: Chosen | null = null;
  /** The address has blanks, or the owner has not agreed to it yet. */
  hasAddress = false;
  key: Key | null = null;
  models: Servo.OfferedModel[] = [];
  model = "";

  /** `null` while it is asked. Empty when there is nothing to choose. */
  checkers: Servo.ReviewerChoice[] | null = null;
  checker: Checker | null = null;
  /** The key of a provider that only checks commands. */
  checkerKey: Key | null = null;

  isAdding = false;
  /** The provider is there, and the one that checks commands is not. */
  isHalf = false;
  private isDone = false;
  private turn = 0;
  /** The key that the chosen checker needs is one of these, so that it is typed once. */
  private checkerKeys = new Map<string, Key>();
  private keepsKeys = true;

  constructor(readonly server: Server) {
    super();
  }

  async load() {
    this.problem = null;
    this.changed();
    try {
      const [choices, list] = await Promise.all([
        this.server.again("providers.presets", {}), this.server.again("providers.list", {}),
      ]);
      this.choices = choices;
      this.keepsKeys = choices.keeps_keys;
      this.taken = [...list.providers, ...choices.providers].map((it) => it.name);
      this.isFirst = list.needs_setup;
    } catch (error) {
      this.problem = Problem.of(error);
    }
    this.changed();
  }

  choose(choice: Chosen) {
    this.leave();
    this.at = { ...choice };
    this.hasAddress = !choice.untested;
    if (this.hasAddress) this.asks();
    this.changed();
  }

  /** Back to all of them. */
  leave() {
    this.key?.stop();
    this.at = null;
    this.key = null;
    this.models = [];
    this.model = "";
    this.problem = null;
    this.changed();
  }

  /** Fill in what the catalog leaves open: the whole address, or the first blank of it. */
  fill(value: string) {
    const { at } = this;
    if (!at) return;
    const blank = this.missing;
    if (blank === "") at.base_url = value.trim();
    else if (blank) {
      at.base_url = at.base_url.replace(`\${${blank}}`, () => value.trim());
      // It has gone into the address, so it is not what holds the key.
      const others = (all?: string[]) => (all ?? []).filter((it) => it !== blank);
      this.at = { ...at, key_env: others(at.key_env), key_env_set: others(at.key_env_set) };
    }
    this.changed();
  }
  /** The name of the blank, empty for the whole address, and `null` when nothing is missing. */
  get missing(): string | null {
    const url = this.at?.base_url ?? "";
    return !url || url.startsWith("${") ? "" : blankOf(url);
  }
  agrees() {
    this.hasAddress = true;
    this.asks();
    this.changed();
  }

  /** A server at an address that the owner typed. One that is listed has all of it settled. */
  other(url: string, api: string, name: string) {
    const bare = (it: string) => it.trim().replace(/\/+$/, "");
    const known = this.choices?.providers.find((it) => it.preset && bare(it.base_url) === bare(url));
    this.choose(known ?? { name, title: name, base_url: url.trim(), api, isTyped: true });
  }

  private asks() {
    const at = this.at!;
    this.key = new Key(
      at.key_env_set ?? [], this.keepsKeys, (key, isCurrent) => this.checks(key, isCurrent), true,
      asksKey(at) ? undefined : "none",
    );
    this.key.subscribe(() => this.changed());
    if (this.key.value) void this.key.try();
  }
  get needsKey() {
    return !!this.at && asksKey(this.at);
  }
  /** Only a server of the owner's own may want none, and only over this API. */
  get mayBeKeyless() {
    return !!this.at?.isTyped && this.at.api === APIS[0][0];
  }

  private async checks(key: Servo.SetupKey, isCurrent: () => boolean) {
    this.models = [];
    this.model = "";
    this.changed();
    const { models, note } = await this.server.ask("providers.check", this.setup(key));
    if (!isCurrent()) return null;
    this.models = models;
    this.model = this.first[0]?.id ?? "";
    this.changed();
    return note;
  }

  /** The models to show before one is searched for. */
  get first(): Servo.OfferedModel[] {
    const can = this.models.filter((it) => !it.unusable);
    const featured = can.filter((it) => it.featured);
    return featured.length ? featured : can.slice(0, 6);
  }

  picks(model: string) {
    this.model = model;
    this.changed();
  }

  /** What Servo is to add, as far as it is chosen. */
  private setup(key: Servo.SetupKey): Servo.ProviderSetup {
    const at = this.at!;
    // A server that wants no key is set up as the built-in one without any.
    const isBare = !!at.isTyped && key === "none";
    return {
      name: at.name,
      ...(isBare ? { preset: "llamacpp" } : at.preset ? { preset: at.preset } : { api: at.api ?? null }),
      ...(at.preset ? {} : { base_url: at.base_url }), key,
      ...(this.model.trim() ? { default_model: this.model.trim() } : {}),
    };
  }
  private get whole(): Servo.ProviderSetup {
    return this.setup(this.key?.value ?? "none");
  }

  get isAnswered() {
    const is = this.key?.check.is;
    return is === "good" || is === "skipped";
  }

  // Who checks commands

  async asksCheckers() {
    const mine = (this.turn += 1);
    this.checkers = null;
    this.checker = null;
    this.changed();
    // Without a choice, a session does what it does for whoever made none.
    const found = await this.server.ask("providers.reviewers", { setup: this.whole }).catch(() => null);
    if (mine !== this.turn) return;
    this.checkers = found?.choices ?? [];
    const first = this.checkers.find((it) => it.fallback) ?? this.checkers.find((it) => !it.new_to?.length);
    if (first) this.checker = { model: first.model };
    else if (this.checkers.length) this.checker = "manual";
    this.changed();
  }

  get main() {
    return `${this.at?.name}/${this.model.trim()}`;
  }
  /** The chosen one, when it is among those that are offered. */
  get offeredChecker(): Servo.ReviewerChoice | null {
    const { checker } = this;
    return (typeof checker === "object" && this.checkers?.find((it) => it.model === checker?.model)) || null;
  }

  checksWith(checker: Checker) {
    this.checkerKey?.stop();
    this.checker = checker;
    const own = this.offeredChecker?.setup;
    this.checkerKey = null;
    if (own) {
      const known = this.checkerKeys.get(own.name);
      this.checkerKey = known ?? new Key(own.key_env_set ?? [], this.keepsKeys, async (key) => {
        const { note } = await this.server.ask("providers.check", { name: own.name, preset: own.preset ?? null, key });
        return note;
      }, false);
      if (!known) this.checkerKey.subscribe(() => this.changed());
      this.checkerKeys.set(own.name, this.checkerKey);
    }
    this.changed();
  }
  /** The provider is added. The one that only checks commands is left out. */
  goesWithout() {
    this.isHalf = false;
    this.isDone = true;
    this.changed();
  }
  get lacksKey() {
    return !!this.checkerKey && !this.checkerKey.value;
  }

  // Adding

  /** Write all of it. It gives back whether it is done, and `problem` says why not. */
  async add(): Promise<boolean> {
    if (this.isDone) return true;
    if (this.isAdding || !this.at) return false;
    this.isAdding = true;
    this.problem = null;
    this.changed();
    try {
      const { checker, checkerKey } = this;
      const own = this.offeredChecker?.setup;
      // Its key is tried before anything is written.
      if (own && checkerKey && checkerKey.check.is !== "good" && !(await checkerKey.try())) return false;
      if (!this.isHalf) {
        const by = typeof checker === "object" && checker ? checker.model : null;
        await this.server.ask("providers.add", {
          ...this.whole,
          ...(checker ? { permissions: by ? "auto" : (checker as "manual" | "all") } : {}),
          ...(by && !own && !this.offeredChecker?.fallback ? { reviewer: idOf(by) } : {}),
        });
      }
      if (own && checkerKey) {
        this.isHalf = true;
        await this.server.ask("providers.add", {
          name: own.name, preset: own.preset ?? null, key: checkerKey.value!, reviewer: idOf(this.offeredChecker!.model),
        });
        this.isHalf = false;
      }
      this.isDone = true;
      return true;
    } catch (error) {
      this.problem = Problem.of(error);
      return false;
    } finally {
      this.isAdding = false;
      this.changed();
    }
  }
}
