import type { List, ListItem, Nodes, Paragraph, PhrasingContent, RootContent, Table } from "mdast";
import { Fragment, type ReactNode, createContext, createElement, memo, useContext, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { type Kind, kindOf, wholeLines } from "../model/blocks";
import { type Colored, colored, inked } from "../model/colors";
import { drawerOf, isClosed } from "../model/diagram";
import { apart as foldersOf } from "../model/files";
import { type Value, frontOf, withoutFront } from "../model/front";
import { isFormulaFence } from "../model/formula";
import { Growing } from "../model/growing";
import { type Named, type Tag, isPhrase, namedIn, paragraphs } from "../model/html";
import { type PullLink, apart, joined, pullOf, spansOf } from "../model/pull-links";
import { alertOf, destination, isTitle, parse, plain, settled } from "../model/rich";
import { spelled, spelledCode } from "../model/seen";
import { isSecret } from "../model/secrets";
import { withSwatches } from "../model/swatches";
import { type Sort, askedFor, colorOf, commitAt, csvOf, fenceOf, nextSort, orderOf, piecesOf, placeIn, tableSource } from "../model/spoken";
import { capital, language } from "../model/words";
import { Diagram } from "./Diagram";
import { FileIcon, Named as WithIcon } from "./FileIcon";
import { Icon, Ui } from "./icons";
import { Beside } from "./PickedBar";
import { PullBox, PullRef, PullsNear } from "./PullLinks";
import { Special } from "./Blocks";
import { CopyButton, useCut } from "./Box";
import { Formula } from "./Formula";
import { useCopy } from "./Parts";
import { MenuItem, useMenuKeys } from "./RowMenu";
import { SpokenRef, Twins, opens, useSpoken } from "./SpokenLinks";

/** Where the parts that just came begin in the source, for text that is still written. */
const Fresh = createContext<number[]>([]);
export const OpenLink = createContext<(url: string) => void>(() => {});
const NONE: number[] = [];
const NO_TWINS: ReadonlyMap<string, string> = new Map();
const Names = createContext<Named & { id: string }>({ links: new Map(), notes: [], id: "" });
export const InLink = createContext(false);
/** What a link inside of what is shown does, such as one to another part of a plan. */
export const Inward = createContext<(link: string) => (() => void) | null>(() => null);
/** Whether a fence can still be open: that of the last part of a text that is still written. */
export const Unended = createContext(false);
/** The text that the parts are read from. */
const Source = createContext<{ readonly current: string }>({ current: "" });
/** Where the pictures of a file of the project come from. A reply has none. */
export const Pictures = createContext<{ isLight: boolean; of: (link: string) => Promise<string | null> } | null>(null);
/** A part fades in for 250 ms. After that it is text like the rest. */
const FADE = 400;

/** Files with one name in what is said, by their paths, with as much of their folders as tells them apart. */
function twinsIn(root: Nodes): ReadonlyMap<string, string> {
  const paths = new Set<string>();
  const see = (it: Nodes) => {
    if (it.type === "inlineCode") {
      const name = askedFor(it.value);
      if (name) paths.add(name);
    } else if (it.type === "text") for (const { name } of piecesOf(it.value)) name && paths.add(name);
    else if ("children" in it) it.children.forEach(see);
  };
  see(root);
  const all = [...paths];
  const folders = foldersOf(all);
  return new Map(all.flatMap((it, n) => (folders[n] && it.includes("/") ? [[it, folders[n]!]] : [])));
}

/** Markdown as elements. The tags that GitHub knows become elements too, and other HTML shows as the text that it is. */
export const Rich = memo(function Rich({ text: all, isLive = false, order }: { text: string; isLive?: boolean; order?: number }) {
  const text = isLive ? settled(all) : all;
  const id = useId();
  const [growing] = useState(() => new Growing());
  // Even lines would move words that are read already. What came that way stays as it is.
  const [hasGrown] = useState(isLive);
  const source = useRef(text);
  source.current = text;
  const isNear = useContext(PullsNear) !== null;
  const { root, names, said, twins } = useMemo(() => {
    const root = growing.read(text);
    const names = { ...namedIn(root), id };
    // A name that comes later changes what was said before it.
    return { root, names, said: [...names.links.keys(), ...names.notes.map((it) => it.identifier)].join(), twins: isNear ? twinsIn(root) : NO_TWINS };
  }, [text, id, isNear]);
  const came = useRef<{ from: number; at: number }[]>([]);
  const length = useRef(isLive ? 0 : text.length);
  if (isLive && text.length > length.current) {
    const now = performance.now();
    came.current = [...came.current.filter((it) => now - it.at < FADE), { from: length.current, at: now }];
  } else if (!isLive) came.current = [];
  length.current = text.length;
  const fresh = came.current.map((it) => it.from);
  return (
    <Source.Provider value={source}><Twins.Provider value={twins}><Names.Provider value={names}><div className={hasGrown ? "md grown" : "md"} data-b={order}>
      {root.children.map((it, at) => {
        const end = it.position?.end.offset ?? 0;
        const isFresh = fresh.length > 0 && end > fresh[0]!;
        return (
          <Fresh.Provider key={at} value={isFresh ? fresh : NONE}>
            <Unended.Provider value={isLive && at === root.children.length - 1 && !isClosed(text.slice(it.position?.start.offset ?? 0, end))}>
              <Block it={it} source={`${said}\n${text.slice(it.position?.start.offset ?? 0, end)}`} at={it.position?.start.offset ?? 0} />
            </Unended.Provider>
          </Fresh.Provider>
        );
      })}
      {names.notes.length > 0 && <Notes />}
    </div></Names.Provider></Twins.Provider></Source.Provider>
  );
});

/** Lines of the source, counted from 0. */
export interface LineSpan {
  a: number;
  b: number;
  /** Only these words of them. */
  words?: string;
}

/** The lines, from 1, that something is written on, for what is selected in it. */
const written = (it: { position?: Nodes["position"] }) => (it.position ? { "data-l": `${it.position.start.line}-${it.position.end.line}` } : {});

/** The text that is selected in `root`, and the lines that it is written on. */
function selectedIn(root: HTMLElement): { range: Range; span: LineSpan } | null {
  const all = getSelection();
  if (!all?.rangeCount || all.isCollapsed || !all.getRangeAt(0).intersectsNode(root)) return null;
  const range = all.getRangeAt(0);
  const texts = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  let first: [Text, number] | null = null;
  let last: [Text, number] | null = null;
  for (let node = texts.nextNode() as Text | null; node; node = texts.nextNode() as Text | null) {
    if (!range.intersectsNode(node) || node.parentElement!.closest("button,.mk,.cbh,legend,.beside-pick")) continue;
    const from = node === range.startContainer ? range.startOffset : 0;
    const to = node === range.endContainer ? range.endOffset : node.length;
    if (!node.data.slice(from, to).trim()) continue;
    first ??= [node, from];
    last = [node, to];
  }
  if (!first || !last) return null;
  // Only what is in the file, also when the pointer went on past it.
  all.setBaseAndExtent(...first, ...last);
  const linesOf = ([node]: [Text, number]) => node.parentElement!.closest<HTMLElement>("[data-l]")?.dataset.l?.split("-").map(Number);
  const [a, b] = [linesOf(first)?.[0], linesOf(last)?.[1]];
  const words = all.toString().trim();
  return a && b && words ? { range: all.getRangeAt(0).cloneRange(), span: { a: a - 1, b: b - 1, words } } : null;
}

/** A Markdown file, whose parts can be picked, and any text in it. Each stands for the lines that it is written on. */
export const Doc = memo(function Doc({ text, picked, pick, children }: {
  text: string; picked: LineSpan | null; pick: (it: LineSpan | null, isMore: boolean) => void;
  /** What stands beside the picked parts. */
  children?: ReactNode;
}) {
  const end = useRef<HTMLSpanElement>(null);
  const [span, setSpan] = useState<{ top: number; bottom: number } | null>(null);
  const range = useRef<Range | null>(null);
  /** Whether a press only lets go of the text that was selected. */
  const letsGo = useRef(false);
  const now = useRef({ picked, pick });
  now.current = { picked, pick };
  useEffect(() => {
    const root = end.current!.parentElement!;
    let isDown = false;
    const down = (event: MouseEvent) => {
      if (event.button !== 0 || (event.target as Element).closest(".beside-pick,button,summary,input")) return;
      isDown = true;
      letsGo.current = now.current.picked?.words !== undefined;
      if (letsGo.current) now.current.pick(null, false);
    };
    const up = () => {
      if (!isDown) return;
      isDown = false;
      // A press on selected text lets go of it only after this.
      setTimeout(() => {
        const found = root.isConnected ? selectedIn(root) : null;
        if (!found) return;
        range.current = found.range;
        now.current.pick(found.span, false);
      });
    };
    root.addEventListener("mousedown", down);
    window.addEventListener("mouseup", up);
    return () => {
      root.removeEventListener("mousedown", down);
      window.removeEventListener("mouseup", up);
    };
  }, []);
  const words = picked?.words;
  // It stays marked while the owner writes a comment, which takes the page's own selection away.
  useLayoutEffect(() => {
    if (words === undefined || !range.current || typeof Highlight === "undefined") return;
    CSS.highlights.set("picked", new Highlight(range.current));
    return () => void CSS.highlights.delete("picked");
  }, [words, picked?.a, picked?.b]);
  // How high the parts are is only known once they are drawn, and changes with the panel and what is in them.
  useLayoutEffect(() => {
    if (!picked) return setSpan(null);
    const parts = [...end.current!.parentElement!.querySelectorAll<HTMLElement>(":scope > .bk")];
    const see = () => {
      if (words !== undefined) {
        const root = end.current!.parentElement!;
        const own = range.current?.getBoundingClientRect();
        const by = root.scrollTop - root.getBoundingClientRect().top;
        return setSpan(own?.height ? { top: own.top + by, bottom: own.bottom + by } : null);
      }
      const on = parts.filter((it) => it.classList.contains("on"));
      const [first, last] = [on[0], on.at(-1)];
      const next = first && last ? { top: first.offsetTop, bottom: last.offsetTop + last.offsetHeight } : null;
      setSpan((was) => (was?.top === next?.top && was?.bottom === next?.bottom ? was : next));
    };
    see();
    const eye = new ResizeObserver(see);
    for (const it of parts) eye.observe(it);
    return () => eye.disconnect();
  }, [picked?.a, picked?.b, words, text]);
  const id = useId();
  const { front, root, names } = useMemo(() => {
    const front = frontOf(text);
    const root = parse(withoutFront(text, front));
    return { front, root, names: { ...namedIn(root), id } };
  }, [text, id]);
  const part = (key: React.Key, a: number, b: number, drawn: ReactNode) => {
    const isOn = !!picked && words === undefined && a >= Math.min(picked.a, picked.b) && b <= Math.max(picked.a, picked.b);
    const press = (isMore: boolean) => pick(isOn && !isMore ? null : { a, b }, isMore);
    return (
      <div
        key={key} data-l={`${a + 1}-${b + 1}`} className={`bk ${isOn ? "on" : ""}`} role="group" tabIndex={0} aria-label={`Lines ${a + 1} to ${b + 1}${isOn ? ", selected" : ""}`}
        onClick={(event) => {
          // What is in it keeps its own use, and so does text that was selected to copy it.
          if (letsGo.current) return void (letsGo.current = false);
          if (!(event.target as Element).closest("a,button,summary,input") && getSelection()?.isCollapsed !== false) press(event.shiftKey);
        }}
        onKeyDown={(event) => {
          if (event.target !== event.currentTarget || (event.key !== "Enter" && event.key !== " ")) return;
          event.preventDefault();
          press(event.shiftKey);
        }}
      >
        {drawn}
      </div>
    );
  };
  return (
    <Names.Provider value={names}>
      {front && part("front", 0, front.lines - 1, (
        <details className="fmf">
          <summary><span className="chev"><Icon of="CHEV" /></span><span>Properties</span></summary>
          {front.rows
            ? <dl className="fmat" aria-label="Properties">{front.rows.map(({ name, value }, n) => <div key={n}><dt>{spelled(name)}</dt><dd><Property of={value} /></dd></div>)}</dl>
            : <Code code={front.source} language="yaml" first={2} />}
        </details>
      ))}
      {root.children.map((it, at) => {
        // They are drawn where something names them.
        if (it.type === "definition" || it.type === "footnoteDefinition") return null;
        const [a, b] = [(it.position?.start.line ?? 1) - 1, (it.position?.end.line ?? 1) - 1];
        return part(at, a, b, <Block it={it} source={text.slice(it.position?.start.offset ?? 0, it.position?.end.offset ?? 0)} at={it.position?.start.offset ?? 0} />);
      })}
      {names.notes.length > 0 && <Notes />}
      <span ref={end} hidden />
      {picked && span && <Beside {...span}>{children}</Beside>}
    </Names.Provider>
  );
});

/** What a property at the top of a file says. An address in it is a link. */
function Property({ of }: { of: Value }) {
  const said = (text: string) => (destination(text) ? <Link to={text} text={text}>{spelled(text)}</Link> : spelled(text));
  switch (of.is) {
    case "text": return said(of.text);
    case "list": return of.items.map((it, n) => <Fragment key={n}>{n > 0 && ", "}{said(it)}</Fragment>);
    case "source": return <pre>{spelledCode(of.text)}</pre>;
  }
}

const jump = (id: string) => (event: React.MouseEvent) => {
  event.preventDefault();
  document.getElementById(id)?.scrollIntoView({ block: "center" });
};

/** The footnotes, below everything else as on GitHub. */
function Notes() {
  const { notes, id } = useContext(Names);
  return (
    <section className="fnotes" aria-label="Footnotes">
      {notes.map((it, at) => (
        <div key={it.identifier} {...written(it)} id={`${id}n${at}`} className="li">
          <span className="mk">{at + 1}.</span>
          <div className="mdin2"><Blocks of={it.children} /></div>
          <a href={`#${id}r${at}`} className="a" aria-label={`Back to footnote ${at + 1} in the text`} onClick={jump(`${id}r${at}`)}>↩</a>
        </div>
      ))}
    </section>
  );
}

/** One part of the text. The same source is the same part, so a reply that grows draws only its end. */
const Block = memo(
  function Block({ it }: { it: RootContent; source: string; at: number }): ReactNode {
    switch (it.type) {
      case "paragraph":
        return isTitle(it) ? <Title level={3} isLoose>{it.children}</Title> : <Words it={it} />;
      case "heading": return <Title level={it.depth}>{it.children}</Title>;
      case "list": return <Items list={it} />;
      case "table": return <Grid table={it} />;
      case "code": {
        const { start, end } = it.position ?? {};
        // A fence has a line of its own before the code.
        const isFenced = !!start && end!.line - start.line > it.value.split("\n").length - 1;
        return <Code code={it.value} {...fenceOf(it)} first={start && start.line + (isFenced ? 1 : 0)} />;
      }
      case "formulaBlock": return <Formula code={it.value} isBlock />;
      case "thematicBreak":
        return <hr style={{ width: "100%", height: 1, border: 0, marginBottom: 0, background: "var(--hair)" }} />;
      case "blockquote": {
        const alert = alertOf(it);
        return (
          <div className={`qt ${alert ? "al" : ""}`}>
            {alert && <span className="lb">{capital(alert.alert)}</span>}
            <Blocks of={alert?.children ?? it.children} />
          </div>
        );
      }
      case "tag": return <Element tag={it} />;
      // They are drawn where something names them.
      case "definition":
      case "footnoteDefinition": return null;
      default: return <p className="px">{plain(it)}</p>;
    }
  },
  (one, other) => one.source === other.source && one.at === other.at,
);

export const Blocks = ({ of }: { of: RootContent[] }) =>
  of.map((it, at) => (
    <Block key={at} it={it} source={`${JSON.stringify(it.position)}${plain(it as Nodes)}`} at={at} />
  ));

/** A loose one is only a bold line, which no link names. */
const Title = ({ level, isLoose, children }: { level: number; isLoose?: boolean; children: PhrasingContent[] }) => (
  <div role="heading" data-loose={isLoose} aria-level={level} className={`hx h${Math.min(level, 4)}`}><Spans of={children} /></div>
);

/** A paragraph. In a conversation, links to pull requests that have a line for themselves stand as rows between its words. */
function Words({ it }: { it: Paragraph }) {
  const isNear = useContext(PullsNear) !== null;
  const parts = useMemo(() => (isNear ? apart(it.children) : null), [it, isNear]);
  const own = (of: PhrasingContent[], key?: number) => <p key={key} {...written(it)} className="px"><Spans of={of} /></p>;
  if (!parts) return own(it.children);
  return parts.map(({ links, words }, n) => (links.length ? (
    <PullBox key={n} links={links}>
      <p className="px">{links.map((link, at) => <Fragment key={at}>{at > 0 && <br />}<PullRef link={link} /></Fragment>)}</p>
    </PullBox>
  ) : own(words, n)));
}

/** The pull request that is all that an item of a list says. */
function onlyPull({ item, mark }: { item: ListItem; mark: string }): PullLink | null {
  const [only, ...rest] = item.children;
  if (mark !== "•" || item.checked != null || rest.length || only?.type !== "paragraph") return null;
  const parts = apart(only.children);
  return parts?.length === 1 && parts[0]!.links.length === 1 ? parts[0]!.links[0]! : null;
}

/** All items of a list and of the lists in it, each moved in by how deep it is. */
function Items({ list }: { list: List }) {
  const rows: { item: ListItem; depth: number; mark: string }[] = [];
  const add = (it: List, depth: number) =>
    it.children.forEach((item, at) => {
      rows.push({ item, depth, mark: it.ordered ? `${(it.start ?? 1) + at}.` : "•" });
      for (const inner of item.children) if (inner.type === "list") add(inner, depth + 1);
    });
  add(list, 0);
  const isNear = useContext(PullsNear) !== null;
  // Items after each other that only name a pull request share a box.
  const groups: { links: PullLink[]; rows: typeof rows }[] = [];
  for (const row of rows) {
    const link = isNear ? onlyPull(row) : null;
    const last = groups.at(-1);
    if (last && (link ? last.links.length && last.rows[0]!.depth === row.depth : !last.links.length)) {
      last.rows.push(row);
      if (link) last.links.push(link);
    } else groups.push({ links: link ? [link] : [], rows: [row] });
  }
  const drawn = ({ item, depth, mark }: (typeof rows)[number], at: number) => (
    <div key={at} {...written(item)} role="listitem" className="li" style={{ paddingLeft: depth * 22 }}>
      {item.checked != null ? (
        <span className={`bx ${item.checked ? "on" : ""}`} role="img" aria-label={item.checked ? "Done" : "Not done"}>
          {item.checked && (
            <svg aria-hidden width="11" height="11" viewBox="0 0 16 16" fill="none" strokeWidth="2.6" strokeLinecap="round" strokeLinejoin="round">
              <path d="m3.4 8.4 3 3 6.2-6.8" />
            </svg>
          )}
        </span>
      ) : <span className="mk">{mark}</span>}
      <div style={{ flex: 1, minWidth: 0 }}>
        {item.children.map((it, n) =>
          it.type === "list" ? null
          : it.type === "paragraph" ? <div key={n} style={n ? { marginTop: ".5em" } : {}}><Spans of={it.children} /></div>
          : <div key={n} style={{ marginTop: ".6em" }}><Blocks of={[it]} /></div>,
        )}
      </div>
    </div>
  );
  return (
    <div role="list" className="lx">
      {groups.map(({ links, rows }, n) => (links.length ? (
        <PullBox key={n} links={links}>{rows.map(drawn)}</PullBox>
      ) : <Fragment key={n}>{rows.map(drawn)}</Fragment>))}
    </div>
  );
}

/** A table. In a conversation, a press on a title sorts by it, and the whole can be copied. With `most`, a long one is cut. */
export function Grid({ table, most = false, copies }: {
  table: Table; most?: boolean;
  /** What is copied with the rows in an order, for a table that was not written as Markdown. */
  copies?: { markdown: (order: number[]) => string; csv: (order: number[]) => string };
}) {
  const [head, ...rows] = table.children;
  const isNear = useContext(PullsNear) !== null;
  const source = useContext(Source);
  const [sort, setSort] = useState<Sort>(null);
  const side = (at: number) => {
    const it = table.align?.[at];
    return it === "right" || it === "center" ? it : undefined;
  };
  const order = useMemo(
    () => (sort ? orderOf(rows.map((it) => (it.children[sort.column] ? plain(it.children[sort.column]!) : "")), sort.isDown) : rows.map((_, n) => n)),
    [table, sort],
  );
  const canSort = isNear && rows.length > 1;
  const own = useRef<HTMLDivElement>(null);
  const cut = useCut(most ? rows.length : 0, own, { what: "row" });
  const drawn = (
    <div className="tb">
      <table>
        <thead>
          <tr {...(head ? written(head) : {})}>{head?.children.map((it, at) => {
            const isOn = sort?.column === at;
            if (!canSort) return <th key={at} scope="col" className={side(at)}><Spans of={it.children} /></th>;
            const title = plain(it);
            return (
              <th key={at} scope="col" className={side(at)} aria-sort={isOn ? (sort.isDown ? "descending" : "ascending") : undefined}>
                <button type="button" className={`gst ${isOn ? "on" : ""}`} title={title ? `Sort by ${spelled(title)}` : "Sort"} onClick={() => setSort(nextSort(sort, at))}>
                  <InLink.Provider value><span><Spans of={it.children} /></span></InLink.Provider>
                  <Ui of={isOn && sort.isDown ? "chevron-down" : "chevron-up"} size={12} />
                </button>
              </th>
            );
          })}</tr>
        </thead>
        <tbody>
          {order.map((y, at) => (
            <tr key={y} hidden={cut.isOut(at)} {...written(rows[y]!)}>{rows[y]!.children.map((it, at) => <td key={at} className={side(at)}><Spans of={it.children} /></td>)}</tr>
          ))}
        </tbody>
      </table>
    </div>
  );
  if (!isNear || !head) return drawn;
  return (
    <div className="tbw" ref={own} data-seek={cut.button ? true : undefined}>
      {drawn}
      {cut.button}
      <CopyTable
        markdown={() => copies?.markdown(order) ?? tableSource(table, order, source.current)}
        csv={() => copies?.csv(order) ?? csvOf([head, ...order.map((y) => rows[y]!)].map((row) => row.children.map(plain)))}
      />
    </div>
  );
}

/** The button on the edge of a table, and the two forms that it copies. */
function CopyTable({ markdown, csv }: { markdown: () => string; csv: () => string }) {
  const [isOpen, setOpen] = useState(false);
  const [isDone, copyMarkdown] = useCopy(markdown);
  const [isCsvDone, copyCsv] = useCopy(csv);
  const keys = useMenuKeys<HTMLDivElement>(isOpen);
  const pick = (copy: () => void) => () => {
    setOpen(false);
    copy();
  };
  const hasCopied = isDone || isCsvDone;
  return (
    <div className={`tbc ${isOpen || hasCopied ? "on" : ""}`} onKeyDown={(event) => {
      if (event.key !== "Escape" || !isOpen) return;
      event.stopPropagation();
      setOpen(false);
    }}>
      {isOpen && <button type="button" className="veil" aria-label="Close" onClick={() => setOpen(false)} />}
      <button type="button" className={`ib sm ${isOpen || hasCopied ? "on" : ""}`} aria-label="Copy this table" title="Copy this table" aria-expanded={isOpen} onClick={() => setOpen(!isOpen)}>
        <Icon of={hasCopied ? "CHECK" : "COPY"} />
      </button>
      <div {...keys} className={`glass pop tr ${isOpen ? "on" : ""}`} role="menu" aria-label="Copy this table" inert={!isOpen}>
        <MenuItem name="Copy as Markdown" icon="file" pick={pick(copyMarkdown)} />
        <MenuItem name="Copy as CSV" icon="table" pick={pick(copyCsv)} />
      </div>
    </div>
  );
}

/** What a color looks like, before its name. */
const Swatch = ({ is }: { is: string }) => <i className="swc" style={{ "--is": is } as React.CSSProperties} />;

/** A line that says the same is not drawn again while more code comes. */
const CodeLine = memo(
  ({ line, number, isOut }: { line: Colored[]; number?: number; isOut: boolean }) => (
    <div hidden={isOut} {...(number ? { "data-l": `${number}-${number}` } : {})} style={{ minHeight: 20 }}>
      {line.map((it, n) => <Fragment key={n}>{it.swatch && <Swatch is={it.swatch} />}<span style={inked(it.color)}>{it.text}</span></Fragment>)}
    </div>
  ),
  (one, other) => one.number === other.number && one.isOut === other.isOut && one.line.length === other.line.length
    && one.line.every((it, at) => it.text === other.line[at]!.text && it.color === other.line[at]!.color && it.swatch === other.line[at]!.swatch),
);

/** A block of code. In a conversation, one that is more than its lines shows as what it is. */
export function Code({ code, language: name, file = null, first }: { code: string; language: string | null; file?: string | null; first?: number | undefined }) {
  const isNear = useContext(PullsNear) !== null;
  const isOpen = useContext(Unended);
  const title = (file || name) && (file ? <FileTitle file={file} /> : <WithIcon language={name!} says={language(name!)} />);
  // While it is written, the first kind that it has stays, and with it what the owner opened. Only these two can turn out to be none.
  const held = useRef<Kind | null>(null);
  const whole = isOpen ? wholeLines(code) : code;
  // Values stay hidden wherever a block shows, but for one whose lines the owner comments on.
  const isKept = useMemo(() => first === undefined && isSecret(code, name?.toLowerCase() ?? ""), [first, code, name]);
  const now = useMemo(() => (isNear && !isKept ? kindOf(whole, name) : null), [isKept, isNear, whole, name]);
  const isLoose = (it: Kind | null) => it === "diff" || it === "table";
  const kind = isKept ? "secret" : isOpen && held.current && !isLoose(held.current) ? held.current : now;
  held.current = kind;
  if (!isOpen && !file && isFormulaFence({ lang: name, value: code })) return <Formula code={code} isBlock />;
  if (kind) return <Special kind={kind} code={isLoose(kind) ? whole : code} language={name} title={title} isNamed={!!file} />;
  return <Lines code={code} language={name} title={title} first={first} />;
}

/** A block of code as its lines. In a conversation, a long one shows its first ones until it is opened. */
function Lines({ code, language: name, title, first }: { code: string; language: string | null; title: ReactNode; first: number | undefined }) {
  const lines = useMemo(() => withSwatches(colored(spelledCode(code), name), name), [code, name]);
  const isOpen = useContext(Unended);
  const isNear = useContext(PullsNear) !== null;
  const own = useRef<HTMLFieldSetElement>(null);
  const drawer = drawerOf(name);
  const cut = useCut(isNear && !drawer ? lines.length : 0, own);
  // A search counts the words of the lines that are folded away too.
  const written = lines.map((line, at) => <CodeLine key={at} line={line} isOut={cut.isOut(at)} {...(first ? { number: first + at } : {})} />);
  if (drawer) return <Diagram code={code} by={drawer} title={title} isOpen={isOpen}>{written}</Diagram>;
  return (
    <fieldset className={`cb ${cut.isCut ? "cut1" : ""}`} ref={own} data-seek={cut.button ? true : undefined}>
      {title && <legend>{title}</legend>}
      {/* The corner of a box with a name on its edge is not at one height in every browser, so the button has a box of its own to stand in. */}
      <div className="cbb"><span className="cbs"><CopyButton text={() => code} name="Copy the code" /></span><pre>{written}</pre></div>
      {cut.button}
    </fieldset>
  );
}

/** The file that code is of, over it. It opens when it is one of the project. */
function FileTitle({ file }: { file: string }) {
  const near = useContext(PullsNear);
  const { path, lines } = placeIn(file);
  const it = useSpoken(near ? askedFor(file) : null)?.thing;
  const drawn = <><FileIcon path={path} size={14} /><span className="cut">{spelled(file)}</span></>;
  if (!near || it?.is !== "file") return <span className="cbf">{drawn}</span>;
  return <button type="button" className="cbf" title="Open this file" onClick={() => opens(near.at, it.path, lines)}>{drawn}</button>;
}

/** Code among words: a name that leads somewhere, a color with what it looks like, or only code. */
function Inline({ value }: { value: string }) {
  const isNear = useContext(PullsNear) !== null;
  const isInside = useContext(InLink);
  const color = colorOf(value);
  const code = <span className="c">{color && <Swatch is={color} />}{spelled(value)}</span>;
  const name = isNear && !isInside && !color ? askedFor(value) : null;
  return name ? <SpokenRef text={value} name={name}>{code}</SpokenRef> : code;
}

/** One line of Markdown among other words. What would be a list or a title is only its words. */
export const Line = memo(function Line({ text }: { text: string }) {
  const [only, ...rest] = useMemo(() => parse(text).children, [text]);
  return only?.type === "paragraph" && !rest.length ? <Spans of={only.children} /> : spelled(text);
});

/** One line of Markdown on a button, where nothing in it is a button of its own. */
export const Label = ({ text }: { text: string }) => <InLink.Provider value><Line text={text} /></InLink.Provider>;

function Spans({ of }: { of: PhrasingContent[] }) {
  const isNear = useContext(PullsNear) !== null;
  return (isNear ? joined(of) : of).map((it, at) => <Span key={at} it={it} />);
}

/** What the owner wrote, in which only links to pull requests are more than words. */
export function Plain({ text }: { text: string }) {
  const isNear = useContext(PullsNear) !== null;
  return isNear && text.includes("/pull/") ? <Spans of={spansOf(text)} /> : spelled(text);
}

function Span({ it }: { it: PhrasingContent }): ReactNode {
  const { links, notes, id } = useContext(Names);
  const near = useContext(PullsNear);
  const isInside = useContext(InLink);
  const pull = near && !isInside ? pullOf(it) : null;
  if (pull) return <PullRef link={pull} />;
  switch (it.type) {
    case "text": return <Text value={it.value} at={it.position?.start.offset ?? 0} />;
    case "strong": return <span className="b"><Spans of={it.children} /></span>;
    case "emphasis": return <span className="i"><Spans of={it.children} /></span>;
    case "delete": return <span className="s"><Spans of={it.children} /></span>;
    case "inlineCode": return <Inline value={it.value} />;
    case "formula": return <Formula code={it.value} />;
    case "break": return <br />;
    case "link": return <Link to={it.url} text={plain(it)}><Spans of={it.children} /></Link>;
    case "linkReference": {
      const to = links.get(it.identifier)?.url ?? "";
      return <Link to={to} text={plain(it)}><Spans of={it.children} /></Link>;
    }
    case "image": return <Picture link={it.url} alt={it.alt} />;
    case "imageReference": {
      const to = links.get(it.identifier)?.url ?? "";
      return <Picture link={to} alt={it.alt} />;
    }
    case "footnoteReference": {
      const at = notes.findIndex((one) => one.identifier === it.identifier);
      if (at < 0) return null;
      return <sup><a id={`${id}r${at}`} href={`#${id}n${at}`} className="a" aria-label={`Footnote ${at + 1}`} onClick={jump(`${id}n${at}`)}>{at + 1}</a></sup>;
    }
    case "tag": return <Element tag={it} />;
    default: return plain(it as Nodes);
  }
}

/** The path in a link, where a space is written as `%20`. */
function decoded(link: string): string {
  try {
    return decodeURIComponent(link);
  } catch {
    return link;
  }
}

/** A link that a click may open. Otherwise it is only its words, as is one inside another. */
export function Link({ to, text, children }: { to: string; text: string; children: ReactNode }) {
  const openLink = useContext(OpenLink);
  const isInside = useContext(InLink);
  const url = destination(to);
  const inward = useContext(Inward)(to);
  const isNear = useContext(PullsNear) !== null;
  if (inward && !isInside) {
    // No button, so that its words can be selected with those around them.
    const goes = (event: React.MouseEvent) => {
      event.preventDefault();
      inward();
    };
    return <InLink.Provider value><a className="a" href="#" title={spelled(decoded(to))} onClick={goes}>{children}</a></InLink.Provider>;
  }
  const outward = (url: string) => (
    <InLink.Provider value>
      <a
        className="a" href={url} title={text === to ? undefined : spelled(url)} rel="noreferrer"
        onClick={(event) => {
          event.preventDefault();
          openLink(url);
        }}
      >
        {children}
      </a>
    </InLink.Provider>
  );
  if (isInside) return children;
  const commit = url && isNear && text === to ? commitAt(url) : null;
  const near = commit ? commit.sha : isNear && !url && !to.startsWith("#") ? askedFor(decoded(to)) : null;
  if (near) {
    const words = commit ? undefined : <InLink.Provider value>{children}</InLink.Provider>;
    return <SpokenRef text={commit ? near : decoded(to)} name={near} words={words}>{url ? outward(url) : children}</SpokenRef>;
  }
  return url ? outward(url) : children;
}

/** A picture of the project. One from elsewhere is a link, since loading it would tell its server that somebody reads this. */
function Picture({ link, alt, width, height }: { link: string; alt?: string | null | undefined; width?: string | undefined; height?: string | undefined }) {
  const pictures = useContext(Pictures);
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    let isOver = false;
    void pictures?.of(link).then((it) => !isOver && setUrl(it));
    return () => {
      isOver = true;
    };
  }, [pictures?.of, link]);
  // GitHub shows such a one only in this look.
  const look = /#gh-(dark|light)-mode-only$/.exec(link)?.[1];
  if (pictures && look && (look === "light") !== pictures.isLight) return null;
  // A width that is too large for the panel gets smaller, and the height with it.
  if (url) return <img src={url} alt={spelled(alt ?? "")} style={{ width, height: width && height ? "auto" : height, aspectRatio: width && height ? `${parseInt(width)} / ${parseInt(height)}` : undefined }} />;
  return <Link to={link} text={alt ?? ""}>{spelled(alt || link)}</Link>;
}

