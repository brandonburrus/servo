// A docs page as plain Markdown, its MDX components written as what they show.
//
// `servo docs` does the same in `cli/src/docs/markdown.rs`, and the case in
// `testing/docs-markdown/` holds the two to each other.

type Attrs = Record<string, string>;

type Token =
  | { text: string }
  | { open: string; attrs: Attrs; closed: boolean }
  | { close: string };

interface Rendered {
  whole: string;
  elements: string[];
}

/** The whole page: its title, its description, and its body. */
export function plainPage(
  { title, description }: { title: string; description: string },
  body: string,
): string {
  const rendered = render(tokens(body)[Symbol.iterator]());
  return `# ${title}\n\n${description}\n\n${tidy(rendered.whole)}\n`;
}

const FENCE = /^\s*(`{3,}|~{3,})/;

/** The marker a line opens a fenced block with. */
function fence(line: string): string | undefined {
  return FENCE.exec(line)?.[1];
}

function closes(line: string, marker: string): boolean {
  const trimmed = line.trim();
  return trimmed.startsWith(marker) && [...trimmed].every((char) => marker.startsWith(char));
}

/** Where the fenced block opening at `at` ends, when one opens there. */
function fenceEnd(body: string, at: number): number | undefined {
  const lines = body.slice(at).split(/(?<=\n)/);
  const marker = fence(lines[0] ?? '');
  if (!marker) return undefined;
  let end = at + lines[0].length;
  for (const line of lines.slice(1)) {
    end += line.length;
    if (closes(line, marker)) break;
  }
  return end;
}

/** Where the inline code starting at `at` ends, or past its backticks when nothing closes it. */
function spanEnd(body: string, at: number): number {
  const run = (from: number) => {
    let length = 0;
    while (body[from + length] === '`') length += 1;
    return length;
  };
  const opening = run(at);
  let next = at + opening;
  while (next < body.length) {
    if (body[next] !== '`') {
      next += 1;
      continue;
    }
    const length = run(next);
    next += length;
    if (length === opening) return next;
  }
  return at + opening;
}

const CLOSING = /^<\/([A-Z][A-Za-z0-9-]*)\s*>/;
const OPENING = /^<([A-Z][A-Za-z0-9-]*)/;
const ATTRIBUTE = /^\s*([A-Za-z0-9-]+)(?:\s*=\s*)?/;

/** A quoted or braced attribute value, with how much of `text` it took. */
function attribute(text: string): { value: string; length: number } | undefined {
  const open = text[0];
  if (open === '"' || open === "'") {
    const end = text.indexOf(open, 1);
    return end < 0 ? undefined : { value: text.slice(1, end), length: end + 1 };
  }
  if (open !== '{') return undefined;
  let depth = 0;
  for (let at = 0; at < text.length; at += 1) {
    if (text[at] === '{') depth += 1;
    if (text[at] === '}') depth -= 1;
    if (depth === 0) return { value: text.slice(1, at), length: at + 1 };
  }
  return undefined;
}

/**
 * The component tag `text` starts with, and how long it is. A component's name is
 * capitalized; anything else after `<` is prose.
 */
function tag(text: string): { token: Token; length: number } | undefined {
  const closing = CLOSING.exec(text);
  if (closing) return { token: { close: closing[1] }, length: closing[0].length };
  const opening = OPENING.exec(text);
  if (!opening) return undefined;
  const attrs: Attrs = {};
  let at = opening[0].length;
  for (;;) {
    const rest = text.slice(at);
    const end = /^\s*(\/?)>/.exec(rest);
    if (end) {
      const token = { open: opening[1], attrs, closed: end[1] === '/' };
      return { token, length: at + end[0].length };
    }
    const key = ATTRIBUTE.exec(rest);
    if (!key) return undefined;
    at += key[0].length;
    let value = '';
    if (key[0].includes('=')) {
      const read = attribute(text.slice(at));
      if (!read) return undefined;
      value = read.value;
      at += read.length;
    }
    attrs[key[1]] = value;
  }
}

/** The body split at its component tags, with code left alone and JSX comments dropped. */
function tokens(body: string): Token[] {
  const out: Token[] = [];
  let at = 0;
  let from = 0;
  while (at < body.length) {
    if (at === 0 || body[at - 1] === '\n') {
      const end = fenceEnd(body, at);
      if (end !== undefined) {
        at = end;
        continue;
      }
    }
    if (body[at] === '`') {
      at = spanEnd(body, at);
    } else if (body.startsWith('{/*', at)) {
      out.push({ text: body.slice(from, at) });
      const end = body.indexOf('*/}', at);
      at = end < 0 ? body.length : end + 3;
      from = at;
    } else {
      const found = body[at] === '<' ? tag(body.slice(at)) : undefined;
      if (!found) {
        at += 1;
        continue;
      }
      // The indentation before a tag belongs to the markup, not to the page:
      // four spaces of it would read as a code block.
      const text = body.slice(from, at);
      const trimmed = text.replace(/[ \t]+$/, '');
      out.push({ text: trimmed === '' || trimmed.endsWith('\n') ? trimmed : text });
      out.push(found.token);
      at += found.length;
      from = at;
    }
  }
  out.push({ text: body.slice(from) });
  return out;
}

