import { type CSSProperties, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Browser, Leaf } from "../model/browser/browser";
import type { Box, Mark, Thing, Tool } from "../model/browser/marks";
import type { Tab } from "../model/browser/tab";
import type { Conversation } from "../model/conversation";
import { bytesOf } from "../model/pictures";
import { Problem } from "../model/server";
import { spelled } from "../model/seen";
import type icons from "../design/ui.json";
import { Icon, Ui } from "./icons";
import { zoomAt } from "./zoom";
import { Segments } from "./Segments";

const TOOLS: [Tool, string, keyof typeof icons, string][] = [
  ["element", "Element", "square-dashed-mouse-pointer", "Click what you mean"], ["area", "Area", "square-dashed", "Drag over what you mean"],
  ["draw", "Draw", "pen-line", "Draw on the page"],
];
const ICONS = Object.fromEntries(TOOLS.map(([tool, , icon]) => [tool, icon])) as Record<Tool, keyof typeof icons>;
/** How wide the box for a note is, and about how high. */
const BOX = { width: 306, height: 100 };
/** So often it looks whether the page changed, and at most so long it shows an old picture of it. */
const LOOKS = 250;
const OLD = 2500;
/** What the model gets of a picture at most. */
const PICTURE_MOST = 1568;

type Point = [x: number, y: number];
/** The page as it was a moment ago. */
interface Shot {
  picture: ImageBitmap;
  scroll: Point;
  dots: { tag: string; box: Box }[];
}
/** What the box for a note is about. */
interface About {
  kind: Tool;
  name: string;
  box: Box;
  thing?: Thing;
  path?: string;
  /** One that was marked before. */
  edits?: Mark;
}

const pathOf = (points: Point[]) => `M${points.map((it) => it.map(Math.round).join(" ")).join("L")}`;
const around = (points: Point[]): Box => {
  const [xs, ys] = [points.map((it) => it[0]), points.map((it) => it[1])];
  const [x, y] = [Math.min(...xs), Math.min(...ys)];
  return { x, y, width: Math.max(...xs) - x, height: Math.max(...ys) - y };
};
const grown = ({ x, y, width, height }: Box, by: number): Box => {
  const [left, top] = [Math.max(x - by, 0), Math.max(y - by, 0)];
  return { x: left, y: top, width: x + width + by - left, height: y + height + by - top };
};
const placeOf = ({ x, y, width, height }: Box, [left, top]: Point, room = 0): CSSProperties =>
  ({ left: x - left - room, top: y - top - room, width: width + 2 * room, height: height + 2 * room });

