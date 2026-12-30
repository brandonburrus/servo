import { type CSSProperties, Fragment, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import ui from "../design/ui.json";
import { type Mention, type Said, piecesOf } from "../model/mention";
import { spelled } from "../model/seen";
import { Store, useStore } from "../model/store";
import { iconUrlsOf } from "./FileIcon";
import { Ui } from "./icons";
import { zoomAt } from "./zoom";

/** Longer names may go on in the next line. */
const LONG = 40;

/** Where the pointer is on a mention, whose path stands over it. */
class Tips extends Store {
  over: { it: Element; text: string } | null = null;
  show(it: Element, text: string) {
    if (this.over?.it === it) return;
    this.over = { it, text };
    this.changed();
  }
  hide() {
    if (!this.over) return;
    this.over = null;
    this.changed();
  }
}
export const tips = new Tips();

export function Tip() {
  const { over } = useStore(tips);
  const own = useRef<HTMLSpanElement>(null);
  const [at, setAt] = useState<CSSProperties>({});
  useLayoutEffect(() => {
    if (!over) return;
    const root = own.current!.offsetParent!;
    const [box, name] = [root.getBoundingClientRect(), over.it.getBoundingClientRect()];
    const zoom = zoomAt(over.it);
    const left = Math.min((name.left - box.left) / zoom - 9, box.width / zoom - own.current!.offsetWidth - 8);
    setAt({ left: Math.max(8, left), top: (name.top - box.top) / zoom - 7 });
    window.addEventListener("scroll", hide, true);
    return () => window.removeEventListener("scroll", hide, true);
  }, [over]);
  return over && createPortal(<span ref={own} className="ftip" role="tooltip" style={at}>{spelled(over.text)}</span>, document.querySelector(".sv")!);
}
const hide = () => tips.hide();

const classOf = ({ isFolder }: Mention) => `at fm${isFolder ? " fd" : ""}`;
function iconsOf(it: Mention): [name: string, value: string][] {
  if (it.isFolder) return [];
  const { dark, light } = iconUrlsOf(it.path ?? it.name);
  return [["--fi", dark], ["--fl", light]].map(([name, url]) => [name!, `url(${JSON.stringify(new URL(url!, document.baseURI).href)})`]);
}

function folder(): Element {
  const make = (name: string, all: Record<string, string>) => {
    const it = document.createElementNS("http://www.w3.org/2000/svg", name);
    for (const [key, value] of Object.entries(all)) it.setAttribute(key, value);
    return it;
  };
  const it = make("svg", { viewBox: "0 0 16 16", fill: "none", stroke: "currentColor", "stroke-width": "1.5", "stroke-linejoin": "round", "aria-hidden": "true" });
  it.append(make("path", { d: ui.folder }));
  return it;
}

/** A mention in the message field, with all of its text. */
export function mentionNode(text: string, name: Said, mention: Mention): HTMLElement {
  const it = document.createElement("span");
  it.className = classOf(mention);
  it.contentEditable = "false";
  for (const [key, value] of iconsOf(mention)) it.style.setProperty(key, value);
  if (text.length > LONG) it.style.whiteSpace = "normal";
  if (mention.isFolder) it.append(folder());
  for (const piece of piecesOf(text, name)) {
    if (!piece.isHidden) it.append(piece.text);
    else it.append(Object.assign(document.createElement("i"), { className: "hid", textContent: piece.text }));
  }
  return it;
}

/** What was said, with the files that it names. */
export function SaidText({ text, names, open }: { text: string; names: Said[]; open: (it: Mention) => void }) {
  return (
    <>
      {names.map((it, n) => {
        const own = text.slice(it.from, it.to);
        const { mention } = it;
        return (
          <Fragment key={n}>
            {spelled(text.slice(names[n - 1]?.to ?? 0, it.from))}
            {mention ? <Named text={own} name={it} mention={mention} open={open} /> : <span className={it.isMark ? "at onpage" : "at"}>{spelled(own)}</span>}
          </Fragment>
        );
      })}
      {spelled(text.slice(names.at(-1)?.to ?? 0))}
    </>
  );
}

function Named({ text, name, mention, open }: { text: string; name: Said; mention: Mention; open: (it: Mention) => void }) {
  useEffect(() => hide, []);
  const press = () => {
    hide();
    open(mention);
  };
  return (
    <span
      className={classOf(mention)} role="button" tabIndex={0} title=""
      style={{ ...Object.fromEntries(iconsOf(mention)), ...(text.length > LONG ? { whiteSpace: "normal" } : {}) } as CSSProperties}
      onMouseEnter={(event) => tips.show(event.currentTarget, mention.tip)} onMouseLeave={hide}
      onClick={press}
      onKeyDown={(event) => {
        if (event.key !== "Enter" && event.key !== " ") return;
        event.preventDefault();
        press();
      }}
    >
      {mention.isFolder && <Ui of="folder" />}
      {piecesOf(text, name).map((it, n) => (it.isHidden ? <i key={n} className="hid">{spelled(it.text)}</i> : <Fragment key={n}>{spelled(it.text)}</Fragment>))}
    </span>
  );
}
