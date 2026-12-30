import { Misused } from "./step";

/** A key as the developer protocol wants it. */
export interface Key {
  key: string;
  code: string;
  windowsVirtualKeyCode: number;
  /** What it writes, when nothing else is held. */
  text?: string;
}
export interface Pressed extends Key {
  modifiers: number;
  /** What macOS does with it in a field, which no menu does for a key that comes this way. */
  commands?: string[];
}

const NAMED: Record<string, [code: string, number: number, text?: string]> = {
  Enter: ["Enter", 13, "\r"], Tab: ["Tab", 9], Escape: ["Escape", 27], Backspace: ["Backspace", 8], Delete: ["Delete", 46],
  Insert: ["Insert", 45], Home: ["Home", 36], End: ["End", 35], PageUp: ["PageUp", 33], PageDown: ["PageDown", 34],
  ArrowLeft: ["ArrowLeft", 37], ArrowUp: ["ArrowUp", 38], ArrowRight: ["ArrowRight", 39], ArrowDown: ["ArrowDown", 40],
  Space: ["Space", 32, " "],
  ...Object.fromEntries(Array.from({ length: 12 }, (_, at) => [`F${at + 1}`, [`F${at + 1}`, 112 + at]])),
};
/** The keys of a US keyboard that are neither letters nor digits, alone and with Shift. */
const SIGNS: [string, string, number][] = [
  ["-_", "Minus", 189], ["=+", "Equal", 187], ["[{", "BracketLeft", 219], ["]}", "BracketRight", 221], ["\\|", "Backslash", 220],
  [";:", "Semicolon", 186], ["'\"", "Quote", 222], [",<", "Comma", 188], [".>", "Period", 190], ["/?", "Slash", 191], ["`~", "Backquote", 192],
];
const OVER_DIGITS = ")!@#$%^&*(";
const MODIFIERS: Record<string, number> = { Alt: 1, Option: 1, Control: 2, Ctrl: 2, Meta: 4, Cmd: 4, Command: 4, Shift: 8 };
const SHIFT = 8;

/** The key that writes `text`, or nothing when no key of the keyboard does. */
export function keyFor(text: string): Pressed | null {
  if (text === "\n") return { ...named("Enter")!, modifiers: 0 };
  if (text === "\t") return { ...named("Tab")!, modifiers: 0 };
  if (text === " ") return { ...named("Space")!, modifiers: 0 };
  if (/^[a-z]$/i.test(text)) {
    const upper = text.toUpperCase();
    return { key: text, code: `Key${upper}`, windowsVirtualKeyCode: upper.charCodeAt(0), text, modifiers: text === upper ? SHIFT : 0 };
  }
  const digit = /^\d$/.test(text) ? Number(text) : text.length === 1 ? OVER_DIGITS.indexOf(text) : -1;
  if (digit >= 0) {
    return { key: text, code: `Digit${digit}`, windowsVirtualKeyCode: 48 + digit, text, modifiers: /\d/.test(text) ? 0 : SHIFT };
  }
  const sign = text.length === 1 && SIGNS.find(([both]) => both.includes(text));
  if (!sign) return null;
  return { key: text, code: sign[1], windowsVirtualKeyCode: sign[2], text, modifiers: sign[0].indexOf(text) ? SHIFT : 0 };
}

function named(name: string): Key | null {
  const own = Object.hasOwn(NAMED, name) ? NAMED[name] : undefined;
  if (!own) return null;
  const [code, windowsVirtualKeyCode, text] = own;
  return { key: name === "Space" ? " " : name, code, windowsVirtualKeyCode, text };
}

/** A key such as `Enter`, `Escape`, or `Control+A`. */
export function pressed(spelled: string): Pressed {
  // The last sign can be a plus itself, as in `Control++`.
  const [, held = "", last = ""] = /^((?:[^+]+\+)*)([\s\S]+)$/.exec(spelled) ?? [];
  let modifiers = 0;
  for (const name of held.split("+").filter(Boolean)) {
    if (!Object.hasOwn(MODIFIERS, name)) throw new Misused(`there is no key \`${name}\` to hold`);
    modifiers |= MODIFIERS[name]!;
  }
  const plain = named(last) ?? keyFor(last);
  if (!plain) throw new Misused(`there is no key \`${last}\`. Use \`browser type\` for text`);
  const all = modifiers | ("modifiers" in plain ? (plain as Pressed).modifiers : 0);
  const it: Pressed = { ...plain, modifiers: all };
  const isShortcut = (modifiers & ~SHIFT) !== 0;
  if (isShortcut) delete it.text;
  if (modifiers & (2 | 4)) {
    const commands = { KeyA: ["selectAll"], KeyZ: [modifiers & SHIFT ? "redo" : "undo"] }[it.code];
    if (commands) it.commands = commands;
  }
  return it;
}

/** Whether it copies, cuts, or pastes. The clipboard is the owner's. */
export function isOfClipboard({ code, modifiers }: Pressed): boolean {
  if (code === "Insert") return (modifiers & (2 | 4 | SHIFT)) !== 0;
  if (code === "Delete") return (modifiers & SHIFT) !== 0;
  return (modifiers & (2 | 4)) !== 0 && ["KeyC", "KeyX", "KeyV"].includes(code);
}
