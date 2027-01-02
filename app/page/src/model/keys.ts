import type { Look } from "./look";
import { type Pressed, drawnKey, menuKeyOf } from "./shortcut";
import { keyed } from "./system";

/** Something in the menus of the app that can have a shortcut. */
export interface Action {
  /** What the menu calls it, which `App` does. */
  id: string;
  name: string;
  /** The shortcut that it has by itself. */
  usual?: string;
  /** The page hears it itself, as what is held down has to be. It is in no menu, and a terminal keeps its keys. */
  isOfPage?: true;
}

/** Every one that the owner can change, in the order of the page. `shell/src/mac/menu.rs` has the same with the same shortcuts, apart from what the page hears itself. */
export const ACTIONS: { name: string; actions: Action[] }[] = [
  {
    name: "Sessions", actions: [
      { id: "new", name: "New session", usual: "Cmd+KeyN" }, { id: "project", name: "New project", usual: "Shift+Cmd+KeyN" },
      { id: "folder", name: "Open folder", usual: "Cmd+KeyO" }, { id: "search", name: "Search everything", usual: "Cmd+KeyK" },
      { id: "sessions", name: "All sessions", usual: "Shift+Cmd+KeyA" }, { id: "back", name: "Back", usual: "Cmd+BracketLeft" },
      { id: "forward", name: "Forward", usual: "Cmd+BracketRight" },
      { id: "next-session", name: "Next session", usual: "Alt+Cmd+ArrowDown" }, { id: "previous-session", name: "Previous session", usual: "Alt+Cmd+ArrowUp" },
      { id: "rename", name: "Rename" }, { id: "archive", name: "Archive" }, { id: "export", name: "Export" }, { id: "delete", name: "Delete" },
    ],
  },
  {
    name: "Conversation", actions: [
      { id: "stop", name: "Stop", usual: "Cmd+Period" }, { id: "card", name: "Go to the question", usual: "Cmd+KeyJ" },
      { id: "end", name: "Go to the end", usual: "Ctrl+Cmd+ArrowDown" }, { id: "find", name: "Find", usual: "Cmd+KeyF" },
      { id: "find-next", name: "Find next", usual: "Cmd+KeyG" }, { id: "find-previous", name: "Find previous", usual: "Shift+Cmd+KeyG" },
      { id: "model", name: "Choose the model" }, { id: "effort", name: "Choose the effort" },
      { id: "run-script", name: "Run or stop a script", usual: "Cmd+KeyR" }, { id: "open-in", name: "Open in another app", usual: "Shift+Cmd+KeyO" },
      { id: "larger", name: "Make the message field larger or smaller", usual: "Shift+Cmd+KeyE", isOfPage: true },
      { id: "dictate", name: "Dictate", usual: "Ctrl+KeyT", isOfPage: true },
    ],
  },
  {
    name: "Panels", actions: [
      { id: "sidebar", name: "Show or hide the sidebar", usual: "Ctrl+Cmd+KeyS" }, { id: "panel", name: "Show or hide the side panel", usual: "Alt+Cmd+KeyB" },
      { id: "next-tab", name: "Next tab", usual: "Ctrl+Tab" }, { id: "previous-tab", name: "Previous tab", usual: "Ctrl+Shift+Tab" },
      { id: "changes", name: "Changes", usual: "Cmd+Digit1" }, { id: "files", name: "Files", usual: "Cmd+Digit2" },
      { id: "terminal", name: "Terminal", usual: "Ctrl+Backquote" }, { id: "pulls", name: "Pull requests", usual: "Cmd+Digit5" },
      { id: "branches", name: "Branches" }, { id: "inspector", name: "Inspector", usual: "Alt+Cmd+KeyI" },
      { id: "annotate", name: "Annotate the page", usual: "Shift+Cmd+KeyM" },
    ],
  },
  {
    name: "Pages", actions: [
      { id: "automations", name: "Automations" }, { id: "workflows", name: "Workflows" }, { id: "reflection", name: "Reflection" },
      { id: "memory", name: "Memory" }, { id: "usage", name: "Usage" },
    ],
  },
];
const ALL = ACTIONS.flatMap((it) => it.actions);
const BY_ID = new Map(ALL.map((it) => [it.id, it]));

