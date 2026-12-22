export type TokenKind = 'plain' | 'command' | 'file' | 'shortcut';

export interface Token {
  kind: TokenKind;
  text: string;
}

interface RangeMatch {
  start: number;
  end: number;
  kind: TokenKind;
  /** Text to render for this match. Defaults to the original slice. */
  text?: string;
}

const FILE_EXTENSIONS = [
  'rs', 'ts', 'tsx', 'js', 'jsx', 'mjs', 'cjs', 'py', 'json', 'jsonl', 'md', 'mdx',
  'toml', 'yaml', 'yml', 'txt', 'log', 'html', 'css', 'sh', 'bash', 'zsh', 'fish',
  'lock', 'png', 'jpg', 'jpeg', 'gif', 'svg', 'pdf', 'xml', 'csv', 'env', 'ini',
  'cfg', 'conf', 'proto', 'go', 'java', 'kt', 'swift', 'rb', 'php', 'sql', 'graphql',
  'wasm', 'exe', 'dll', 'dylib', 'so', 'zip', 'tar', 'gz', 'tmp',
];

const QUOTED_FILENAME_EXTENSIONS = FILE_EXTENSIONS.join('|');


const PATH_ROOTS = [
  'src', 'tests', 'test', 'docs', 'plugins', 'scripts', 'references', 'agents',
  'cli', 'sdk', 'services', 'outputs', 'run', 'jobs', 'blobs', 'bin', 'sub',
  'crates', 'examples', 'packages', 'apps', 'lib', 'config', 'assets', 'static',
  'public', 'evals', 'testing',
];

const NON_COMMAND_SLASHES = [
  'tmp', 'dev', 'usr', 'private', 'var', 'home', 'etc', 'bin', 'sbin', 'opt',
  'proc', 'sys', 'mnt', 'media', 'run', 'root', 'library', 'applications',
  'system', 'users', 'callback', 'v1',
];

const SINGLE_SEGMENT_SYSTEM_ROOTS = new Set([
  'tmp', 'dev', 'usr', 'private', 'var', 'etc', 'bin', 'sbin', 'opt', 'proc',
  'sys', 'mnt', 'media', 'root', 'home',
]);

const SEG = String.raw`(?:<[^>\r\n]+>|[A-Za-z0-9_.~$*?@-])+`;
const PATH_TAIL = String.raw`${SEG}(?:\/${SEG})*\/?`;
const RELATIVE_PATH = String.raw`(?:@?${SEG}(?:(?:\/${SEG})+\/?|\/))(?![A-Za-z0-9_.*<-])`;

const SCAN_PATTERN = String.raw`
  (?<url>https?:\/\/[^\s\`"')\]]+)
  |(?<quotedFile>@"[^"\r\n]+\.[A-Za-z0-9]+")
  |(?<command>(?<![A-Za-z0-9_./\\<-])\/(?!(?:${NON_COMMAND_SLASHES.join('|')})(?![A-Za-z0-9_-]))(?:[a-z][a-z0-9-]*|<[^>\r\n]+>)(?![A-Za-z0-9_/-]))
  |(?<homePath>~\/(?:${PATH_TAIL})?)
  |(?<envPath>\$[A-Z_][A-Z0-9_]*\/${PATH_TAIL})
  |(?<placeholderPath><[^>\r\n]+>\/${PATH_TAIL})
  |(?<absolutePath>(?<![A-Za-z0-9_./\\<-])\/${PATH_TAIL})
  |(?<relativePath>(?<![A-Za-z0-9_./-])${RELATIVE_PATH})
  |(?<bareFile>(?<![A-Za-z0-9_./-])\*?\.?[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*\.(?:${QUOTED_FILENAME_EXTENSIONS})(?![A-Za-z0-9_-]))
  |(?<dotfile>(?<![A-Za-z0-9_./-])\.(?:git|github|gitignore|gitattributes|servo|agents|claude|pi|codex|gemini|copilot|cursor|env|mcp)(?![A-Za-z0-9_.-]))
`;