/** The page's picture with what the owner marks on it. The page itself is out of sight meanwhile, and gets no clicks. */
export function Marking({ at, browser, leaf, tool, isReady }: {
  at: Conversation; browser: Browser; leaf: Leaf; tool: Tool;
  /** There is something to see here, so the page can go. */
  isReady: () => void;
}) {
  const tab = leaf.tab!;
  const own = useRef<HTMLDivElement>(null);
  const [shot, setShot] = useState<Shot | null>(null);
  const [hover, setHover] = useState<Thing | null>(null);
  const [about, setAbout] = useState<About | null>(null);
  const [pen, setPen] = useState<Point[] | null>(null);
  const soon = useRef<() => void>(() => {});
  const pointed = useRef<Point | null>(null);
  const isAsking = useRef(false);
  const rolled = useRef<Point | null>(null);

  useEffect(() => {
    let isOn = true;
    const looks = async () => {
      let last = "";
      let lastAt = 0;
      while (isOn) {
        const stamp = (await tab.stamp()) ?? "";
        if (isOn && (stamp !== last || Date.now() - lastAt > OLD)) {
          const scroll = (await tab.scrolled()) ?? [0, 0];
          const [picture, dots] = await Promise.all([tab.picture().then(createImageBitmap).catch(() => null), tab.dots()]);
          if (!isOn) return picture?.close();
          if (picture) {
            setShot({ picture, scroll, dots: dots ?? [] });
            isReady();
          }
          [last, lastAt] = [stamp, Date.now()];
        }
        await new Promise<void>((done) => {
          const timer = setTimeout(done, LOOKS);
          soon.current = () => {
            clearTimeout(timer);
            done();
          };
        });
      }
    };
    void looks();
    return () => {
      isOn = false;
      soon.current();
    };
  }, [tab]);
  // A new page has none of what was pointed at.
  useEffect(() => {
    setAbout(null);
    setHover(null);
    setPen(null);
  }, [tool, leaf.address]);

  const scroll = shot?.scroll ?? [0, 0];
  // The page is not zoomed with the window. Everything in here is laid out in its sizes, and made smaller again.
  const zoom = own.current ? zoomAt(own.current) : 1;
  const pointOf = (event: React.MouseEvent): Point => {
    const { left, top } = own.current!.getBoundingClientRect();
    return [(event.clientX - left) * zoom, (event.clientY - top) * zoom];
  };
  const onPage = ([x, y]: Point): Point => [x + scroll[0], y + scroll[1]];
  /** One question at a time, always about where the pointer is by then. */
  const looksAt = async (point: Point) => {
    pointed.current = point;
    if (isAsking.current) return;
    isAsking.current = true;
    while (pointed.current) {
      const [x, y] = pointed.current;
      pointed.current = null;
      const it = await tab.thingAt(x, y);
      if (own.current) setHover(it);
    }
    isAsking.current = false;
  };
  const picks = async (point: Point) => {
    const thing = await tab.thingAt(...point);
    if (thing) setAbout({ kind: "element", name: thing.name, box: thing.box, thing });
  };
  const ends = () => {
    if (!pen) return;
    setPen(null);
    if (pen.length < 4) return;
    const box = around(tool === "area" ? [pen[0]!, pen.at(-1)!] : pen);
    if (box.width < 4 && box.height < 4) return;
    setAbout(tool === "area" ? { kind: "area", name: "Area", box } : { kind: "draw", name: "Drawing", box, path: pathOf(pen) });
  };
  const rolls = (event: React.WheelEvent) => {
    const isFirst = !rolled.current;
    const [x, y] = rolled.current ?? [0, 0];
    rolled.current = [x + event.deltaX, y + event.deltaY];
    if (!isFirst) return;
    const point = pointOf(event);
    setHover(null);
    requestAnimationFrame(() => {
      const [x, y] = rolled.current!;
      rolled.current = null;
      void tab.wheel(point, x, y).then(() => soon.current());
    });
  };
  const closes = () => {
    setAbout(null);
    own.current?.focus({ preventScroll: true });
  };
  const adds = async (it: About, note: string | null) => {
    closes();
    const { kind, name, box, thing, path } = it;
    if (it.edits) return browser.marks.change(it.edits, note!);
    const mark = { kind, name, what: thing?.what ?? name, note, address: leaf.address, box, ...(thing ? { thing } : {}), ...(path ? { path } : {}) };
    if (thing) {
      const { tag } = browser.marks.add(mark);
      if (note === null) at.puts(`#${tag} `);
      return;
    }
    const cut = grown(box, kind === "draw" ? 24 : 0);
    const [holds, picture] = await Promise.all([tab.within(cut), pictureOf(tab, cut, path).catch(() => null)]);
    browser.marks.add({ ...mark, holds: holds ?? [], ...(picture ? { picture } : {}) });
    if (!picture) at.say(new Problem(`${name} goes without a picture`, "The page kept changing while it was taken.", "warning"));
  };

  const drag = pen && tool === "area" ? around([pen[0]!, pen.at(-1)!]) : about?.kind === "area" ? about.box : null;
  const path = pen && tool === "draw" ? pathOf(pen) : about?.path;
  const mine = at.marks;
  return (
    <div
      ref={own} className={`wmk ${tool}`} style={zoom === 1 ? undefined : { width: `${zoom * 100}%`, height: `${zoom * 100}%`, transform: `scale(${1 / zoom})` }} tabIndex={-1} role="group" aria-label="The page, to annotate"
      onWheel={rolls} onMouseLeave={() => setHover(null)}
      onMouseMove={(event) => {
        if (about) return;
        const point = pointOf(event);
        if (tool === "element") void looksAt(point);
        else if (pen) setPen([...pen, onPage(point)]);
      }}
      onMouseDown={(event) => {
        if (tool === "element" || about || event.button) return;
        event.preventDefault();
        setPen([onPage(pointOf(event))]);
      }}
      onMouseUp={ends}
      onClick={(event) => tool === "element" && !about && void picks(pointOf(event))}
    >
      {shot && <Picture of={shot.picture} style={tab.sized ? { width: tab.sized[0], height: tab.sized[1] } : {}} />}
      {shot?.dots.map(({ tag, box }) => {
        const n = mine.findIndex((it) => it.tag === tag);
        const it = mine[n];
        if (!it || it.note === null) return null;
        return (
          <button
            key={tag} type="button" className="wdot" style={placeOf(box, scroll)} aria-label={`${n + 1}, ${spelled(it.name)}: ${it.note}`} title={`${spelled(it.name)}: ${it.note}`}
            onMouseDown={(event) => event.stopPropagation()}
            onClick={(event) => {
              event.stopPropagation();
              setAbout({ kind: it.kind, name: it.name, box: it.box, ...(it.path ? { path: it.path } : {}), edits: it });
            }}
          />
        );
      })}
      {hover && !about && tool === "element" && (
        <div className={`whov ${hover.box.y - scroll[1] < 30 ? "low" : ""}`} style={placeOf(hover.box, scroll, 3)}><span>{hover.what}{"  "}{spelled(hover.name)}</span></div>
      )}
      {drag && <div className="wdrag" style={placeOf(drag, scroll)} />}
      {path && <svg className="wink" aria-hidden><path d={path} transform={`translate(${-scroll[0]} ${-scroll[1]})`} /></svg>}
      {about?.kind === "element" && <div className="whov" style={placeOf(about.box, scroll, 3)} />}
      {about && (
        <Note
          key={about.edits?.tag ?? pathOf([[about.box.x, about.box.y]])} about={about} isFull={browser.marks.isFull} style={boxPlace(about, scroll, own.current!, zoom)}
          add={(note) => void adds(about, note)} close={closes}
        />
      )}
    </div>
  );
}