/** What the menus have that stays as every app has it. */
const FIXED: Record<string, string> = {
  "Cmd+KeyA": "Select All", "Cmd+KeyC": "Copy", "Cmd+KeyV": "Paste", "Cmd+KeyX": "Cut", "Cmd+KeyZ": "Undo", "Shift+Cmd+KeyZ": "Redo",
  "Cmd+KeyQ": "Quit Servo", "Cmd+KeyW": "Close Tab", "Shift+Cmd+KeyW": "Close Window", "Cmd+KeyM": "Minimize", "Cmd+KeyH": "Hide Servo", "Alt+Cmd+KeyH": "Hide Others", "Cmd+Comma": "Settings",
  "Cmd+Digit0": "Actual Size", "Cmd+Equal": "Zoom In", "Shift+Cmd+Equal": "Zoom In", "Cmd+Minus": "Zoom Out", "Ctrl+Cmd+KeyF": "Full Screen",
  "Cmd+Enter": "sending the other way",
};

/** The shortcuts that the owner changed, by the action. `null` is none. */
export type Keys = Record<string, string | null>;

export const keyFor = (look: Pick<Look, "keys">, id: string): string | null => {
  const own = look.keys?.[id];
  return own === undefined ? (BY_ID.get(id)?.usual ?? null) : own;
};
/** As it stands in a menu or a hint, or nothing. */
export const shownKey = (look: Pick<Look, "keys">, id: string): string => {
  const key = keyFor(look, id);
  return key ? keyed(drawnKey(key)) : "";
};
/** The look that is shown, for what only hints at a shortcut. `Looks` gives it. */
let shown: () => Pick<Look, "keys"> = () => ({});
export const followsKeys = (of: () => Pick<Look, "keys">) => void (shown = of);
/** The shortcut of `id` in a menu, or nothing. */
export const hint = (id: string): string => shownKey(shown(), id);
/** `says` in the title of a button, with its shortcut. */
export const withHint = (says: string, id: string): string => [says, hint(id)].filter(Boolean).join("  ");
/**
 * Whether a key belongs to the app and not to what runs in the terminal: `⌘` with anything, and what has a shortcut with `⌃`. Where there is no
 * `⌘`, the shell has `Ctrl`, and the app has it with Shift or the backtick.
 */
export function isOfApp(key: Pressed, isMac: boolean): boolean {
  if (!isMac) return key.ctrlKey && (key.shiftKey || key.code === "Backquote");
  const pressed = key.ctrlKey ? menuKeyOf(key) : null;
  return key.metaKey || (!!pressed && ALL.some((it) => !it.isOfPage && keyFor(shown(), it.id) === pressed));
}
/** Whether the owner pressed the shortcut of `id`. */
export const isKeyOf = (id: string, key: Pressed): boolean => {
  const at = keyFor(shown(), id);
  return at !== null && menuKeyOf(key) === at;
};
/** What `key` does now, apart from `id`. One that is fixed can't be moved. */
export function holderOf(look: Pick<Look, "keys">, key: string, id: string): { name: string; id: string | null } | null {
  if (FIXED[key]) return { name: FIXED[key], id: null };
  const other = ALL.find((it) => it.id !== id && keyFor(look, it.id) === key);
  return other ? { name: other.name, id: other.id } : null;
}
/** The changes with `id` on `key`, taken from whatever had it. What is as it is by itself is left out. */
export function withKey(look: Pick<Look, "keys">, id: string, key: string | null): Keys | null {
  const next: Keys = { ...look.keys };
  const put = (at: string, to: string | null) => {
    if (to === (BY_ID.get(at)?.usual ?? null)) delete next[at];
    else next[at] = to;
  };
  const holder = key === null ? null : holderOf(look, key, id);
  if (holder?.id) put(holder.id, null);
  put(id, key);
  return Object.keys(next).length ? next : null;
}
/** Whether a shortcut can be taken without the keys that text is written with. */
export const isBare = (key: string) => !/^(Ctrl|Alt|Cmd|Shift)\+/.test(key) || /^Shift\+[^+]+$/.test(key) || /^(Shift\+)?Alt\+[^+]+$|^Alt\+Shift\+[^+]+$/.test(key);

/** What the message field has by itself. */
export const IN_FIELD: [name: string, keys: string, help?: string][] = [
  ["Send", "↩"], ["Send the other way while Servo works", "⌘↩"], ["New line", "⇧↩"], ["Your earlier messages", "↑"], ["Stop, or close what is open", "esc"],
];
