import type * as Servo from "servo-protocol";

/** A stretch of a file with keys in it. What is hidden shows once it is asked for. */
export interface Secret {
  text: string;
  isHidden: boolean;
  /** What it is the value of. */
  name?: string;
}

const KEYS = /^(?:pem|crt|cer|key|p8|pgp|gpg|asc|ssh-key|openssh)$/;
const VALUES = /^(?:dotenv|env|\.env|envrc|npmrc|credentials|secrets?)$/;
/** In these a `$` is a part of the password. */
const LOGINS = /^(?:netrc|pgpass|htpasswd)$/;
const BEGINS = /-----BEGIN [A-Z\d ]{0,40}-----/;
const MARKS = /-----(?:BEGIN|END) [A-Z\d ]{1,60}-----/g;
const TOKEN = /(?<![\w-])eyJ[\w-]{8,}(?:\.[\w-]*){0,4}/g;
/** Where nothing but a token is expected, it may also begin or go on in other ways. */
const ANY_TOKEN = /(?<![\w-])e[yw][\w-]*(?:\.[\w-]*){0,4}|(?<![\w-])[\w-]{20,}(?:\.[\w-]*){0,4}|\.[\w-]{8,}/g;
/** Languages whose code can have a key or a token in it, while no language is known. */
const UNKNOWN = /^(?:|text|txt|plaintext)$/;

/** Whether files in `language` have keys in them. */
export const isOfKeys = (language: string): boolean => KEYS.test(language) || VALUES.test(language) || LOGINS.test(language) || language === "jwt";
export const isSecret = (code: string, language: string): boolean =>
  isOfKeys(language) || (UNKNOWN.test(language) && (BEGINS.test(code) || /^\s*eyJ[\w-]{8}/.test(code) || /(?<![\w-])eyJ[\w-]{8,}\.(?:eyJ|ew)/.test(code)));

