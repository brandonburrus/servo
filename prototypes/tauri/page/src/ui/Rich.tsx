import type { List, ListItem, Nodes, PhrasingContent, RootContent, Table } from "mdast";
import { Fragment, type ReactNode, createContext, memo, useContext, useMemo, useRef } from "react";
import { colored } from "../model/colors";
import { alertOf, destination, isTitle, parse, plain } from "../model/rich";
import { spelled } from "../model/seen";
import { capital, language } from "../model/words";
import { Icon } from "./icons";
import { useCopy } from "./Parts";

/** Where the parts that just came begin in the source, for text that is still written. */
const Fresh = createContext<number[]>([]);
export const OpenLink = createContext<(url: string) => void>(() => {});
const NONE: number[] = [];
/** A part fades in for 250 ms. After that it is text like the rest. */
const FADE = 400;

/** Markdown as elements. Nothing in it becomes HTML: raw HTML shows as the text that it is. */
export const Rich = memo(function Rich({ text, isLive = false }: { text: string; isLive?: boolean }) {
  const root = useMemo(() => parse(text), [text]);
  const came = useRef<{ from: number; at: number }[]>([]);
  const length = useRef(isLive ? 0 : text.length);
  if (isLive && text.length > length.current) {
    const now = performance.now();
    came.current = [...came.current.filter((it) => now - it.at < FADE), { from: length.current, at: now }];
  } else if (!isLive) came.current = [];
  length.current = text.length;
  const fresh = came.current.map((it) => it.from);
  return (
    <div className="md">
      {root.children.map((it, at) => {
        const end = it.position?.end.offset ?? 0;
        const isFresh = fresh.length > 0 && end > fresh[0]!;
        return (
          <Fresh.Provider key={at} value={isFresh ? fresh : NONE}>
            <Block it={it} source={text.slice(it.position?.start.offset ?? 0, end)} at={it.position?.start.offset ?? 0} />
          </Fresh.Provider>
        );
      })}
    </div>
  );
});

/** One part of the text. The same source is the same part, so a reply that grows draws only its end. */
const Block = memo(
  function Block({ it }: { it: RootContent; source: string; at: number }): ReactNode {
    switch (it.type) {
      case "paragraph":
        return isTitle(it) ? <Title level={3}>{it.children}</Title> : <p className="px"><Spans of={it.children} /></p>;
      case "heading": return <Title level={it.depth}>{it.children}</Title>;
      case "list": return <Items list={it} />;
      case "table": return <Grid table={it} />;
      case "code": return <Code code={it.value} name={it.lang} />;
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
      case "html": return <p className="px">{spelled(it.value)}</p>;
      case "definition": return null;
      case "footnoteDefinition": return <Blocks of={it.children} />;
      default: return <p className="px">{plain(it)}</p>;
    }
  },
  (one, other) => one.source === other.source && one.at === other.at,
);

const Blocks = ({ of }: { of: RootContent[] }) =>
  of.map((it, at) => (
    <Block key={at} it={it} source={`${JSON.stringify(it.position)}${plain(it as Nodes)}`} at={at} />
  ));

const Title = ({ level, children }: { level: number; children: PhrasingContent[] }) => (
  <div role="heading" aria-level={level} className={`hx h${Math.min(level, 4)}`}><Spans of={children} /></div>
);

/** All items of a list and of the lists in it, each moved in by how deep it is. */
function Items({ list }: { list: List }) {
  const rows: { item: ListItem; depth: number; mark: string }[] = [];
  const add = (it: List, depth: number) =>
    it.children.forEach((item, at) => {
      rows.push({ item, depth, mark: it.ordered ? `${(it.start ?? 1) + at}.` : "•" });
      for (const inner of item.children) if (inner.type === "list") add(inner, depth + 1);
    });
  add(list, 0);
  return (
    <div role="list" className="lx">
      {rows.map(({ item, depth, mark }, at) => (
        <div key={at} role="listitem" className="li" style={{ paddingLeft: depth * 22 }}>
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
      ))}
    </div>
  );
}

function Grid({ table }: { table: Table }) {
  const [head, ...rows] = table.children;
  const side = (at: number) => (table.align?.[at] === "right" ? "right" : undefined);
  return (
    <div className="tb">
      <table>
        <thead>
          <tr>{head?.children.map((it, at) => <th key={at} scope="col" className={side(at)}><Spans of={it.children} /></th>)}</tr>
        </thead>
        <tbody>
          {rows.map((row, y) => (
            <tr key={y}>{row.children.map((it, at) => <td key={at} className={side(at)}><Spans of={it.children} /></td>)}</tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function Code({ code, name }: { code: string; name: string | null | undefined }) {
  const lines = useMemo(() => colored(spelled(code), name), [code, name]);
  const [isDone, copy] = useCopy(() => code);
  return (
    <div className="cb">
      <div className="cbh">
        <span style={{ flex: 1 }}>{name ? language(name) : "Text"}</span>
        <button type="button" className="ib sm" aria-label="Copy the code" onClick={copy}>
          <Icon of={isDone ? "CHECK" : "COPY"} />
        </button>
      </div>
      <pre>
        {lines.map((line, at) => (
          <div key={at} style={{ minHeight: 20 }}>
            {line.map((it, n) => <span key={n} style={it.color ? { color: `var(${it.color})` } : {}}>{it.text}</span>)}
          </div>
        ))}
      </pre>
    </div>
  );
}

const Spans = ({ of }: { of: PhrasingContent[] }) => of.map((it, at) => <Span key={at} it={it} />);

function Span({ it }: { it: PhrasingContent }): ReactNode {
  const openLink = useContext(OpenLink);
  switch (it.type) {
    case "text": return <Text value={spelled(it.value)} at={it.position?.start.offset ?? 0} />;
    case "strong": return <span className="b"><Spans of={it.children} /></span>;
    case "emphasis": return <span className="i"><Spans of={it.children} /></span>;
    case "delete": return <span className="s"><Spans of={it.children} /></span>;
    case "inlineCode": return <span className="c">{spelled(it.value)}</span>;
    case "break": return "\n";
    case "link": {
      const to = destination(it.url);
      if (!to) return <Spans of={it.children} />;
      return (
        <a
          className="a" href={to} title={plain(it) === it.url ? undefined : spelled(to)} rel="noreferrer"
          onClick={(event) => {
            event.preventDefault();
            openLink(to);
          }}
        >
          <Spans of={it.children} />
        </a>
      );
    }
    // Loading it would tell its server that somebody reads this.
    case "image": return it.alt || it.url;
    case "html": return spelled(it.value);
    default: return plain(it as Nodes);
  }
}

/** Text whose newest parts fade in, each from where it began. */
function Text({ value, at }: { value: string; at: number }) {
  const fresh = useContext(Fresh).filter((it) => it < at + value.length);
  if (!fresh.length) return value;
  const cuts = [...new Set(fresh.map((it) => Math.max(it - at, 0)))];
  return (
    <>
      {value.slice(0, cuts[0])}
      {cuts.map((from, n) => <Fragment key={at + from}><span className="fd">{value.slice(from, cuts[n + 1])}</span></Fragment>)}
    </>
  );
}
