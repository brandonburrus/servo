const MODIFIERS = new Set([
  'Ctrl', 'Control', 'Alt', 'Option', 'Shift', 'Super', 'Cmd', 'Command', 'Meta',
]);

const NAMED_KEYS = new Set([
  'Enter', 'Esc', 'Escape', 'Space', 'Tab', 'PageUp', 'PageDown',
  'Backspace', 'Delete', 'Insert', 'Home', 'End', 'Up', 'Down', 'Left', 'Right',
]);

// Only keys that appear as physical key names get automatic conversion. Single
// placeholder letters such as `n` and ordinary words stay inline code.
const SINGLE_KEYS = new Set([
  ...NAMED_KEYS,
  'Ctrl', 'Control', 'Alt', 'Option', 'Shift',
  'j', 'k', 'q',
]);

function isFunctionKey(text: string): boolean {
  return /^F(?:[1-9]|1[0-9]|2[0-4])$/.test(text);
}

function isChordKey(text: string): boolean {
  return NAMED_KEYS.has(text) || isFunctionKey(text) || /^[A-Za-z0-9]$/.test(text);
}

function normalizeChordKey(text: string): string {
  return /^[a-z]$/.test(text) ? text.toUpperCase() : text;
}

/**
 * Splits a shortcut label like `Ctrl+Shift+Up` or `Esc` into keycaps.
 * Returns null when the text is not an unambiguous physical shortcut.
 */
export function splitShortcutKeys(text: string): string[] | null {
  const raw = text.trim();
  if (!raw || /\s/.test(raw)) return null;

  if (raw.includes('+')) {
    const parts = raw.split('+');
    if (parts.length < 2 || parts.some((part) => part.length === 0)) return null;
    const modifiers = parts.slice(0, -1);
    if (!modifiers.every((part) => MODIFIERS.has(part))) return null;
    const final = parts[parts.length - 1];
    if (!isChordKey(final)) return null;
    return [...modifiers, normalizeChordKey(final)];
  }

  if (SINGLE_KEYS.has(raw) || isFunctionKey(raw)) return [raw];
  return null;
}