/** Values that say nothing that somebody could use. */
const isOpenly = (value: string) => /^(["']?)(?:true|false|null)\1$/i.test(value) || /^("?)(?:\$\{[A-Za-z_]\w*\}|\$[A-Z_][A-Z_\d]*)\1$/.test(value);
/** What a value looks like that has no name, and ends in the sign that names have behind them. */
const isBase64 = (text: string) => /^[A-Za-z\d+/]{12,}={1,2}$/.test(text) && /[a-z]/.test(text) && /[A-Z\d]/.test(text);

/** The lines of `code`, apart where something in them is hidden. */
export function secretsOf(code: string, language: string): Secret[][] {
  const lines = code.split("\n");
  const shown = (text: string): Secret => ({ text, isHidden: false });
  const hidden = (text: string, name?: string): Secret => ({ text, isHidden: true, ...(name ? { name } : {}) });
  const split = (line: string, at: number, name?: string) => {
    const value = line.slice(at).trim();
    const isShown = !value || (!LOGINS.test(language) && isOpenly(value));
    return [...(at ? [shown(line.slice(0, at))] : []), ...(isShown && at < line.length ? [shown(line.slice(at))] : isShown ? [] : [hidden(line.slice(at), name)])];
  };
  /** `line` with all hidden that `sign` finds. */
  const without = (line: string, sign: RegExp) => {
    const all: Secret[] = [];
    let at = 0;
    for (const it of line.matchAll(sign)) {
      if (it.index > at) all.push(shown(line.slice(at, it.index)));
      all.push(hidden(it[0], "the token"));
      at = it.index + it[0].length;
    }
    return at < line.length || !all.length ? [...all, shown(line.slice(at))] : all;
  };
  if (language === "jwt") return lines.map((it) => without(it, ANY_TOKEN));
  if (!VALUES.test(language) && !LOGINS.test(language)) {
    // Outside of its marks, a file of keys has none that could be told apart.
    let label = KEYS.test(language) ? "the key" : null;
    return lines.map((line) => {
      const all: Secret[] = [];
      const rest = (text: string) => {
        if (!text) return;
        if (!label) all.push(...without(text, TOKEN));
        else all.push(/^(?:\\[nr]|[\s"',;])*$/.test(text) || /^(?:Proc-Type|DEK-Info|Version|Comment|Hash): /.test(text) ? shown(text) : hidden(text, label));
      };
      let at = 0;
      for (const it of line.matchAll(MARKS)) {
        rest(line.slice(at, it.index));
        all.push(shown(it[0]));
        at = it.index + it[0].length;
        label = it[0].startsWith("-----B") ? `the ${it[0].slice(11, -5).toLowerCase()}` : KEYS.test(language) ? "the key" : null;
      }
      rest(line.slice(at));
      return all.length ? all : [shown(line)];
    });
  }
  // A value in quotes can have many lines, and a password can stand on the line after its word.
  let quote: { sign: string; name: string } | null = null;
  let isNext = false;
  const closes = (text: string, sign: string) => new RegExp(`(?:^|[^\\\\])${sign}`).test(text);
  return lines.map((line) => {
    if (quote) {
      const { sign, name } = quote;
      if (closes(line, sign)) quote = null;
      return line ? [hidden(line, name)] : [shown(line)];
    }
    if (!line.trim() || /^\s*\[[^\]]*\]\s*$/.test(line)) return [shown(line)];
    if (LOGINS.test(language)) {
      if (line.startsWith("#")) return [shown(line)];
      if (language === "netrc") {
        const was = isNext;
        const at = was ? { index: 0, 0: "" } : /\b(?:password|passwd|account)\b\s*/.exec(line);
        isNext = !!at && !was && at.index + at[0].length === line.length;
        return at ? split(line, at.index + at[0].length, "the password") : [shown(line)];
      }
      const lead = language === "pgpass" ? /^(?:(?:[^:\\]|\\.)*:){4}/.exec(line)?.[0] : /^[^:]*:/.exec(line)?.[0];
      return split(line, lead?.length ?? 0, "the password");
    }
    if (isBase64(line.trim())) return [hidden(line)];
    const [lead, name] = /^\s*(?:[#;]\s*)?(?:export\s+)?["']?([\w.:/@-]+?)["']?\s*(?:=|:(?=\s))\s*/.exec(line) ?? [];
    if (lead !== undefined) {
      const value = line.slice(lead.length);
      const sign = /^(?:"""|'''|["'`])/.exec(value)?.[0];
      if (sign && !closes(value.slice(sign.length), sign)) quote = { sign, name: name! };
      return split(line, lead.length, name);
    }
    // Words for people, unless they name a password, and not a line that nobody can read.
    const told = /^\s*[#;][^=:]*[=:]\s*/.exec(line)?.[0];
    if (told && /pass|pwd|secret|token|key/i.test(told)) return split(line, told.length);
    return /^\s*[#;]/.test(line) ? [shown(line)] : [hidden(line)];
  });
}

/** What a token says about itself that is no secret: how it is signed, and how long it counts. */
export function aboutToken(code: string): { says: string[]; parts: string[] } | null {
  const [token = ""] = code.match(TOKEN) ?? [];
  const [head = "", body = ""] = token.split(".");
  const read = (text: string): Record<string, unknown> | null => {
    try {
      const bytes = Uint8Array.from(atob(text.replace(/-/g, "+").replace(/_/g, "/")), (it) => it.charCodeAt(0));
      const it: unknown = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
      return it && typeof it === "object" && !Array.isArray(it) ? it as Record<string, unknown> : null;
    } catch {
      return null;
    }
  };
  const [about, claims] = [read(head), read(body)];
  if (!about) return null;
  const when = (it: unknown) => (typeof it === "number" && it > 0 && it < 1e11 ? new Date(it * 1000).toLocaleString("en-US", { dateStyle: "medium", timeStyle: "short" }) : null);
  const [began, ends] = [when(claims?.iat), when(claims?.exp)];
  return {
    says: [typeof about.alg === "string" ? `Signed with ${about.alg.slice(0, 20)}` : null, began && `Issued ${began}`, ends && `${Number(claims!.exp) * 1000 < Date.now() ? "Expired" : "Expires"} ${ends}`].filter((it) => it !== null),
    parts: [about, claims].filter((it) => it !== null).map((it) => JSON.stringify(it, null, 2)),
  };
}

/** So many dots stand for a value, however long it is. */
const DOTS = "•".repeat(10);
/** What changed in a file with keys in it, without its values. What is picked of it has none either. Each side is read by itself, as the file was then. */
export const withoutValues = (hunks: Servo.Hunk[], language: string): Servo.Hunk[] =>
  hunks.map((it) => {
    const all = it.lines.map(() => [] as string[]);
    for (const other of ["after", "before"]) {
      const own = it.lines.flatMap((line, n) => (line.side === other ? [] : [n]));
      secretsOf(own.map((n) => it.lines[n]!.text).join("\n"), language).forEach((parts, k) => all[own[k]!]?.push(parts.map((one) => (one.isHidden ? DOTS : one.text)).join("")));
    }
    // A password can stand alone on a line, and its word on the one before, which is not here.
    const isLost = (n: number) => n === 0 && it.before > 1 && it.after > 1 && LOGINS.test(language);
    // A line that both have is hidden where one of them hides it.
    return { ...it, lines: it.lines.map((line, n) => ({ ...line, text: isLost(n) ? DOTS : all[n]!.find((one) => one !== line.text) ?? line.text })) };
  });
/** The lines of `hunks` as they are in `whole`, the same change with all lines of the file. */
export function linesFrom(whole: Servo.Hunk, hunks: Servo.Hunk[]): Servo.Hunk[] {
  const [before, after] = [new Map<number, string>(), new Map<number, string>()];
  const walk = (hunk: Servo.Hunk, heard: (line: Servo.Hunk["lines"][number], was: number, is: number) => void) => {
    let [was, is] = [hunk.before, hunk.after];
    for (const line of hunk.lines) {
      heard(line, was, is);
      if (line.side !== "after") was += 1;
      if (line.side !== "before") is += 1;
    }
  };
  walk(whole, (line, was, is) => (line.side === "before" ? before.set(was, line.text) : after.set(is, line.text)));
  return hunks.map((hunk) => {
    const lines: typeof hunk.lines = [];
    walk(hunk, (line, was, is) => lines.push({ ...line, text: (line.side === "before" ? before.get(was) : after.get(is)) ?? DOTS }));
    return { ...hunk, lines };
  });
}
