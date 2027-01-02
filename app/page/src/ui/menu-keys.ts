import type { KeyboardEvent } from "react";

/** How long letters belong to one word, in milliseconds. */
const WORD = 800;
let typed = "";
let last = 0;

const nameOf = (it: HTMLElement) => (it.innerText || it.getAttribute("aria-label") || "").trim().toLowerCase();

/** The entry that begins with what was typed, after the one that has the keyboard. The same letter again goes to the next one. */
function startsWith(letter: string, all: HTMLElement[]): HTMLElement | undefined {
  const now = performance.now();
  typed = now - last > WORD ? letter : typed + letter;
  last = now;
  const isSame = [...typed].every((it) => it === typed[0]);
  const word = isSame ? typed[0]! : typed;
  // A longer word can still be the one that the keyboard is on.
  const from = all.indexOf(document.activeElement as HTMLElement) + (isSame ? 1 : 0);
  return [...all.slice(Math.max(from, 0)), ...all.slice(0, Math.max(from, 0))].find((it) => nameOf(it).startsWith(word));
}

/**
 * Go through the entries of a menu as in the menus of a Mac: `↑` and `↓`, the first and the last with Home and End, and
 * the one whose name begins with what is typed. It says whether the key was for that. `all` has the search field too,
 * when there is one, which keeps its own keys.
 */
export function goesThrough(event: KeyboardEvent, all: HTMLElement[], isRound = true): boolean {
  if (event.metaKey || event.ctrlKey || event.altKey || !all.length) return false;
  const isTyping = (event.target as Element).matches("input,textarea");
  const at = all.indexOf(document.activeElement as HTMLElement);
  const by = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
  let next: HTMLElement | undefined;
  if (by) next = at < 0 ? all.at(by > 0 ? 0 : -1) : isRound ? all[(at + by + all.length) % all.length] : all[Math.min(Math.max(at + by, 0), all.length - 1)];
  else if (isTyping) return false;
  else if (event.key === "Home") next = all.find((it) => !it.matches("input"));
  else if (event.key === "End") next = all.at(-1);
  else if (event.key.length === 1 && (event.key !== " " || (typed && performance.now() - last < WORD))) next = startsWith(event.key.toLowerCase(), all.filter((it) => !it.matches("input")));
  else return false;
  next?.focus();
  event.preventDefault();
  event.stopPropagation();
  return true;
}
