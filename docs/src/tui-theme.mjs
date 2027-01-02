import { readdirSync } from 'node:fs';

// Syntax palette derived from the terminal UI (`plugins/tui/src/neonchalk.rs`).
// Dark hues are the neonchalk palette, with the darkest lifted until they read well on
// the docs' code surface. Light hues are clamped against the light one.

const LIGHT_BACKGROUND = '#f8f2e4';
const PAPER = LIGHT_BACKGROUND;
const TARGET_CONTRAST = 4.6;

const DARK_BACKGROUND = '#1d1f22';
const DARK_BAND = '#1d1f22';
const DARK_SELECTED = '#323438';
const DARK_PROSE = '#e6e8ea';
const DARK_DIM = '#a2a5a9';
const DARK_RULE = '#2a2c30';

const LIGHT_BAND = '#f8f2e4';
const LIGHT_SELECTED = '#e9e0cd';
const LIGHT_PROSE = '#26221b';
const LIGHT_DIM = '#655e52';
const LIGHT_RULE = '#eee6d5';

function toLinear(channel) {
  const value = channel / 255;
  return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
}

function relativeLuminance(hex) {
  const value = Number.parseInt(hex.slice(1), 16);
  return (
    0.2126 * toLinear((value >> 16) & 0xff) +
    0.7152 * toLinear((value >> 8) & 0xff) +
    0.0722 * toLinear(value & 0xff)
  );
}

/** Reproduces neonchalk's `on_paper` transformation. */
function onPaper(hex) {
  const luminance = relativeLuminance(hex);
  const paperLuminance = relativeLuminance(PAPER);
  const limit = (paperLuminance + 0.05) / TARGET_CONTRAST - 0.05;
  if (luminance <= limit) return hex;
  const scale = limit / luminance;
  const value = Number.parseInt(hex.slice(1), 16);
  const channel = (shift) => srgbChannel(toLinear((value >> shift) & 0xff) * scale);
  const [r, g, b] = [channel(16), channel(8), channel(0)];
  return `#${[r, g, b].map((part) => part.toString(16).padStart(2, '0')).join('')}`;
}

function toSrgb(value) {
  return value <= 0.0031308 ? value * 12.92 : 1.055 * value ** (1 / 2.4) - 0.055;
}

function srgbChannel(linear) {
  return Math.max(0, Math.min(255, Math.round(toSrgb(Math.max(0, linear)) * 255)));
}

const DARK_HUES = {
  keyword: '#e03fb5',
  string: '#f0565b',
  function: '#02a7ff',
  variable: '#82cb4d',
  comment: '#41b645',
  delimiter: '#dddddd',
  type: '#49c0b6',
  constant: '#8f83dd',
  regex: '#49c0b6',
  special: '#7d8bf5',
  preproc: '#a2a5a9',
  error: '#ff5050',
  title: '#70b950',
  normal: '#e8e8e8',
};

const LIGHT_HUES = {
  keyword: onPaper(DARK_HUES.keyword),
  string: onPaper(DARK_HUES.string),
  function: onPaper(DARK_HUES.function),
  variable: onPaper(DARK_HUES.variable),
  comment: onPaper(DARK_HUES.comment),
  delimiter: onPaper(DARK_HUES.delimiter),
  type: onPaper(DARK_HUES.type),
  constant: onPaper(DARK_HUES.constant),
  regex: onPaper(DARK_HUES.regex),
  special: onPaper(DARK_HUES.special),
  preproc: onPaper(DARK_HUES.preproc),
  error: onPaper(DARK_HUES.error),
  title: onPaper(DARK_HUES.title),
  normal: onPaper(DARK_HUES.normal),
};