/** The picture for the look that the app has, among those that a `<picture>` names. */
function Themed({ of }: { of: Tag["children"] }) {
  const isLight = useContext(Pictures)?.isLight ?? false;
  const tags = of.filter((it) => it.type === "tag");
  const own = tags.find((it) => it.name === "img");
  const other = tags.find((it) => it.name === "source" && it.href && it.look === (isLight ? "light" : "dark"));
  return own ? <Element tag={other ? { ...own, href: other.href! } : own} /> : <Mixed of={of} />;
}

/** Words as they are, and anything else below each other. */
const Mixed = ({ of }: { of: Tag["children"] }) =>
  of.every(isPhrase) ? <Spans of={of} /> : <div className="mdin2"><Blocks of={paragraphs(of)} /></div>;

/** A tag of the text as the page's own element. Only what `Tag` holds of its attributes is known here. */
function Element({ tag }: { tag: Tag }): ReactNode {
  const { name, children } = tag;
  const style = tag.align ? { textAlign: tag.align } : {};
  switch (name) {
    case "br": return <br />;
    case "wbr": return <wbr />;
    case "hr": return <hr style={{ width: "100%", height: 1, border: 0, margin: 0, background: "var(--hair)" }} />;
    case "a": return <Link to={tag.href ?? ""} text={plain(tag as Nodes)}><Mixed of={children} /></Link>;
    case "img": return <Picture link={tag.href ?? ""} alt={tag.alt} width={tag.width} height={tag.height} />;
    case "picture": return <Themed of={children} />;
    case "source": return null;
    case "b":
    case "strong": return <span className="b"><Mixed of={children} /></span>;
    case "i":
    case "em":
    case "cite":
    case "dfn":
    case "var": return <span className="i"><Mixed of={children} /></span>;
    case "s":
    case "strike":
    case "del": return <span className="s"><Mixed of={children} /></span>;
    case "code":
    case "samp":
    case "tt": return <span className="c"><Mixed of={children} /></span>;
    case "abbr":
    case "span": return <Mixed of={children} />;
    case "p":
    case "div":
    case "center": return <div className="px" style={name === "center" ? { textAlign: "center" } : style}><Mixed of={children} /></div>;
    case "h1":
    case "h2":
    case "h3":
    case "h4":
    case "h5":
    case "h6": {
      const level = Number(name[1]);
      return <div role="heading" aria-level={level} className={`hx h${Math.min(level, 4)}`} style={style}><Mixed of={children} /></div>;
    }
    case "pre": return <Code code={plain(tag as Nodes).replace(/^\n/, "")} language={null} />;
    case "blockquote": return <div className="qt"><Blocks of={paragraphs(children)} /></div>;
    case "table": {
      // Rows may stand in the table itself, and the page needs a body around them.
      const isRow = (it: Tag["children"][number]) => it.type === "tag" && it.name === "tr";
      const rows = children.filter(isRow);
      return (
        <div className="tb">
          <table>
            <Parts of={children.filter((it) => !isRow(it))} />
            {rows.length > 0 && <tbody><Parts of={rows} /></tbody>}
          </table>
        </div>
      );
    }
    case "thead":
    case "tbody":
    case "tfoot":
    case "tr":
    case "ul":
    case "dl": return createElement(name, null, <Parts of={children} />);
    case "ol": return <ol start={tag.start}><Parts of={children} /></ol>;
    case "details": {
      const at = children.findIndex((it) => it.type === "tag" && it.name === "summary");
      const summary = children[at] as Tag | undefined;
      return (
        <details open={tag.isOpen}>
          <summary><span className="chev"><Icon of="CHEV" /></span><span>{summary ? <Mixed of={summary.children} /> : "Details"}</span></summary>
          <div className="mdin2"><Blocks of={paragraphs(children.filter((it) => it !== summary))} /></div>
        </details>
      );
    }
    // One outside of its details has nothing to open.
    case "summary": return <div className="px b"><Mixed of={children} /></div>;
    default: return createElement(name, { style }, <Mixed of={children} />);
  }
}

