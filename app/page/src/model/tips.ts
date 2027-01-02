import type { Conversation } from "./conversation";
import { hint } from "./keys";
import { keyed } from "./system";

interface Tip {
  /** In it `{Esc}` is a key, or what is typed. */
  says: string;
  /** The command that it is about. */
  needs?: string;
  /** What of the menus it is about, whose shortcut stands for `{key}`. */
  action?: string;
  /** It is about a project, which a chat has none of. */
  isOfProject?: boolean;
}

/** From the first steps to what few know. */
const TIPS: Tip[] = [
  { says: "Type {/} to see every command" },
  { says: "Say what you want and how you will know it is done" },
  { says: "Paste the error you see. It says more than a description" },
  { says: "New to this code? Ask Servo to explain it first", isOfProject: true },
  { says: "Type {@} to put a file in your message", isOfProject: true },
  { says: "Press {Esc} to stop Servo while it works" },
  { says: "State the goal, and let Servo find the steps" },
  { says: "Big task? Ask for a plan first, then say go" },
  { says: "End with a check, such as “then run the tests”", isOfProject: true },
  { says: "Start a line with {!} to run a command yourself" },
  { says: "Copy a screenshot and press {⌘V} to show it" },
  { says: "Press {key} to see what changed", action: "changes", isOfProject: true },
  { says: "While Servo works, {Return} {usual} and {⌘Return} {other}" },
  { says: "Point at an example: “write it like {@src/cart.rs}”", isOfProject: true },
  { says: "{/btw} asks a side question and leaves the conversation alone", needs: "btw" },
  { says: "Press {key} to find any session, file, command or setting", action: "search" },
  { says: "{/cost} shows where the money went", needs: "cost" },
  { says: "Click the context ring to see what fills it" },
  { says: "Point at one of your messages to undo what came after it", isOfProject: true },
];

const WAYS = { queue: "queues your message", steer: "steers it" };
/** How many new sessions had one. */
const COUNT = "tips";
const shown = new WeakMap<Conversation, Tip>();

/** The tip of the new session `at`, which keeps the one it has. The next new session has the next. */
export function tipOf(at: Conversation): { text: string; isKey: boolean }[] {
  const { commands } = at;
  const fits = (it: Tip) => (!it.action || !!hint(it.action)) && (!it.isOfProject || !at.isChat) && (!it.needs || !commands || commands.some((one) => one.name === it.needs));
  let tip = shown.get(at);
  if (!tip || !fits(tip)) {
    const count = Number(localStorage.getItem(COUNT)) || 0;
    const next = [...TIPS.keys()].map((by) => (count + by) % TIPS.length).find((n) => fits(TIPS[n]!))!;
    tip = TIPS[next]!;
    shown.set(at, tip);
    localStorage.setItem(COUNT, String(next + 1));
  }
  const ways = at.usualWay === "queue" ? [WAYS.queue, WAYS.steer] : [WAYS.steer, WAYS.queue];
  const says = tip.says.replace("{key}", `{${hint(tip.action ?? "")}}`).replace("{usual}", ways[0]!).replace("{other}", ways[1]!);
  return says.split(/[{}]/).map((text, n) => (n % 2 ? { text: keyed(text), isKey: true } : { text, isKey: false })).filter((it) => it.text);
}