function theme(name, type, hues, surface) {
  const fg = (key) => ({ foreground: SENTINELS[key], fontStyle: '' });
  const fm = (key, fontStyle) => ({ foreground: SENTINELS[key], fontStyle });
  return {
    name,
    type,
    fg: hues.normal,
    bg: surface.background,
    colors: {
      'editor.background': surface.background,
      'editor.foreground': hues.normal,
      'editor.lineHighlightBackground': surface.band,
      'editor.selectionBackground': surface.selected,
      'editorGutter.background': surface.background,
      'terminal.background': surface.background,
      'terminal.foreground': hues.normal,
      'titleBar.activeBackground': surface.band,
      'titleBar.activeForeground': surface.dim,
      'titleBar.border': surface.rule,
      'editorGroupHeader.tabsBackground': surface.band,
      'editorGroupHeader.tabsBorder': surface.rule,
      'tab.activeBackground': surface.band,
      'tab.activeForeground': surface.dim,
      'tab.activeBorderTop': surface.band,
      'tab.inactiveBackground': surface.band,
      'tab.inactiveForeground': surface.dim,
      'tab.border': surface.rule,
      'editorGroup.border': surface.rule,
      'panel.border': surface.rule,
      'input.background': surface.band,
      'input.foreground': surface.prose,
      'dropdown.background': surface.band,
      'dropdown.foreground': surface.prose,
    },
    tokenColors: [
      { scope: ['invalid', 'invalid.illegal'], settings: fg('error') },
      { scope: ['comment', 'punctuation.definition.comment'], settings: fg('comment') },
      {
        scope: [
          'keyword',
          'keyword.control',
          'keyword.declaration',
          'keyword.other',
          'storage',
          'storage.modifier',
          'keyword.operator.new',
          'keyword.operator.word',
          'keyword.operator.expression',
          'keyword.operator.logical',
        ],
        settings: fm('keyword', 'italic'),
      },
      { scope: ['keyword.operator.optional'], settings: fg('special') },
      { scope: ['keyword.operator', 'keyword.operator.logical.rust'], settings: fg('delimiter') },
      {
        scope: ['punctuation', 'meta.brace', 'meta.bracket'],
        settings: fg('delimiter'),
      },
      {
        scope: [
          'string.quoted',
          'string.template',
          'string.interpolated',
          'constant.other.placeholder',
          'meta.string.interpolated',
          'punctuation.definition.string',
          'punctuation.definition.interpolation',
        ],
        settings: fg('string'),
      },
      { scope: ['punctuation.section.interpolation'], settings: fg('delimiter') },
      { scope: ['punctuation.definition.template-expression'], settings: fg('special') },
      { scope: ['string.regexp'], settings: fg('regex') },
      {
        scope: ['string.regexp punctuation.definition.string'],
        settings: fg('delimiter'),
      },
      { scope: ['storage.type.string'], settings: fg('string') },
      { scope: ['constant.numeric'], settings: fg('constant') },
      { scope: ['constant.language', 'constant.character', 'constant.other'], settings: fg('constant') },
      { scope: ['constant.language.boolean'], settings: fg('constant') },
      {
        scope: [
          'support.type.property-name.json',
          'punctuation.support.type.property-name',
          'meta.mapping.key.json',
          'entity.name.section.toml',
          'entity.name.table.toml',
        ],
        settings: fg('variable'),
      },
      {
        scope: [
          'entity.name.type',
          'entity.name.class',
          'entity.name.struct',
          'entity.name.interface',
          'entity.name.enum',
          'entity.name.trait',
          'entity.name.impl',
          'entity.name.alias',
          'entity.name.namespace',
          'entity.name.result',
          'entity.name.type.numeric',
          'entity.other.inherited-class',
          'support.type',
          'support.class',
          'variable.type',
          'storage.type',
          'meta.use',
        ],
        settings: fg('type'),
      },
      {
        scope: [
          'entity.name.function',
          'entity.name.function.macro',
          'entity.name.command',
          'entity.name.tag',
          'support.function',
          'support.macro',
          'variable.function',
          'meta.function-call.generic',
        ],
        settings: fg('function'),
      },
      {
        scope: [
          'variable',
          'variable.language',
          'variable.other',
          'variable.parameter',
          'variable.other.key.toml',
          'meta.definition.variable',
          'entity.other.attribute-name',
        ],
        settings: fg('variable'),
      },
      {
        scope: ['meta.annotation', 'meta.decorator', 'entity.name.function.decorator', 'meta.preprocessor'],
        settings: fg('preproc'),
      },
      { scope: ['markup.heading', 'markup.heading entity.name'], settings: fm('title', 'bold') },
      { scope: ['markup.inline.raw', 'markup.raw'], settings: fg('string') },
      { scope: ['markup.inserted'], settings: fg('string') },
      { scope: ['markup.deleted'], settings: fg('error') },
      { scope: ['markup.changed'], settings: fg('constant') },
    ],
  };
}

