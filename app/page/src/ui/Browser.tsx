import type * as Servo from "servo-protocol";
import { useEffect, useMemo, useRef, useState } from "react";
import { type Line, type Look, groupsOf, hasMore, keyOf, lineOf, listOf } from "../model/browse";
import { spelled } from "../model/seen";
import type { SheetOf, Slash } from "../model/slash";
import { capital } from "../model/words";
import { ComingText } from "./Coming";
import { Dialog } from "./Dialog";
import { Icon, Ui } from "./icons";
import { Cell, Leads, PageParts } from "./PageParts";
import { Grow } from "./Parts";
import { Segments } from "./Segments";

type Page = SheetOf<"page">;

/** With fewer rows there is nothing to search. */
const ENOUGH_TO_SEARCH = 8;

const SHEETS: Partial<Record<string, string>> = {
  details: "Details", whole: "All of it", records: "Records", request: "Request", request_body: "Request as sent", review: "Review", review_body: "Review as sent",
};

/** What Servo says of a memory. A row in the app begins with a capital. */
const STATES = new Set(["important", "new", "not listed", "replaces one", "removes it"]);
const ICONS: [RegExp, React.ComponentProps<typeof Ui>["of"]][] = [
  [/^edit/i, "pencil"], [/^(remove|delete)/i, "trash"], [/important$/i, "pin"], [/^to (every|this) project/i, "folder"],
];
const iconOf = (label: string) => ICONS.find(([name]) => name.test(label))?.[1];

/** What there is to read of a row. What was there stays until there is something newer. */
function useParts(slash: Slash, page: Page, row: number | null, sheet: Servo.Sheet | null) {
  const [parts, setParts] = useState<{ of: string; parts: Servo.PagePart[] } | null>(null);
  const of = `${row} ${sheet}`;
  useEffect(() => {
    if (row === null) return;
    let isOver = false;
    void slash.read(page, row, sheet).then((it) => {
      if (!isOver) setParts({ of, parts: it });
    });
    return () => {
      isOver = true;
    };
  }, [slash, page.id, page.content, of]);
  return parts?.of === of ? parts.parts : null;
}