const SCAN_RE = new RegExp(SCAN_PATTERN.replace(/\s+/g, ''), 'g');

const MODIFIERS = 'Ctrl|Control|Alt|Option|Shift|Super|Cmd|Command|Meta';
const COMBO_KEYS =
  'Enter|Esc|Escape|Space|Tab|PageUp|PageDown|Backspace|Delete|Insert|Home|End|Up|Down|Left|Right|F\\d{1,2}|[A-Za-z0-9]';
const COMBO_RE = new RegExp(
  String.raw`(?<![A-Za-z0-9_])(?:${MODIFIERS})(?:[-+](?:${MODIFIERS}))*[-+](?:${COMBO_KEYS})(?![A-Za-z0-9_])|(?<![A-Za-z0-9_])[a-z]\+[a-z](?![A-Za-z0-9_])`,
  'gi',
);

const CANONICAL_KEYS = new Set([
  'Enter', 'Esc', 'Escape', 'Space', 'Tab', 'PageUp', 'PageDown', 'Backspace',
  'Delete', 'Insert', 'Home', 'End', 'Up', 'Down', 'Left', 'Right',
]);
const CANONICAL_KEYS_ANYWHERE_RE = new RegExp(
  String.raw`(?<![A-Za-z0-9_])(?:${[...CANONICAL_KEYS].join('|')})(?![A-Za-z0-9_])`,
  'g',
);
const EXACT_WORD_KEYS = new Set([
  ...CANONICAL_KEYS, 'Ctrl', 'Control', 'Alt', 'Option', 'Shift',
]);
const STANDALONE_KEYS = new Set([
  ...Array.from(CANONICAL_KEYS, (key) => key.toLowerCase()),
  'ctrl', 'control', 'alt', 'shift', 'option', 'super', 'cmd', 'meta',
  'j', 'k', 'q', 'f1', 'f2', 'f3', 'f4', 'f5', 'f6', 'f7', 'f8', 'f9', 'f10', 'f11', 'f12',
]);
const HINT_START_KEYS =
  'enter|esc|escape|space|tab|pageup|pagedown|backspace|delete|insert|home|end|up|down|left|right';
const HINT_START_RE = new RegExp(
  String.raw`^(?:${HINT_START_KEYS})(?=\s)`,
  'i',
);

const NON_FILE_PLACEHOLDER_PATHS = /^<(?:provider|model)>\/<[^>]+>$/;
const NON_FILE_ABSOLUTE_ROOTS = new Set(['v1', 'api', 'callback']);

function isKnownFileExtension(segment: string): boolean {
  const match = segment.match(/\.([A-Za-z0-9]+)$/);
  if (!match) return false;
  return FILE_EXTENSIONS.includes(match[1].toLowerCase());
}

function classifyPath(text: string, kind: 'homePath' | 'envPath' | 'placeholderPath' | 'absolutePath' | 'relativePath' | 'bareFile' | 'dotfile'): TokenKind | null {
  if (kind === 'bareFile' || kind === 'dotfile') return 'file';

  if (NON_FILE_PLACEHOLDER_PATHS.test(text)) return null;

  if (kind === 'absolutePath') {
    const segments = text.split('/').filter(Boolean);
    if (segments.length === 0) return null;
    if (segments.length === 1 && !SINGLE_SEGMENT_SYSTEM_ROOTS.has(segments[0])) return null;
    if (NON_FILE_ABSOLUTE_ROOTS.has(segments[0])) return null;
    return 'file';
  }

  if (kind === 'placeholderPath' || kind === 'homePath' || kind === 'envPath') {
    // Placeholder and root-anchored templates are paths when they have a slash.
    return 'file';
  }

  // relativePath
  if (text === '*/' || text.startsWith('/*')) return null;
  if (text.startsWith('./') || text.startsWith('../') || text.startsWith('.')) return 'file';
  const withoutAt = text.startsWith('@') ? text.slice(1) : text;
  if (withoutAt.startsWith('./') || withoutAt.startsWith('../') || withoutAt.startsWith('.')) return 'file';
  if (withoutAt.endsWith('/')) {
    const first = withoutAt.split('/')[0] ?? '';
    return PATH_ROOTS.includes(first) ? 'file' : null;
  }
  const segments = withoutAt.split('/');
  const first = segments[0] ?? '';
  const last = segments[segments.length - 1] ?? '';
  if (isKnownFileExtension(last)) return 'file';
  if (PATH_ROOTS.includes(first)) return 'file';
  return null;
}