// Token colors used while Shiki classifies scopes. Each group is distinct so
// Shiki's same-color token merging cannot hide a boundary; the transformer
// below replaces every sentinel with the theme's real hue.
const SENTINELS = {
  keyword: '#010100',
  string: '#010101',
  function: '#010102',
  variable: '#010103',
  comment: '#010104',
  delimiter: '#010105',
  type: '#010106',
  constant: '#010107',
  regex: '#010108',
  special: '#010109',
  preproc: '#01010a',
  error: '#01010b',
  title: '#01010c',
  normal: '#01010d',
};

const SENTINEL_GROUPS = new Map(
  Object.entries(SENTINELS).map(([group, color]) => [color, group]),
);

const darkSurface = {
  background: DARK_BACKGROUND,
  band: DARK_BAND,
  selected: DARK_SELECTED,
  prose: DARK_PROSE,
  dim: DARK_DIM,
  rule: DARK_RULE,
};

const lightSurface = {
  background: LIGHT_BACKGROUND,
  band: LIGHT_BAND,
  selected: LIGHT_SELECTED,
  prose: LIGHT_PROSE,
  dim: LIGHT_DIM,
  rule: LIGHT_RULE,
};

export const tuiDark = theme('dark', 'dark', DARK_HUES, darkSurface);
export const tuiLight = theme('light', 'light', LIGHT_HUES, lightSurface);
export const tuiHues = { dark: DARK_HUES, light: LIGHT_HUES, onPaper };

const LANGUAGE_KINDS = {
  bash: 'other',
  c_sharp: 'csharp',
  'c-sharp': 'csharp',
  csharp: 'csharp',
  cs: 'csharp',
  javascript: 'javascript',
  js: 'javascript',
  json: 'json',
  json5: 'json',
  jsonc: 'json',
  jsx: 'javascript',
  plaintext: 'plain',
  plain: 'plain',
  py: 'python',
  python: 'python',
  rust: 'rust',
  sh: 'other',
  shell: 'other',
  shellscript: 'other',
  text: 'plain',
  toml: 'toml',
  ts: 'typescript',
  tsx: 'tsx',
  typescript: 'typescript',
  zsh: 'other',
};

// Read from the command pages so a new command is colored without a second list to keep.
const SERVO_COMMANDS = [
  'help',
  ...readdirSync(new URL('../content/latest/reference/commands/', import.meta.url)).map((file) =>
    file.replace(/\.mdx?$/, ''),
  ),
].join('|');
// Not part of a path, a file name, or a `servo:` message prefix.
const SERVO_WORD = String.raw`(?<![\w./-])servo(?![\w./:-])`;
const SERVO_CALL = new RegExp(`${SERVO_WORD} +(?:(?:${SERVO_COMMANDS})(?![\\w-])|-)`);
const SERVO_OUTPUT = new RegExp(
  [
    String.raw`(?<prompt>^\$ )`,
    `(?<=${SERVO_WORD} +)(?<command>${SERVO_COMMANDS})(?![\\w-])`,
    `(?<name>${SERVO_WORD})`,
    String.raw`(?<flag>(?<![\w-])--?[a-z][\w-]*)`,
    String.raw`(?<version>\b\d+\.\d+\.\d+\b)`,
  ].join('|'),
  'g',
);
const SERVO_OUTPUT_GROUPS = { command: 'variable', name: 'function', flag: 'constant', version: 'constant' };

/** Splits one line of terminal text that shows `servo` commands into colored tokens. */
function servoOutputTokens(text, hues, promptColor) {
  const tokens = [];
  const push = (content, color) => content && tokens.push({ content, color, fontStyle: 0 });
  let end = 0;
  for (const match of text.matchAll(SERVO_OUTPUT)) {
    push(text.slice(end, match.index), hues.normal);
    const kind = Object.keys(match.groups).find((name) => match.groups[name] !== undefined);
    push(match[0], kind === 'prompt' ? promptColor : hues[SERVO_OUTPUT_GROUPS[kind]]);
    end = match.index + match[0].length;
  }
  push(text.slice(end), hues.normal);
  return tokens;
}