/** A page that a command shows as rows to go through. */
export function BrowserPage({ slash, page }: { slash: Slash; page: Page }) {
  const { content } = page;
  const browser = useMemo(
    () => (content.type === "diagram" ? listOf(content.diagram) : content.type === "browser" ? content.browser : null)!,
    [content],
  );
  const { rows } = browser;
  const [view, setView] = useState(browser.view ?? 0);
  const [typed, setTyped] = useState("");
  const [found, setFound] = useState<number[]>([]);
  const [sorted, setSorted] = useState<number | null>(null);
  // Rows are kept by what stays the same when the page is shown anew.
  const [way, setWay] = useState<string[]>(() => {
    const at = browser.open ? (browser.start ?? 0) : -1;
    return rows[at] && (hasMore(rows, at) || rows[at].sheets.includes("whole") || rows.length === 1) ? [keyOf(rows, at)] : [];
  });
  const [open, setOpen] = useState<string | null>(null);
  const [sheets, setSheets] = useState<Record<string, Servo.Sheet>>({});
  const keys = useMemo(() => new Map(rows.map((_, at) => [keyOf(rows, at), at])), [rows]);
  // A row that is gone takes those within it along.
  const steps = way.map((key) => keys.get(key) ?? -1);
  const last = steps.indexOf(-1);
  const path = last < 0 ? steps : steps.slice(0, last);
  const within = path.at(-1) ?? null;
  const here = within === null ? null : rows[within]!;
  const isWhole = here !== null && !hasMore(rows, within!);

  useEffect(() => {
    if (!typed.trim() || content.type !== "browser") return setFound([]);
    let isOver = false;
    const timer = setTimeout(() => void slash.find(page, typed.trim()).then((it) => !isOver && setFound(it)), 150);
    return () => {
      isOver = true;
      clearTimeout(timer);
    };
  }, [typed, content]);
  const look: Look = { view, within, typed, found, sorted };
  const groups = useMemo(() => groupsOf(browser, look), [browser, view, within, typed, found, sorted]);
  const shown = browser.views[view];
  const isTable = within === null && !typed && (!!shown?.headings || !!shown?.table);
  // Only the columns of a table need a name.
  const columns = (shown?.columns ?? []).filter((at) => !isTable || browser.columns?.[at]);
  const views = browser.views.map((it, at) => ({ ...it, at })).filter((it) => it.name && !it.table);

  const list = useRef<HTMLDivElement>(null);
  const goTo = (at: number, sheet: Servo.Sheet | null = null) => {
    const row = rows[at];
    if (!row) return;
    const key = keyOf(rows, at);
    if (sheet) setSheets((all) => ({ ...all, [key]: sheet }));
    setTyped("");
    const up: string[] = [];
    for (let it = row.within ?? null; it !== null && up.length < rows.length; it = rows[it]?.within ?? null) up.unshift(keyOf(rows, it));
    if (hasMore(rows, at) || row.sheets.includes("whole")) setWay([...up, key]);
    else {
      setWay(up);
      setOpen(key);
    }
    list.current?.scrollTo({ top: 0 });
  };
  const back = () => {
    setWay((all) => all.slice(0, -1));
    setOpen(null);
  };
  const act = (action: string, row: string | undefined) => slash.act(page, action, row === undefined ? [] : [row]);
  const title = here ? spelled(here.name ?? here.title ?? lineOf(rows, within!).text) : page.title;
  const press = (it: Line) => {
    const { row, at } = it;
    if (hasMore(rows, at) || row.sheets.includes("whole")) return goTo(at);
    const key = keyOf(rows, at);
    if (row.sheets.length || row.actions?.length) setOpen(open === key ? null : key);
  };

  const openAt = open === null ? undefined : keys.get(open);
  const pageActions = (browser.actions ?? []).map((it) => (
    // Of a page's own acts, some are for the row that is open.
    <button key={it.id} type="button" className="ch lt" onClick={() => act(it.id, rows[openAt ?? -1]?.id ?? here?.id ?? undefined)}>{spelled(it.label)}</button>
  ));
  return (
    <Dialog
      title={title} width={720} close={() => slash.close(page)}
      back={path.length && !(browser.open && path.length === 1 && rows.length === 1) ? back : undefined}
      tools={
        rows.filter((it) => it.kind !== "label").length >= ENOUGH_TO_SEARCH && (
          <label className="well sfind">
            <Icon of="FIND" />
            <input type="text" aria-label="Search" placeholder="Search" spellCheck={false} value={typed} onChange={(event) => setTyped(event.target.value)} />
          </label>
        )
      }
    >
      {views.length > 1 && within === null && !typed && (
        <Segments label="Show" style={{ alignSelf: "flex-start" }}>
          {views.map((it) => (
            <button
              key={it.at} type="button" className={`sg ${it.at === view ? "on" : ""}`} aria-pressed={it.at === view}
              onClick={() => {
                setView(it.at);
                setSorted(null);
              }}
            >{spelled(it.name)}</button>
          ))}
        </Segments>
      )}
      {here && !isWhole && here.sheets.length > 0 && <About slash={slash} page={page} at={within!} goTo={goTo} act={act} />}
      <div ref={list} className="scroll sbody">
        {isWhole ? <Inside slash={slash} page={page} line={lineOf(rows, within!)} sheet={sheets[way.at(-1)!]} pick={(it) => setSheets((all) => ({ ...all, [way.at(-1)!]: it }))} goTo={goTo} act={act} />
        : groups.length ? (
          <div className={isTable ? "sgrid" : "sgroups"} style={isTable ? { gridTemplateColumns: `minmax(0,1fr) repeat(${columns.length},auto)` } : {}}>
            {isTable && (
              <div className="gline ghead">
                <span>{shown?.table ? spelled(shown.table) : ""}</span>
                {columns.map((at) => {
                  const it = browser.columns![at]!;
                  return it.sorted ? (
                    <button key={at} type="button" title={sorted === at ? "In the order it happened" : it.sorted} aria-pressed={sorted === at} onClick={() => setSorted(sorted === at ? null : at)}>
                      {spelled(it.name)}{sorted === at && <Icon of="DOWN" />}
                    </button>
                  ) : <span key={at}>{spelled(it.name)}</span>;
                })}
              </div>
            )}
            {groups.map((group) => (
              <section key={group.head ?? group.lines[0]!.at}>
                {group.head && <h3 className="gh">{spelled(group.head)}</h3>}
                <div className="card2">
                  {group.lines.map((it) => {
                    const key = keyOf(rows, it.at);
                    return (
                      <RowLine
                        key={key} line={it} isOpen={open === key} press={() => press(it)} columns={columns} isTable={isTable}
                        hasMarks={group.lines.some((one) => isMarked(one.row))}
                        goes={hasMore(rows, it.at) || it.row.sheets.includes("whole")}
                      >
                        <Inside slash={slash} page={page} line={it} sheet={sheets[key]} pick={(sheet) => setSheets((all) => ({ ...all, [key]: sheet }))} goTo={goTo} act={act} />
                      </RowLine>
                    );
                  })}
                </div>
              </section>
            ))}
          </div>
        ) : typed.trim() ? <p className="pnote" style={{ padding: "4px 2px" }}>Nothing here has “{typed.trim()}”</p>
        : <PageParts parts={browser.empty ?? [{ type: "note", text: "There is nothing here yet." }]} />}
      </div>
      {(pageActions.length > 0 || page.said) && (
        <footer>
          <span className="cut2" role="status">{page.said && spelled(page.said)}</span>
          {!isWhole && pageActions}
        </footer>
      )}
    </Dialog>
  );
}