/** A picture of the page. A canvas has no address, so the app's rule on what pictures it loads can't refuse it, and it changes in one go. */
export function Picture({ of, style }: { of: ImageBitmap; style?: CSSProperties }) {
  const own = useRef<HTMLCanvasElement>(null);
  useLayoutEffect(() => {
    // One that was drawn has no size any more.
    if (!of.width) return;
    own.current!.width = of.width;
    own.current!.height = of.height;
    own.current!.getContext("2d")!.drawImage(of, 0, 0);
    of.close();
  }, [of]);
  return <canvas ref={own} className="wpic" aria-hidden style={style} />;
}

/** Under what it is about, and over it when there is no room. */
function boxPlace({ box, kind }: About, [left, top]: Point, { offsetWidth, offsetHeight }: HTMLElement, zoom: number): CSSProperties {
  const [wide, high] = [BOX.width * zoom, BOX.height * zoom];
  const room = kind === "draw" ? 18 : 12;
  const x = box.x - left + box.width / 2 - wide / 2;
  const under = box.y - top + box.height + room;
  const over = box.y - top - room - high;
  const y = under + high < offsetHeight ? under : over > 0 ? over : offsetHeight - high - 8;
  return { width: BOX.width, left: Math.max(8, Math.min(offsetWidth - wide - 8, x)), top: Math.max(8, y), ...(zoom === 1 ? {} : { transform: `scale(${zoom})`, transformOrigin: "0 0" }) };
}

