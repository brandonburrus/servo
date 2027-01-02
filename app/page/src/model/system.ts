/** Whether the keyboard in front of the owner is one of Apple's. In a browser that is the browser's computer, not Servo's. */
export const hasCommand = /^(Mac|iPhone|iPad)/.test(navigator.platform);
export const isMac = navigator.platform.startsWith("Mac");

/** What the computer is called in a sentence. */
export const MACHINE = isMac ? "Mac" : "computer";
export const HERE = `this ${MACHINE}`;
/** What a button is called that shows a file where the computer keeps it. */
export const SHOW_FILE = isMac ? "Show in Finder" : "Show in Files";

/** Whether the key is held that shortcuts have: `⌘`, or `Ctrl` where there is none. */
export const isCommand = (it: Pick<KeyboardEvent, "metaKey" | "ctrlKey">) => (hasCommand ? it.metaKey : it.ctrlKey);

const WORDS: [symbols: RegExp, word: string][] = [[/[⌘⌃]/, "Ctrl"], [/⌥/, "Alt"], [/⇧/, "Shift"]];
const NAMES: Record<string, string> = { "⏎": "Enter", "↩": "Enter", Return: "Enter" };

/** `text` with its shortcuts as this keyboard has them: `⇧⌘N` is `Ctrl+Shift+N` where there is no `⌘`. */
export function keyed(text: string, isApple = hasCommand): string {
  if (isApple) return text;
  return text.replace(/([⌃⌥⇧⌘]*)(Return|[⏎↩]|(?<=[⌃⌥⇧⌘])\S)/gu, (_, held: string, key: string) =>
    [...WORDS.filter(([symbols]) => symbols.test(held)).map(([, word]) => word), NAMES[key] ?? key].join("+"));
}
