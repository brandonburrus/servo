import type { ListItem, PhrasingContent, RootContent, TableRow } from "mdast";

/** What only says how a document looks, and how many arguments go with it. */
const QUIET: Record<string, number> = {
  documentclass: 1, usepackage: 1, RequirePackage: 1, title: 1, author: 1, date: 1, maketitle: 0, label: 1, vspace: 1, hspace: 1, "vspace*": 1, "hspace*": 1, pagestyle: 1, thispagestyle: 1, bibliographystyle: 1, bibliography: 1, setlength: 2, addtolength: 2,
  setcounter: 2, geometry: 1, hypersetup: 1, newpage: 0, clearpage: 0, pagebreak: 0, tableofcontents: 0, noindent: 0, indent: 0, centering: 0, raggedright: 0, hfill: 0, vfill: 0, smallskip: 0, medskip: 0, bigskip: 0, par: 0, tiny: 0, scriptsize: 0,
  footnotesize: 0, small: 0, normalsize: 0, large: 0, Large: 0, LARGE: 0, huge: 0, Huge: 0, bfseries: 0, itshape: 0, ttfamily: 0, hline: 0, toprule: 0, midrule: 0, bottomrule: 0, appendix: 0, frontmatter: 0, mainmatter: 0, backmatter: 0, sloppy: 0,
  protect: 0, null: 0, linewidth: 0, textwidth: 0, cmidrule: 1, cline: 1, graphicspath: 1, theoremstyle: 1, newtheorem: 2, "newtheorem*": 2, selectfont: 0, left: 0, right: 0, leavevmode: 0, nobreak: 0, allowbreak: 0, qed: 0,
};
const LEVELS: Record<string, number> = { part: 1, chapter: 1, section: 2, subsection: 3, subsubsection: 4, paragraph: 4 };
const WORDS: Record<string, string> = {
  LaTeX: "LaTeX", TeX: "TeX", ldots: "…", dots: "…", textellipsis: "…", textbackslash: "\\", textasciitilde: "~", textasciicircum: "^", textbar: "|", textless: "<", textgreater: ">", quad: " ", qquad: "  ", today: "Today", copyright: "©", textregistered: "®",
  texttrademark: "™", textendash: "–", textemdash: "—", S: "§", P: "¶", ss: "ß", ae: "æ", AE: "Æ", o: "ø", O: "Ø", aa: "å", AA: "Å", euro: "€", pounds: "£", textdegree: "°", textbullet: "•", slash: "/", newline: "\n", linebreak: "\n",
};
const ACCENTS: Record<string, string> = { "'": "\u0301", "`": "\u0300", "^": "\u0302", '"': "\u0308", "~": "\u0303", "=": "\u0304", ".": "\u0307", c: "\u0327", v: "\u030c", u: "\u0306", H: "\u030b", k: "\u0328", r: "\u030a" };
const FORMULAS = /^(?:equation|displaymath|math|align|gather|multline|eqnarray|flalign|alignat)\*?$/;
const THROUGH = /^(?:document|center|figure|table|flushleft|flushright|minipage|titlepage|small|footnotesize|multicols|wrapfigure|spacing|onehalfspace|landscape|frame|figure\*|table\*)$/;
const LISTS = /^(?:itemize|enumerate|description|compactitem|compactenum)$/;
const CODE = /^(?:verbatim|lstlisting|minted|Verbatim|alltt)\*?$/;
const QUOTES = /^(?:quote|quotation|verse|abstract)$/;
const CLAIMS = /^(?:theorem|lemma|proposition|corollary|definition|remark|example|proof|claim|conjecture|exercise|solution|note)\*?$/;
/** Deeper than this, or more in number, nothing is read as what it is. */
const DEEPEST = 24;