const RUST_KEYWORDS = new Set(
  `as async await break const continue crate dyn else enum extern fn for if impl in let loop match mod move mut pub ref return static struct super trait try type unsafe use where while yield`.split(' '),
);

function kindOf(lang) {
  const normalized = String(lang ?? '').toLowerCase();
  return LANGUAGE_KINDS[normalized] ?? 'other';
}

function isIdentifier(text) {
  return /^[\p{L}_$][\p{L}\p{N}_$]*$/u.test(text);
}

function isShellWord(text) {
  return /^[\p{L}_$][\p{L}\p{N}_$-]*$/u.test(text);
}

function startsUpper(text) {
  return /^\p{Lu}/u.test(text);
}

function isPunctuation(text) {
  if (!text) return false;
  for (const char of text) {
    if (char === '_' || char === '$') return false;
    if (!/^[!-/:-@[-`{-~]$/.test(char)) return false;
  }
  return true;
}

function themeIsDark(activeTheme) {
  if (typeof activeTheme === 'string') {
    return activeTheme.split('-')[0] === tuiDark.name;
  }
  return activeTheme?.type === 'dark' || activeTheme?.name?.split('-')[0] === tuiDark.name;
}

/**
 * Collapses the sentinel colors from scope rules into the real TUI hues, then
 * applies the few text cues the TUI classifier carries beyond scope stacks.
 */
export function tuiTokenTransformer() {
  return {
    name: 'servo-tui-parity',
    tokens(tokenLines) {
      const kind = kindOf(this.options.lang);
      const isDark = themeIsDark(this.options.theme);
      const hues = isDark ? DARK_HUES : LIGHT_HUES;

      if (kind === 'plain') {
        const lines = tokenLines.map((line) => line.map((token) => token.content).join(''));
        if (lines.some((line) => SERVO_CALL.test(line))) {
          return lines.map((line) => servoOutputTokens(line, hues, isDark ? DARK_DIM : LIGHT_DIM));
        }
      }

      return tokenLines.map((line) => {
        const text = line.map((token) => token.content).join('');
        let offset = 0;
        return line.map((token) => {
          const trimmed = token.content.trim();
          const end = offset + token.content.length;
          offset = end;
          let group = SENTINEL_GROUPS.get(String(token.color ?? '').toLowerCase()) ?? 'normal';

          if (kind === 'plain') {
            group = 'normal';
          } else if (kind === 'rust') {
            if (RUST_KEYWORDS.has(trimmed) && (group === 'keyword' || group === 'type')) {
              group = 'keyword';
            } else if (group === 'keyword' && isPunctuation(trimmed)) {
              group = 'delimiter';
            } else if (group === 'normal' && isIdentifier(trimmed)) {
              if (text.slice(end).trimStart().startsWith('(')) group = 'function';
              else group = startsUpper(trimmed) ? 'type' : 'variable';
            } else if (group === 'normal' && isPunctuation(trimmed)) {
              group = 'delimiter';
            }
          } else if (kind === 'json') {
            if (group === 'constant' && trimmed === 'null') group = 'type';
            else if (group === 'normal' && isIdentifier(trimmed)) group = 'variable';
          } else if (kind === 'toml') {
            if (group === 'normal' && isIdentifier(trimmed)) group = 'variable';
          } else if (kind === 'other' || kind === 'javascript' || kind === 'typescript' || kind === 'tsx') {
            const isWord = kind === 'other' ? isShellWord(trimmed) : isIdentifier(trimmed);
            if (group === 'normal' && isWord) {
              group = startsUpper(trimmed) ? 'type' : 'variable';
            } else if (group === 'normal' && isPunctuation(trimmed)) {
              group = 'delimiter';
            }
          }

          return {
            content: token.content,
            color: hues[group],
            fontStyle: group === 'keyword' ? 1 : 0,
          };
        });
      });
    },
  };
}