function trimTrailingPeriod(text: string): string {
  let end = text.length;
  while (end > 0 && text[end - 1] === '.' && !(end >= 2 && text.slice(end - 2, end) === '..')) end--;
  // Keep a lone trailing '.' if it is part of a directory path? Paths never end with '.'.
  if (end > 0 && text[end - 1] === '.') end--;
  return text.slice(0, end);
}

function addRange(matches: RangeMatch[], occupied: RangeMatch[], range: RangeMatch) {
  if (range.end <= range.start) return;
  if (occupied.some((other) => range.start < other.end && range.end > other.start)) return;
  matches.push(range);
}

function findCodeRanges(text: string): RangeMatch[] {
  const matches: RangeMatch[] = [];
  SCAN_RE.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = SCAN_RE.exec(text))) {
    const groups = match.groups ?? {};
    const raw = match[0];
    const start = match.index;
    if (groups.url) continue;

    if (groups.quotedFile) {
      const inner = raw.slice(2, -1);
      const innerStart = start + 2;
      addRange(matches, [], { start: innerStart, end: innerStart + inner.length, kind: 'file', text: inner });
      continue;
    }

    if (groups.command) {
      addRange(matches, [], { start, end: start + raw.length, kind: 'command' });
      continue;
    }

    let kind: TokenKind | null = null;
    let cleaned = raw;
    if (groups.homePath) kind = classifyPath(raw, 'homePath');
    else if (groups.envPath) kind = classifyPath(raw, 'envPath');
    else if (groups.placeholderPath) kind = classifyPath(raw, 'placeholderPath');
    else if (groups.absolutePath) kind = classifyPath(raw, 'absolutePath');
    else if (groups.relativePath) kind = classifyPath(raw, 'relativePath');
    else if (groups.bareFile) kind = classifyPath(raw, 'bareFile');
    else if (groups.dotfile) kind = classifyPath(raw, 'dotfile');

    if (!kind) continue;

    cleaned = trimTrailingPeriod(raw);
    if (cleaned.length === 0) continue;
    // Re-validate after trimming trailing sentence punctuation.
    if (kind === 'file') {
      const cleanedKind = groups.homePath
        ? classifyPath(cleaned, 'homePath')
        : groups.envPath
          ? classifyPath(cleaned, 'envPath')
          : groups.placeholderPath
            ? classifyPath(cleaned, 'placeholderPath')
            : groups.absolutePath
              ? classifyPath(cleaned, 'absolutePath')
              : groups.relativePath
                ? classifyPath(cleaned, 'relativePath')
                : groups.bareFile
                  ? classifyPath(cleaned, 'bareFile')
                  : groups.dotfile
                    ? classifyPath(cleaned, 'dotfile')
                    : null;
      if (!cleanedKind) continue;
    }
    addRange(matches, [], { start, end: start + cleaned.length, kind: 'file' });
  }
  return matches;
}

function addShortcutRange(matches: RangeMatch[], occupied: RangeMatch[], start: number, end: number) {
  const range = { start, end, kind: 'shortcut' as const };
  if (occupied.some((other) => start < other.end && end > other.start)) return;
  if (matches.some((other) => start < other.end && end > other.start)) return;
  matches.push(range);
}