function Note({ about, isFull, style, add, close }: {
  about: About; isFull: boolean; style: CSSProperties; add: (note: string | null) => void; close: () => void;
}) {
  const [typed, setTyped] = useState(about.edits?.note ?? "");
  const isNew = !about.edits;
  const cannot = !typed.trim() || (isNew && isFull);
  return (
    <div className="glass wbox in" role="dialog" aria-label="Annotate" style={style} onClick={(event) => event.stopPropagation()} onMouseDown={(event) => event.stopPropagation()} onWheel={(event) => event.stopPropagation()}>
      <div className="wbh">
        <Ui of={ICONS[about.kind]} size={14} color="var(--dim)" /><span className="cut" style={{ flex: 1 }}>{spelled(about.name)}</span>
        <button type="button" className="ib xs" aria-label="Close" onClick={close}><Icon of="X" /></button>
      </div>
      <input
        type="text" aria-label="Your note" placeholder="What should change here?" value={typed} autoFocus onChange={(event) => setTyped(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.stopPropagation();
            close();
          }
          if (event.key !== "Enter" || event.nativeEvent.isComposing || cannot) return;
          event.preventDefault();
          add(typed);
        }}
      />
      <div className="wbf">
        {about.thing && isNew && (
          <button type="button" className="tx" title="Use it in your message without a note" disabled={isFull} onClick={() => add(null)}><Ui of="hash" size={14} />Mention in message</button>
        )}
        <span style={{ flex: 1 }} />
        <button type="button" className="ch go" disabled={cannot} title={isNew && isFull ? "A message takes 20 annotations at most" : undefined} onClick={() => add(typed)}>{isNew ? "Add" : "Save"}</button>
      </div>
    </div>
  );
}

/** What is marked with, under the page. */
export function Tools({ browser, tool }: { browser: Browser; tool: Tool }) {
  return (
    <div className="wbar">
      <Segments label="Annotate">
        {TOOLS.map(([it, name, icon]) => (
          <button key={it} type="button" className={`sg ${it === tool ? "on" : ""}`} aria-pressed={it === tool} onClick={() => browser.marksWith(it)}>
            <span style={{ display: "flex", marginRight: 6 }}><Ui of={icon} size={14} /></span>{name}
          </button>
        ))}
      </Segments>
      <span className="cut" style={{ flex: 1, color: "var(--dim)" }}>{TOOLS.find(([it]) => it === tool)![3]}</span>
      <button type="button" className="ch sml" data-clear onClick={() => browser.marksWith(null)}>Done</button>
    </div>
  );
}

/** All of them beside the page, while that takes the whole window and hides the message. */
export function MarkList({ at, sent }: { at: Conversation; sent: () => void }) {
  const { marks } = at;
  return (
    <aside className="wcl" aria-label="Your annotations">
      <div className="scroll">
        {marks.map((it, n) => (
          <div key={it.tag} className="wcn">
            <span className="wnum">{n + 1}</span>
            <span style={{ flex: 1, minWidth: 0 }}><b className="cut">{spelled(it.name)}</b><span>{it.note ?? `Named as #${it.tag}`}</span></span>
            <button type="button" className="ib xs" aria-label={`Remove ${spelled(it.name)}`} title="Remove" onClick={() => at.unmark(it)}><Icon of="X" /></button>
          </div>
        ))}
      </div>
      <button type="button" className="ch pri2" onClick={sent}>Send {countOf(marks.length)}</button>
    </aside>
  );
}

export const countOf = (count: number) => `${count} ${count === 1 ? "annotation" : "annotations"}`;

/** A picture of a part of the page with what was drawn on it, and without what only the owner may see. */
async function pictureOf(tab: Tab, box: Box, path?: string): Promise<string> {
  const { data, covers } = await tab.cutOut(box);
  const image = await createImageBitmap(new Blob([bytesOf(data)], { type: "image/png" }));
  const fits = Math.min(1, PICTURE_MOST / Math.max(image.width, image.height));
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(image.width * fits));
  canvas.height = Math.max(1, Math.round(image.height * fits));
  const ink = canvas.getContext("2d")!;
  ink.drawImage(image, 0, 0, canvas.width, canvas.height);
  ink.scale(canvas.width / box.width, canvas.height / box.height);
  ink.fillStyle = "#777";
  for (const it of covers) ink.fillRect(it.x, it.y, it.width, it.height);
  if (path) {
    ink.translate(-box.x, -box.y);
    Object.assign(ink, { strokeStyle: "#0c8478", lineWidth: 3, lineCap: "round", lineJoin: "round" });
    ink.stroke(new Path2D(path));
  }
  return canvas.toDataURL("image/png").replace(/^[^,]*,/, "");
}