const isMarked = (row: Servo.BrowserRow) => !!row.mark.text?.trim();

function RowLine({ line, isOpen, press, goes, columns, isTable, hasMarks, children }: {
  /** Whether a row beside it has a mark, so that the names of all begin at one line. */
  hasMarks: boolean; line: Line; isOpen: boolean; press: () => void; goes: boolean; columns: number[]; isTable: boolean; children: React.ReactNode;
}) {
  const { row } = line;
  const opens = goes || row.sheets.length > 0 || !!row.actions?.length;
  const cells = isTable ? columns.map((at) => <span key={at} className="cell">{row.cells?.[at] && <Cell it={row.cells[at]} />}</span>)
    : columns.flatMap((at) => {
      const it = row.cells?.[at];
      return it?.text ? [<span key={at} className="cell"><Cell it={STATES.has(it.text) ? { ...it, text: capital(it.text) } : it} /></span>] : [];
    });
  const hasOpened = useRef(isOpen);
  if (isOpen) hasOpened.current = true;
  return (
    <div className={`mrow ${hasMarks ? "marked" : ""} ${row.faded || row.quiet ? "quiet" : ""} ${row.kind === "head" || row.kind === "whole" ? "whole" : ""}`}>
      <button type="button" className="mbt gline" aria-expanded={goes ? undefined : isOpen} disabled={!opens} onClick={press}>
        <span className="mname">
          <span className={`chev ${isOpen && !goes ? "on" : ""}`} style={opens ? {} : { visibility: "hidden" }}><Icon of="CHEV" /></span>
          {hasMarks && <span className="mmark">{isMarked(row) && <Cell it={row.mark} />}</span>}
          <span className="mtext" {...(row.tone ? { style: { color: `var(--ink)` } } : {})}>
            <span className={line.note ? "" : "cut"}>{spelled(line.text)}</span>
            {line.note && <span className="ds">{spelled(line.note)}</span>}
          </span>
        </span>
        {cells}
      </button>
      {!goes && <Grow show={isOpen}><div className="mdt">{hasOpened.current && children}</div></Grow>}
    </div>
  );
}

