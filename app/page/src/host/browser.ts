/** What the owner knows this browser as, such as `Chrome on Mac`. */
export function nameOfBrowser(agent: string) {
  const browser = [["Edg", "Edge"], ["OPR", "Opera"], ["Firefox", "Firefox"], ["FxiOS", "Firefox"], ["CriOS", "Chrome"], ["Chrome", "Chrome"], ["Safari", "Safari"]]
    .find(([sign]) => agent.includes(`${sign}/`))?.[1] ?? "Browser";
  const system = [["iPhone", "iPhone"], ["iPad", "iPad"], ["Android", "Android"], ["Mac OS X", "Mac"], ["Windows", "Windows"], ["CrOS", "Chromebook"], ["Linux", "Linux"]]
    .find(([sign]) => agent.includes(sign!))?.[1];
  return system ? `${browser} on ${system}` : browser;
}

/** The menus of the Mac app have these keys. A browser keeps some for itself, such as the one for a new window. */
const KEYS: Record<string, string> = {
  "k": "search", ",": "settings", "f": "find", "g": "find-next", "shift g": "find-previous", "j": "card", ".": "stop",
  "shift a": "sessions", "alt b": "panel", "alt ArrowDown": "next-session", "alt ArrowUp": "previous-session", "alt End": "end", "[": "back", "]": "forward",
};

/** The app has no menus on Linux, and no browser takes keys from it there. */
export const APP_KEYS: typeof KEYS = {
  ...KEYS,
  "n": "new", "shift n": "project", "o": "folder", "q": "quit", "w": "close-tab", "shift w": "close-window", "Tab": "next-tab", "shift Tab": "previous-tab", "1": "changes", "2": "files", "5": "pulls", "`": "terminal",
  "alt s": "sidebar", "alt i": "inspector", "0": "zoom-none", "-": "zoom-out", "+": "zoom-in", "shift +": "zoom-in",
};

/** The menu entry that a key stands for. */
export function pickOf(it: Pick<KeyboardEvent, "key" | "code" | "metaKey" | "ctrlKey" | "altKey" | "shiftKey">, isMac: boolean, keys = KEYS) {
  if (isMac ? !it.metaKey || it.ctrlKey : !it.ctrlKey || it.metaKey) return undefined;
  // With the option key a letter becomes a sign.
  const key = it.altKey && it.code.startsWith("Key") ? it.code.slice(3).toLowerCase() : it.key.length === 1 ? it.key.toLowerCase() : it.key;
  if (it.code === "Backquote" && !it.altKey && !it.shiftKey) return keys["`"];
  return keys[`${it.altKey ? "alt " : ""}${it.shiftKey ? "shift " : ""}${key}`];
}
