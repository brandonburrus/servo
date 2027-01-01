// What an agent is held to, and what it asks the program.

import { InvalidAgentError } from "./errors.ts";

/** The model requests of one run where nothing else is said. */
const REQUESTS = 50;

/**
 * What one run may use before it ends. A run is one message and all that the model does for it.
 *
 * Whoever writes to an agent spends the money of whoever runs it.
 */
export interface Limits {
  /** Requests to the model, those of the agents below included. It is 50 when nothing is said. */
  requests?: number;
  /** Tokens, input and output together. */
  tokens?: number;
  /** Millionths of a US dollar. The prices of the model have to be known. */
  costMicros?: number;
  /** In milliseconds. */
  timeMs?: number;
}

/** Refuse what would be no limit at all, such as the number of a variable that is not set. */
export function checkLimits(agent: string, limits: Limits = {}): void {
  for (const [name, limit] of Object.entries(limits)) {
    if (limit !== undefined && !(Number.isSafeInteger(limit) && limit >= 0)) {
      throw new InvalidAgentError(`the limit ${name} of the agent ${agent} is no whole number: ${limit}`);
    }
  }
}

export function spendOf({ requests = REQUESTS, tokens, costMicros }: Limits) {
  return { requests, tokens, cost_micros: costMicros };
}

/** Something that the model wants to run and that is not decided yet. */
export interface Permission<Context = any> {
  /** The whole command line. */
  readonly line: string;
  /** What there is to know about it: the arguments of a tool that asks. */
  readonly about: readonly string[];
  /** What the session was given as its context. */
  readonly context: Context;
  /** Aborted once the answer does not count any more, as when the run is interrupted. */
  readonly signal: AbortSignal;
}

/** `true` runs it, this once. Anything else does not, and the model reads the reason. */
export type Decision = boolean | { refuse: string };

/** A question of the model's to whoever it talks to, from its `ask-user` command. */
export interface Question<Context = any> {
  /** What it asks. */
  readonly text: string;
  /** The answers it offers. None for one in the person's own words. */
  readonly choices: readonly string[];
  /** Whether more than one of the choices can be given. */
  readonly multiple: boolean;
  /** What the session was given as its context. */
  readonly context: Context;
  /** Aborted once the question is over, as when the run is interrupted. */
  readonly signal: AbortSignal;
}

/**
 * The answer to a {@link Question}: some of its choices, or the person's own words, also where there
 * are choices. Nothing, or an empty text, is no answer.
 */
export type Reply = string | readonly string[] | undefined | null | void;

/** How Servo is told an answer. */
export type WireReply =
  | "declined"
  | "unavailable"
  | { answered: string }
  | { answered_choices: { choices: string[]; context?: string } }
  | { answered_steps: (WireReply | null)[] };

/**
 * `reply` as Servo takes it for a question that offers `choices`. What does not fit there, as when a
 * person writes something else, is an answer in their own words.
 */
export function wireReply(reply: Reply, choices: readonly string[], multiple: boolean): WireReply {
  const given = typeof reply === "string" ? [reply] : [...new Set(reply ?? [])];
  const fits = given.length > 0 && given.every((one) => choices.includes(one));
  if (fits && (multiple || given.length === 1)) return { answered_choices: { choices: given } };
  const text = given.join(", ");
  if (!text.trim()) return "declined";
  if (choices.length === 0) return { answered: text };
  return { answered_choices: { choices: [], context: text } };
}

/** The answer to questions that were asked together, from that to each. */
export function together(replies: WireReply[]): WireReply {
  const answers = replies.map((reply) => (typeof reply === "string" ? null : reply));
  if (answers.some((answer) => answer !== null)) return { answered_steps: answers };
  return replies.includes("declined") ? "declined" : "unavailable";
}

export interface Handlers {
  onPermission?: ((asked: Permission) => Decision | Promise<Decision>) | undefined;
  onQuestion?: ((asked: Question) => Reply | Promise<Reply>) | undefined;
}