function findShortcutRanges(text: string, options: { allowStandalone: boolean; allowExactStandalone: boolean }): RangeMatch[] {
  const matches: RangeMatch[] = [];
  COMBO_RE.lastIndex = 0;
  let combo: RegExpExecArray | null;
  while ((combo = COMBO_RE.exec(text))) {
    addShortcutRange(matches, [], combo.index, combo.index + combo[0].length);
  }

  if (!options.allowStandalone) return matches;

  const trimmed = text.trim();
  if (
    options.allowExactStandalone &&
    STANDALONE_KEYS.has(trimmed.toLowerCase()) &&
    (trimmed === trimmed.toLowerCase() || EXACT_WORD_KEYS.has(trimmed))
  ) {
    const start = text.indexOf(trimmed);
    addShortcutRange(matches, [], start, start + trimmed.length);
  }

  const hintStart = text.match(HINT_START_RE);
  if (hintStart && !matches.some((range) => range.start === 0)) {
    addShortcutRange(matches, [], 0, hintStart[0].length);
  }

  CANONICAL_KEYS_ANYWHERE_RE.lastIndex = 0;
  let key: RegExpExecArray | null;
  while ((key = CANONICAL_KEYS_ANYWHERE_RE.exec(text))) {
    addShortcutRange(matches, [], key.index, key.index + key[0].length);
  }

  return matches;
}

function mergeRanges(text: string, ranges: RangeMatch[]): Token[] {
  const sorted = [...ranges].sort((a, b) => a.start - b.start || a.end - b.end);
  const tokens: Token[] = [];
  let cursor = 0;
  for (const range of sorted) {
    if (range.start < cursor) continue;
    if (range.start > cursor) tokens.push({ kind: 'plain', text: text.slice(cursor, range.start) });
    tokens.push({ kind: range.kind, text: range.text ?? text.slice(range.start, range.end) });
    cursor = range.end;
  }
  if (cursor < text.length) tokens.push({ kind: 'plain', text: text.slice(cursor) });
  return tokens;
}

function mergeTokenRanges(text: string, codeRanges: RangeMatch[], shortcutOptions: { allowStandalone: boolean }): Token[] {
  const ranges: RangeMatch[] = [...codeRanges];

  // Search for shortcuts only in gaps between commands and file mentions.
  const sortedCode = [...codeRanges].sort((a, b) => a.start - b.start || a.end - b.end);
  let cursor = 0;
  const gaps: Array<{ start: number; end: number }> = [];
  for (const range of sortedCode) {
    if (range.start > cursor) gaps.push({ start: cursor, end: range.start });
    cursor = Math.max(cursor, range.end);
  }
  if (cursor < text.length) gaps.push({ start: cursor, end: text.length });

  for (const gap of gaps) {
    const gapText = text.slice(gap.start, gap.end);
    const isWholeText = gap.start === 0 && gap.end === text.length;
    const gapOptions = { allowStandalone: shortcutOptions.allowStandalone, allowExactStandalone: isWholeText };
    const shortcuts = findShortcutRanges(gapText, gapOptions).map((range) => ({
      start: gap.start + range.start,
      end: gap.start + range.end,
      kind: 'shortcut' as const,
    }));
    for (const shortcut of shortcuts) addRange(ranges, [], shortcut);
  }

  return mergeRanges(text, ranges);
}

/**
 * Splits an inline code token into plain text and classified command, file,
 * and shortcut segments.
 */
export function tokenizeInlineCode(text: string): Token[] {
  const codeRanges = findCodeRanges(text);
  return mergeTokenRanges(text, codeRanges, { allowStandalone: true });
}

/**
 * Splits plain prompt text into classified segments. Shortcut combos are
 * colored, but standalone key words are left alone so ordinary prose such as
 * "Enter a model name" does not turn green.
 */
export function tokenizePromptText(text: string): Token[] {
  const codeRanges = findCodeRanges(text);
  return mergeTokenRanges(text, codeRanges, { allowStandalone: false });
}