/** Whether LaTeX is a text with parts, and not a formula. */
export const isPaper = (code: string): boolean =>
  /\\(?:documentclass|usepackage|(?:sub)*section\b|chapter\b|maketitle)|\\begin\{(?:document|itemize|enumerate|description|tabular|figure|table|abstract|quote|center|theorem|lemma|proof|definition|verbatim|lstlisting)\*?\}/.test(code);

/** Reads what LaTeX says, for the same elements that draw Markdown. What it does not know shows as it was written. */
class Reader {
  private counts = [0, 0, 0];
  private macros = "";
  private depth = 0;
  /** How much was looked at for the ends of things, which only a text that nobody means to read makes long. */
  private looked = 0;

  constructor(private readonly text: string) {}

  read(): RootContent[] {
    const text = this.text;
    const begin = text.indexOf("\\begin{document}");
    const lead = begin < 0 ? "" : text.slice(0, begin);
    // As `\def`, since the formulas have some of the names already.
    for (const it of text.matchAll(/\\(?:(?:re|provide)?(?:new)?command|(DeclareMathOperator))\*?\s*\{?\\([A-Za-z]+)\}?(?:\[(\d)\])?(?=\{)/g)) {
      const from = it.index + it[0].length;
      const end = this.closing(text, from);
      if (end < 0 || this.macros.length > 4000) continue;
      const own = text.slice(from, end + 1);
      this.macros += `\\def\\${it[2]}${Array.from({ length: Number(it[3] ?? 0) }, (_, n) => `#${n + 1}`).join("")}${it[1] ? `{\\operatorname${own}}` : own}`;
    }
    const end = text.indexOf("\\end{document}", begin);
    const body = begin < 0 ? text : text.slice(begin + 16, end < 0 ? text.length : end);
    const said = (name: string) => {
      const at = text.search(new RegExp(`\\\\${name}\\s*(?:\\[[^\\]]*\\])?\\{`));
      const from = at < 0 ? -1 : text.indexOf("{", at);
      const to = from < 0 ? -1 : this.closing(text, from);
      return to < 0 ? null : text.slice(from + 1, to).trim();
    };
    const out: RootContent[] = [];
    if (body.includes("\\maketitle") || (lead && said("title") && !body.trim())) {
      const [title, author, date] = [said("title"), said("author"), said("date")];
      if (title) out.push({ type: "heading", depth: 1, children: this.words(title) });
      const by = [author?.replace(/\\and\b/g, ", ").replace(/(?<!\s)\s*\\\\\s*/g, ", "), date?.replace(/\\today\b/, "")].filter(Boolean).join(" · ");
      if (by) out.push({ type: "paragraph", children: [{ type: "emphasis", children: this.words(by) }] });
    }
    return [...out, ...this.blocks(body)];
  }

  /** The end of what the brace or bracket at `from` opens. */
  private closing(text: string, from: number): number {
    const [open, close] = text[from] === "[" ? ["[", "]"] : ["{", "}"];
    let depth = 0;
    for (let at = from; at < text.length && this.looked < 5e6; at += 1) {
      this.looked += 1;
      const it = text[at];
      if (it === "\\") at += 1;
      else if (it === open) depth += 1;
      else if (it === close && (depth -= 1) === 0) return at;
    }
    return -1;
  }
  /** The arguments in braces from `at`, those in brackets before the last of them, and where they end. */
  private given(text: string, at: number, count: number): { all: string[]; notes: string[]; end: number } {
    const all: string[] = [];
    const notes: string[] = [];
    let end = at;
    while (all.length < count) {
      const next = end + /^\s*/.exec(text.slice(end, end + 50))![0].length;
      const isMore = text[next] === "{";
      if (!isMore && !(text[next] === "[" && next - end < 2)) break;
      const to = this.closing(text, next);
      if (to < 0) break;
      (isMore ? all : notes).push(text.slice(next + 1, to));
      end = to + 1;
    }
    // Brackets with no braces after them are words.
    return all.length ? { all, notes, end } : { all, notes: [], end: at };
  }

  private blocks(text: string): RootContent[] {
    if (this.depth > DEEPEST) return [{ type: "paragraph", children: [{ type: "text", value: text }] }];
    this.depth += 1;
    const out: RootContent[] = [];
    let words = "";
    const ends = () => {
      for (const it of words.split(/\n\s*\n|\\par\b/)) {
        const children = this.words(it.trim());
        if (children.some((one) => one.type !== "break" && (one.type !== "text" || one.value.trim()))) out.push({ type: "paragraph", children });
      }
      words = "";
    };
    const marks = /\\begin\{([\w*]+)\}|\\(part|chapter|(?:sub){0,2}section|paragraph)(\*?)(?=\s*[[{])|\\caption\*?(?=\s*[[{])|\\\[|\$\$/g;
    let at = 0;
    for (let it = marks.exec(text); it; it = marks.exec(text)) {
      if (it.index > 0 && text[it.index - 1] === "\\" && text[it.index - 2] !== "\\") continue;
      words += text.slice(at, it.index);
      const [whole, name, level, star] = it;
      const from = it.index + whole.length;
      if (whole === "\\[" || whole === "$$") {
        const to = text.indexOf(whole === "$$" ? "$$" : "\\]", from);
        if (to < 0) words += text.slice(it.index);
        else {
          ends();
          out.push(this.formula(text.slice(from, to)));
        }
        at = to < 0 ? text.length : to + 2;
      } else if (name) {
        const to = this.endOf(text, name, from);
        ends();
        out.push(...this.environment(name, text.slice(from, to < 0 ? text.length : to)));
        at = to < 0 ? text.length : to + name.length + 6;
      } else {
        const { all: [said = ""], end } = this.given(text, from, 1);
        ends();
        if (level) out.push({ type: "heading", depth: LEVELS[level] as 2, children: [...this.numbered(level, !!star), ...this.words(said)] });
        else out.push({ type: "paragraph", children: [{ type: "emphasis", children: this.words(said) }] });
        at = end;
      }
      marks.lastIndex = at;
    }
    words += text.slice(at);
    ends();
    this.depth -= 1;
    return out;
  }
  private numbered(level: string, isBare: boolean): PhrasingContent[] {
    const at = ["section", "subsection", "subsubsection"].indexOf(level);
    if (at < 0 || isBare) return [];
    this.counts[at]! += 1;
    this.counts.fill(0, at + 1);
    return [{ type: "text", value: `${this.counts.slice(0, at + 1).join(".")}  ` }];
  }
  /** Where the environment `name` ends, past those of the same name in it. */
  private endOf(text: string, name: string, from: number): number {
    const marks = new RegExp(`\\\\(begin|end)\\{${name.replace(/\*/g, "\\*")}\\}`, "g");
    marks.lastIndex = from;
    let depth = 1;
    if ((this.looked += text.length - from) > 5e6) return -1;
    for (let it = marks.exec(text); it; it = marks.exec(text)) if ((depth += it[1] === "begin" ? 1 : -1) === 0) return it.index;
    return -1;
  }
  private formula(text: string, name = ""): RootContent {
    const own = text.replace(/\\label\{[^}]*\}|\\(?:nonumber|notag)\b/g, "").trim();
    const inner = /^(?:align|flalign|eqnarray|alignat)/.test(name) ? `\\begin{aligned}${own}\\end{aligned}` : /^(?:gather|multline)/.test(name) ? `\\begin{gathered}${own}\\end{gathered}` : own;
    return { type: "formulaBlock", value: this.macros + inner };
  }

  private environment(name: string, body: string): RootContent[] {
    if (CODE.test(name)) {
      const lead = /^(?:\[[^\]\n]*\])?(?:\{(\w+)\})?[ \t]*\n?/.exec(body)!;
      return [{ type: "code", lang: lead[1] ?? /language=(\w+)/.exec(lead[0])?.[1]?.toLowerCase() ?? null, value: body.slice(lead[0].length).replace(/\n[ \t]*$/, "") }];
    }
    if (FORMULAS.test(name)) return [this.formula(name.startsWith("alignat") ? body.replace(/^\{\d+\}/, "") : body, name)];
    if (LISTS.test(name)) return this.list(name, body);
    if (/^tabular[xy*]?$|^longtable$|^array$/.test(name)) return this.table(name, body);
    if (QUOTES.test(name)) {
      const title: RootContent[] = name === "abstract" ? [{ type: "paragraph", children: [{ type: "strong", children: [{ type: "text", value: "Abstract" }] }] }] : [];
      return [{ type: "blockquote", children: [...title, ...this.blocks(body)] as [] }];
    }
    if (name === "frame") {
      const own = body.replace(/^\s*\[[^\]\n]*\]/, "");
      const { all: [title], end } = /^\s*\{/.test(own) ? this.given(own, 0, 1) : { all: [], end: 0 };
      return [...(title ? [{ type: "heading", depth: 3, children: this.words(title) } as const] : []), ...this.blocks(own.slice(end))];
    }
    if (THROUGH.test(name)) {
      const own = /^(?:figure|table|minipage|wrapfigure)/.test(name) ? body.replace(/^\s*(?:\[[^\]\n]*\])+/, "") : body;
      const count = { minipage: 1, multicols: 1, wrapfigure: 2, spacing: 1 }[name] ?? 0;
      return this.blocks(own.slice(this.given(own, 0, count).end));
    }
    if (CLAIMS.test(name)) {
      const [lead = "", of] = /^\s*\[([^\]\n]*)\]/.exec(body) ?? [];
      const all = this.blocks(body.slice(lead.length));
      const says = `${name.slice(0, 1).toUpperCase()}${name.replace("*", "").slice(1)}${of ? ` (${of})` : ""}. `;
      const title: PhrasingContent = { type: "strong", children: [{ type: "text", value: says }] };
      const [first] = all;
      if (first?.type === "paragraph") first.children.unshift(title);
      else all.unshift({ type: "paragraph", children: [title] });
      return all;
    }
    return [{ type: "code", lang: "latex", value: `\\begin{${name}}${body}\\end{${name}}` }];
  }

  private list(name: string, body: string): RootContent[] {
    // The items of a list within belong to that one.
    const starts: number[] = [];
    let depth = 0;
    for (const it of body.matchAll(/\\(begin|end)\{[\w*]+\}|\\item\b/g)) {
      if (it[1]) depth += it[1] === "begin" ? 1 : -1;
      else if (depth === 0) starts.push(it.index);
    }
    const before = this.blocks(body.slice(0, starts[0] ?? body.length).replace(/^\s*\[[^\]\n]*\]/, ""));
    if (!starts.length) return before;
    const children = starts.map((at, n): ListItem => {
      const own = body.slice(at + 5, starts[n + 1] ?? body.length);
      const [lead = "", label] = /^\s*\[([^\]]*)\]/.exec(own) ?? [];
      const all = this.blocks(own.slice(lead.length));
      if (label) {
        const title: PhrasingContent[] = [{ type: "strong", children: this.words(label) }, { type: "text", value: "  " }];
        const [first] = all;
        if (first?.type === "paragraph") first.children.unshift(...title);
        else all.unshift({ type: "paragraph", children: title });
      }
      return { type: "listItem", spread: false, children: all as [] };
    });
    return [...before, { type: "list", ordered: /enum/.test(name), start: 1, spread: false, children }];
  }