/** The parts of a list or a table, which hold nothing between them. */
const Parts = ({ of }: { of: Tag["children"] }) =>
  of.map((it, at) => (it.type === "tag" ? <Element key={at} tag={it} /> : <Block key={at} it={it as RootContent} source={plain(it as Nodes)} at={at} />));

/** Words, and the files and commits that they name. */
function Text({ value, at }: { value: string; at: number }) {
  const isNear = useContext(PullsNear) !== null;
  const isInside = useContext(InLink);
  const isComing = useContext(Fresh).length > 0;
  const pieces = useMemo(() => (isNear && !isInside ? piecesOf(value) : null), [value, isNear, isInside]);
  if (!pieces?.some((it) => it.name)) return <Fading value={value} at={at} />;
  let from = at;
  return pieces.map(({ text, name }, n) => {
    const own = <Fading value={text} at={from} />;
    from += text.length;
    // The last one can still go on.
    return <Fragment key={n}>{name && !(isComing && n === pieces.length - 1) ? <SpokenRef text={text} name={name}>{own}</SpokenRef> : own}</Fragment>;
  });
}

/** Text whose newest parts fade in, each from where it began. */
function Fading({ value, at }: { value: string; at: number }) {
  const fresh = useContext(Fresh).filter((it) => it < at + value.length);
  if (!fresh.length) return spelled(value);
  const cuts = [...new Set(fresh.map((it) => Math.max(it - at, 0)))];
  return (
    <>
      {spelled(value.slice(0, cuts[0]))}
      {cuts.map((from, n) => <Fragment key={at + from}><span className="fd">{spelled(value.slice(from, cuts[n + 1]))}</span></Fragment>)}
    </>
  );
}