/** What there is to know of a row, and what can be done to it. */
function Inside({ slash, page, line, sheet, pick, goTo, act }: {
  slash: Slash; page: Page; line: Line; sheet: Servo.Sheet | undefined; pick: (it: Servo.Sheet) => void;
  goTo: (row: number, sheet: Servo.Sheet | null) => void; act: (action: string, row: string | undefined) => void;
}) {
  const { row, at } = line;
  const sheets = row.sheets.includes("whole") ? [...row.sheets].sort((a, b) => Number(b === "whole") - Number(a === "whole")) : row.sheets;
  const now = sheet && sheets.includes(sheet) ? sheet : (sheets[0] ?? null);
  const parts = useParts(slash, page, now ? at : null, now);
  const actions = row.actions ?? [];
  // To say yes to what is written here, it has to have been on screen to its end.
  const end = useRef<HTMLSpanElement>(null);
  const [isRead, setRead] = useState(false);
  const mustRead = actions.some((it) => it.read_first);
  useEffect(() => {
    if (!mustRead || !parts || isRead) return;
    const eye = new IntersectionObserver((all) => all.some((it) => it.isIntersecting) && setRead(true));
    eye.observe(end.current!);
    return () => eye.disconnect();
  }, [mustRead, parts, isRead]);
  useEffect(() => {
    // What still grows is read at its end.
    if (row.follow && parts) end.current?.scrollIntoView({ block: "end" });
  }, [row.follow, parts]);
  return (
    <Leads.Provider value={{ go: (to, which) => (to === null || to === at ? which && pick(which) : goTo(to, which)), act: (action, id) => act(action, id) }}>
      {sheets.length > 1 && (
        <div className="stabs" role="group" aria-label="Show">
          {sheets.map((it) => (
            <button key={it} type="button" className="tx" aria-pressed={it === now} onClick={() => pick(it)}>{SHEETS[it] ?? spelled(it)}</button>
          ))}
        </div>
      )}
      {row.title && row.title !== line.text && row.title !== row.name && <h3 className="phead">{spelled(row.title)}</h3>}
      {now && (parts ? <PageParts parts={parts} /> : <ComingText label="Reading" lines={3} className="skn" />)}
      <span ref={end} style={{ display: "block", height: 1 }} />
      {actions.length > 0 && (
        <div className="mac">
          {actions.map((it, at) => {
            const icon = iconOf(it.label);
            const waits = !!it.read_first && !isRead;
            return (
              <button
                key={it.id} type="button" className={it.read_first ? "ch go" : it.key === "enter" || (mustRead && at === 1) ? "ch lt" : "tx tink"} disabled={waits}
                title={waits ? "Read to the end first" : undefined} onClick={(event) => event.detail <= 1 && act(it.id, row.id)}
              >{icon && <Ui of={icon} size={15} color="var(--dim)" />}{spelled(it.label)}</button>
            );
          })}
        </div>
      )}
    </Leads.Provider>
  );
}

/** What the row that others are within says of itself, once it is asked for. */
function About({ slash, page, at, goTo, act }: {
  slash: Slash; page: Page; at: number; goTo: (row: number, sheet: Servo.Sheet | null) => void; act: (action: string, row: string | undefined) => void;
}) {
  const [isOpen, setOpen] = useState(false);
  const { rows } = (page.content as Servo.ShownContentBrowser).browser ?? { rows: [] };
  const [sheet, pick] = useState<Servo.Sheet>();
  if (!rows[at]) return null;
  return (
    <div>
      <button type="button" className="tx" aria-expanded={isOpen} onClick={() => setOpen(!isOpen)} style={{ marginLeft: -4 }}>
        <span className={`chev ${isOpen ? "on" : ""}`}><Icon of="CHEV" /></span>About this
      </button>
      <Grow show={isOpen}><div className="mdt" style={{ maxHeight: "40vh", overflow: "auto" }}>
        {isOpen && <Inside slash={slash} page={page} line={lineOf(rows, at)} sheet={sheet} pick={pick} goTo={goTo} act={act} />}
      </div></Grow>
    </div>
  );
}
