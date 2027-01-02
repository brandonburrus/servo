export type KeyRefusal = "bare" | "system" | "apps" | "other";

const HELD: [name: string, symbol: string, of: (it: Pressed) => boolean][] = [
  ["Ctrl", "⌃", (it) => it.ctrlKey], ["Alt", "⌥", (it) => it.altKey], ["Shift", "⇧", (it) => it.shiftKey], ["Cmd", "⌘", (it) => it.metaKey],
];
export type Pressed = Pick<KeyboardEvent, "ctrlKey" | "altKey" | "shiftKey" | "metaKey" | "code">;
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
/** What the menus of macOS can take, by the names that `muda` has for them. */
const IN_MENUS = /^(Key[A-Z]|Digit\d|F([1-9]|1\d|2[0-4])|Arrow(Up|Down|Left|Right)|Minus|Equal|Comma|Period|Slash|Backslash|Semicolon|Quote|Backquote|Bracket(Left|Right)|Enter|Tab|Space|Backspace|Delete|Home|End|Page(Up|Down))$/;
/**
 * The same for the menus, or nothing for a key that they can't have. macOS looks there for the letter on the key and not for its place, which
 * differ where the keyboard isn't the American one.
 */
export function menuKeyOf(it: Pressed & { keyCode?: number }): string | null {
  const { keyCode = 0 } = it;
  const code = keyCode >= 65 && keyCode <= 90 ? `Key${String.fromCharCode(keyCode)}` : it.code;
  const key = keyOf({ ...pressed(it), code });
  return key && IN_MENUS.test(code) ? key : null;
}
/** An event has these on its kind, where a copy doesn't find them. */
const pressed = ({ ctrlKey, altKey, shiftKey, metaKey, code }: Pressed): Pressed => ({ ctrlKey, altKey, shiftKey, metaKey, code });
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