/** The rendered text up to the tag closing `inside`, and each element in it on its own. */
function render(source: Iterator<Token>, inside?: string): Rendered {
  let whole = '';
  const elements: string[] = [];
  for (let next = source.next(); !next.done; next = source.next()) {
    const token = next.value;
    if ('text' in token) {
      whole += token.text;
    } else if ('close' in token) {
      if (token.close === inside) break;
    } else {
      const inner = token.closed ? { whole: '', elements: [] } : render(source, token.open);
      const element = component(token.open, token.attrs, dedent(inner.whole), inner.elements);
      // Inline, or one entry of a tree its parent joins.
      whole += ['Kbd', 'File', 'Folder'].includes(token.open) ? element : `\n\n${element}\n\n`;
      elements.push(element);
    }
  }
  return { whole, elements };
}

const CALLOUTS: Attrs = { tip: 'Tip', warning: 'Warning', archived: 'Archived' };

/** What one component shows, as Markdown. */
function component(name: string, attrs: Attrs, inner: string, children: string[]): string {
  const attr = (key: string) => attrs[key] || undefined;
  const named = (suffix: string) => {
    const note = attr('note');
    return `${attr('name') ?? ''}${suffix}${note ? `  (${note})` : ''}`;
  };
  const blocks = (parts: (string | undefined)[]) => parts.filter(Boolean).join('\n\n');
  switch (name) {
    case 'Blocks':
    case 'Steps':
    case 'TuiOutput':
      return inner;
    case 'Block':
      return blocks([attr('title') && `**${attr('title')}**`, inner]);
    case 'Callout': {
      const label = attr('label') ?? CALLOUTS[attr('type') ?? ''] ?? 'Note';
      return prefixed(`**${label}**\n\n${inner}`, '> ');
    }
    case 'Prompt':
      return `${attr('label') ?? 'Prompt'}:\n\n\`\`\`text\n${inner}\n\`\`\``;
    case 'Kbd':
      return attr('keys') ?? inner;
    case 'FileTree': {
      const entries = children.join('\n');
      const title = attr('title');
      return `\`\`\`text\n${title ? `${title}/\n${prefixed(entries, '  ')}` : entries}\n\`\`\``;
    }
    case 'Folder':
      return children.length === 0 ? named('/') : `${named('/')}\n${prefixed(children.join('\n'), '  ')}`;
    case 'File':
      return named('');
    case 'TuiMock': {
      // What is typed at the prompt is often the whole of the example.
      const prompt = attr('prompt');
      return blocks([attr('label'), inner, prompt && `**Prompt:** ${prompt}`, attr('caption')]);
    }
    case 'TuiTurn':
      return `**You:** ${inner}`;
    case 'TuiReply':
      return `**Servo:** ${inner}`;
    case 'TuiCommand': {
      const status = attr('status') === 'ok' ? undefined : attr('status');
      const ended = [status, attr('result')].filter(Boolean);
      let line = `**Command:** ${attr('description') ?? ''}`;
      if (ended.length > 0) line += ` (${ended.join(', ')})`;
      const command = attr('command');
      if (command) line += `\n\n\`\`\`bash\n${command}\n\`\`\``;
      return blocks([line, inner]);
    }
    case 'Video':
      return `Video: [${attr('title') ?? ''}](https://getservo.dev/videos/${attr('name') ?? ''}-light.mp4) (${attr('length') ?? ''})`;
    default:
      // Left in sight, so the test that no tag survives names it.
      return `<${name}>${inner}</${name}>`;
  }
}

/** Each line behind `prefix`, an empty one without its trailing space. */
function prefixed(text: string, prefix: string): string {
  return text
    .split('\n')
    .map((line) => (line === '' ? prefix.trimEnd() : `${prefix}${line}`))
    .join('\n');
}

/** Each line of `text` with whether it is part of a fenced block's content. */
function linesInFences(text: string): { line: string; fenced: boolean }[] {
  let open: string | undefined;
  return text.split('\n').map((line) => {
    if (open === undefined) {
      open = fence(line);
      return { line, fenced: false };
    }
    if (closes(line, open)) {
      open = undefined;
      return { line, fenced: false };
    }
    return { line, fenced: true };
  });
}

/** `text` without the indentation its component gave it, or the blank lines around it. */
function dedent(text: string): string {
  const indent = (line: string) => line.length - line.replace(/^ +/, '').length;
  const indents = linesInFences(text)
    .filter(({ line, fenced }) => !fenced && line.trim() !== '')
    .map(({ line }) => indent(line));
  const common = indents.length > 0 ? Math.min(...indents) : 0;
  return text
    .split('\n')
    .map((line) => line.slice(Math.min(common, indent(line))))
    .join('\n')
    .replace(/^\n+/, '')
    .trimEnd();
}

/** Outside fenced blocks, blank lines are emptied and no two follow each other. */
function tidy(text: string): string {
  const kept: string[] = [];
  for (const { line, fenced } of linesInFences(text)) {
    if (fenced || line.trim() !== '') kept.push(line);
    else if (kept.length > 0 && kept[kept.length - 1] !== '') kept.push('');
  }
  return kept.join('\n').trimEnd();
}