  private table(name: string, body: string): RootContent[] {
    const given = this.given(body, 0, /[xy*]$/.test(name) ? 2 : 1);
    const sides = (given.all.at(-1) ?? "").replace(/[@>!<]\{[^}]*\}|\{[^}]*\}|[^lcrpmbX]/g, "");
    const rows = this.apart(body.slice(given.end), "\\\\").map((row) => row.replace(/^\[[^\]\n]*\]/, "").replace(/\\(?:hline|toprule|midrule|bottomrule|endhead|endfirsthead|endfoot|(?:cline|cmidrule)(?:\([^)]*\))?\{[^}]*\})/g, "").trim()).filter(Boolean);
    const width = Math.min(50, Math.max(1, ...rows.slice(0, 2000).map((row) => this.apart(row, "&").length)));
    if (!rows.length) return [];
    const children = rows.map((row): TableRow => {
      const cells = this.apart(row, "&").slice(0, width).flatMap((it) => {
        const own = it.trim();
        const { all: [count, , said], end } = own.startsWith("\\multicolumn") ? this.given(own, 12, 3) : { all: [], end: 0 };
        return said !== undefined ? [said + own.slice(end), ...Array<string>(Math.max(0, Math.min(width, Number(count) || 1) - 1)).fill("")] : [it];
      });
      return { type: "tableRow", children: Array.from({ length: width }, (_, n) => ({ type: "tableCell", children: this.words((cells[n] ?? "").trim()) })) };
    });
    return [{ type: "table", align: Array.from({ length: width }, (_, n) => (sides[n] === "r" ? "right" : sides[n] === "c" ? "center" : null)), children }];
  }

  /** `text` at each `sign` that is in no braces. */
  private apart(text: string, sign: string): string[] {
    const all: string[] = [];
    let [depth, from] = [0, 0];
    for (let at = 0; at < text.length; at += 1) {
      if (depth <= 0 && text.startsWith(sign, at)) {
        all.push(text.slice(from, at));
        from = at + sign.length;
        at = from - 1;
      } else if (text[at] === "\\") at += 1;
      else if (text[at] === "{") depth += 1;
      else if (text[at] === "}") depth -= 1;
    }
    return [...all, text.slice(from)];
  }

  /** The words of a paragraph. */
  private words(source: string): PhrasingContent[] {
    const out: PhrasingContent[] = [];
    if (this.depth > DEEPEST) return [{ type: "text", value: source }];
    this.depth += 1;
    const text = source.replace(/(?<![ \t])[ \t]*\n\s*/g, " ");
    const put = (value: string) => {
      const last = out.at(-1);
      if (last?.type === "text") last.value += value;
      else if (value) out.push({ type: "text", value });
    };
    const code = (value: string) => out.push({ type: "inlineCode", value });
    const marks = /\\([a-zA-Z]+\*?|[^a-zA-Z])\s*|\$|[{}~]|``|''|---?|[^\\${}~`'-]+|[`'-]/g;
    for (let it = marks.exec(text); it; it = marks.exec(text)) {
      const [whole, name] = it;
      const from = it.index + whole.length;
      const go = (to: number) => (marks.lastIndex = to);
      if (whole === "$") {
        const to = this.dollar(text, from);
        if (to < 0) put("$");
        else {
          out.push({ type: "formula", value: this.macros + text.slice(from, to) });
          go(to + 1);
        }
      } else if (whole === "~") put("\u00a0");
      else if (whole === "``") put("“");
      else if (whole === "''") put("”");
      else if (whole === "'") put("’");
      else if (whole === "`") put("‘");
      else if (whole === "--") put("–");
      else if (whole === "---") put("—");
      else if (whole === "{" || whole === "}") continue;
      else if (name === undefined) put(whole);
      else if (name === "(") {
        const to = text.indexOf("\\)", from);
        if (to < 0) put("(");
        else {
          out.push({ type: "formula", value: this.macros + text.slice(from, to) });
          go(to + 2);
        }
      } else if (name === "\\") {
        out.push({ type: "break" });
        go(from + (/^\[-?[\d.]+[a-z]{2}\]/.exec(text.slice(from, from + 12))?.[0].length ?? 0));
      }
      else if (/^[%$&#_{}]$/.test(name)) put(name + whole.slice(2));
      else if (/^[ ,;:!/@-]$/.test(name)) put(/[ ,;:]/.test(name) ? " " : "");
      else if (Object.hasOwn(ACCENTS, name) && /^\{?\\?[A-Za-z]/.test(text.slice(from, from + 3))) {
        const [all, letter] = /^\{?\\?([A-Za-z])\}?/.exec(text.slice(from, from + 5))!;
        put((letter! + ACCENTS[name]!).normalize("NFC"));
        go(from + all.length);
      } else if (Object.hasOwn(WORDS, name)) {
        if (WORDS[name] === "\n") out.push({ type: "break" });
        // A space after such a word only ends its name.
        else put(WORDS[name]!);
        if (text.startsWith("{}", from)) go(from + 2);
      } else if (Object.hasOwn(QUIET, name)) go(QUIET[name] ? this.given(text, from, QUIET[name]!).end : from);
      else if (name === "verb") {
        const to = text.indexOf(text[from] ?? "", from + 1);
        if (to > 0) code(text.slice(from + 1, to));
        go(to > 0 ? to + 1 : from);
      } else {
        const { all, notes, end } = this.given(text, from, /^(?:href|textcolor|colorbox|newcommand|renewcommand)$/.test(name) ? 2 : 1);
        const inner = all[0] ?? "";
        if (/^(?:textbf|strong)$/.test(name)) out.push({ type: "strong", children: this.words(inner) });
        else if (/^(?:emph|textit|textsl|underline)$/.test(name)) out.push({ type: "emphasis", children: this.words(inner) });
        else if (/^(?:texttt|lstinline|path|includegraphics)$/.test(name)) code(inner.replace(/\\([%$&#_{}])/g, "$1"));
        else if (/^(?:text|textrm|textsc|textsf|textnormal|mbox|hbox|fbox|uppercase)$/.test(name)) out.push(...this.words(inner));
        else if (name === "href" || name === "url") out.push({ type: "link", url: inner.replace(/\\([%#&_])/g, "$1"), children: name === "url" ? [{ type: "text", value: inner }] : this.words(all[1] ?? inner) });
        else if (name === "textcolor" || name === "colorbox") out.push(...this.words(all[1] ?? ""));
        else if (name === "footnote") out.push({ type: "text", value: " (" }, ...this.words(inner), { type: "text", value: ")" });
        else if (/^(?:cite\w*|parencite|textcite|ref|eqref|autoref|cref|Cref|pageref)\*?$/.test(name)) put(`[${[inner, ...notes].join(", ")}]`);
        else if (!/^(?:re)?newcommand\*?$/.test(name)) code(text.slice(it.index, all.length ? end : it.index + name.length + 1));
        go(all.length ? end : from);
        if (!all.length && /\s$/.test(whole)) put(" ");
      }
    }
    this.depth -= 1;
    return out;
  }
  private dollar(text: string, from: number): number {
    for (let at = from; at < text.length; at += 1) {
      if (text[at] === "\\") at += 1;
      else if (text[at] === "$") return at;
    }
    return -1;
  }
}

/** Comments go, but not a percent sign, and not in code. */
const withoutComments = (code: string) =>
  code.replace(/(\\begin\{(verbatim|lstlisting|minted)\}[^]*?\\end\{\2\}|\\(?:url|href|path|nolinkurl|lstinline)\{[^}\n]*\}|\\(?:verb\*?|lstinline)([^\sA-Za-z*{[])[^\n]*?\3|\\[^])|^[ \t]*%[^\n]*\n|%[^\n]*/gm, (_, keeps?: string) => keeps ?? "");

export const paperOf = (code: string): RootContent[] => new Reader(withoutComments(code.replace(/\r\n?/g, "\n"))).read();
