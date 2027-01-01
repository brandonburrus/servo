export type KeyRefusal = "bare" | "system" | "apps" | "other";

const HELD: [name: string, symbol: string, of: (it: Pressed) => boolean][] = [
  ["Ctrl", "⌃", (it) => it.ctrlKey], ["Alt", "⌥", (it) => it.altKey], ["Shift", "⇧", (it) => it.shiftKey], ["Cmd", "⌘", (it) => it.metaKey],
];
type Pressed = Pick<KeyboardEvent, "ctrlKey" | "altKey" | "shiftKey" | "metaKey" | "code">;
const KEYS: Record<string, string> = {
  ArrowUp: "↑", ArrowDown: "↓", ArrowLeft: "←", ArrowRight: "→", Enter: "↩", Escape: "⎋", Tab: "⇥", Backspace: "⌫",
  Minus: "-", Equal: "=", Comma: ",", Period: ".", Slash: "/", Backslash: "\\", Semicolon: ";", Quote: "'", Backquote: "`",
  BracketLeft: "[", BracketRight: "]",
};

/** The shortcut that the owner pressed, or `null` while they only hold keys such as `⌘`. */
export function keyOf(it: Pressed): string | null {
  if (/^(Control|Alt|Shift|Meta|Fn|CapsLock)/.test(it.code) || !it.code) return null;
  return [...HELD.filter(([, , of]) => of(it)).map(([name]) => name), it.code].join("+");
}
/** `key` with the symbols of Apple, in its order. */
export function drawnKey(key: string): string {
  const parts = key.split("+");
  const code = parts.pop()!;
  return HELD.filter(([name]) => parts.includes(name)).map(([, symbol]) => symbol).join("") + (KEYS[code] ?? code.replace(/^(Key|Digit)/, ""));
}
export const KEY_HINT = "Choose a shortcut that no other app of yours uses.";
export function whyNot(refusal: KeyRefusal, key: string): string {
  const drawn = drawnKey(key);
  switch (refusal) {
    case "bare": return "Add ⌃, ⌥ or ⌘ to it.";
    case "system": return `macOS already uses ${drawn}. Try another.`;
    case "apps": return `Other apps use ${drawn} themselves. Try one with two of ⌃, ⌥ and ⌘.`;
    case "other": return `macOS did not take ${drawn}. Try another.`;
  }
}
