import type * as Servo from "servo-protocol";
import type { Question } from "./ask";
import { spelled } from "./seen";

/** A reply that one of several questions can have. */
type Reply = Extract<Servo.QuestionReply, { answered: string } | { answered_choices: unknown }>;

/** Where the owner is in several questions, and what they answered. Nothing of it is sent before the last step. */
export interface Steps {
  /** The question in view, or their number for the summary. */
  at: number;
  replies: (Reply | null)[];
}

export const begun = (questions: Question[]): Steps => ({ at: 0, replies: questions.map(() => null) });

/** `it` with an answer to the question in view, or without one, and the next step in view. */
export function answered(it: Steps, reply: Reply | null): Steps {
  return { ...it, at: Math.min(it.at + 1, it.replies.length), replies: it.replies.map((one, n) => (n === it.at ? reply : one)) };
}

/** What is said of an answer in the summary, or nothing where there is none. */
export function saidIn(reply: Reply | null): string | null {
  if (!reply) return null;
  if ("answered" in reply) return spelled(reply.answered);
  const { choices, context } = reply.answered_choices;
  return [choices.map(spelled).join(", "), context ? spelled(context) : ""].filter(Boolean).join(". ");
}

/** The choices that `reply` has. */
export const chosenIn = (reply: Reply | null): string[] => (reply && "answered_choices" in reply ? reply.answered_choices.choices : []);
/** The owner's own words in `reply`. */
export const wordsIn = (reply: Reply | null): string | null =>
  !reply ? null : "answered" in reply ? reply.answered : (reply.answered_choices.context ?? null);

/** The reply to `question` with the owner's own words, and with what they had chosen in `last`. Without either it is none. */
export const inWords = (question: Question, text: string, last: Reply | null = null): Reply | null => {
  const choices = last && "answered_choices" in last ? last.answered_choices.choices : [];
  if (choices.length) return { answered_choices: { choices, context: text || null } };
  return text ? plainly(question, text) : null;
};
const plainly = (question: Question, text: string): Reply =>
  question.choices.length ? { answered_choices: { choices: [], context: text } } : { answered: text };

/** The text of a preview, and the language to color it in, when all of it is one block of code. The same as `preview_of` of the SDK. */
export function previewOf(preview: string): { text: string; language: string | null } {
  const whole = { text: preview, language: null };
  const [first, ...body] = preview.trim().split("\n");
  const fence = /^`{3,}/.exec(first!)?.[0];
  const last = body.pop();
  if (!fence || last?.trimEnd() !== fence || first!.slice(fence.length).includes("`") || body.some((line) => line.trimStart().startsWith(fence))) return whole;
  return { text: body.join("\n"), language: first!.slice(fence.length).trim().split(/\s+/)[0] || null };
}

/** Whether `preview`, which is Markdown, is more than one block of code. A diagram is. */
export function isWritten(preview: string): boolean {
  const { text, language } = previewOf(preview);
  return language?.toLowerCase() === "mermaid" || text === preview;
}
