import { type RefObject, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { type Bytes, sized } from "../model/bytes";
import type { Conversation } from "../model/conversation";
import { type PDFPageProxy, Pdf, type PdfLink, draws, linksOf, wordsOver } from "../model/pdf";
import { ComingPicture } from "./Coming";
import { Ui } from "./icons";
import { Beside, PickedBar } from "./PickedBar";
import { OpenLink } from "./Rich";
import { useRead } from "./useBytes";
import { Foot, STEPS, ZoomButtons } from "./ZoomBox";

/** The space over each page, in points. */
const GAP = 14;
interface Size { width: number; height: number }

/** A PDF, of which the pages near those in view are read and drawn. */
export default function PdfView({ bytes, path, at, fails }: { bytes: Bytes; path: string; at: Conversation | null; fails: (why: string) => void }) {
  const [asks, setAsks] = useState<{ gives: (password: string) => void; wasWrong: boolean } | null>(null);
  const open = useRef<(() => void) | null>(null);
  const reads = useRef(0);
  const kept = useRef<Kept>({ top: 0, own: null, hasRail: false });
  const { it, problem } = useRead(bytes, async (isOver) => {
    open.current?.();
    const { ready, stop } = Pdf.open(bytes, (gives, wasWrong) => !isOver() && setAsks({ gives: (password) => (setAsks(null), gives(password)), wasWrong }));
    open.current = stop;
    const pdf = await ready;
    open.current = () => pdf.close();
    pdf.stuck = () => !isOver() && fails("This PDF takes too long to read.");
    const first = await pdf.page(1);
    const { width, height } = first.getViewport({ scale: 1 });
    return { pdf, size: { width, height }, n: (reads.current += 1) };
  });
  useEffect(() => () => open.current?.(), []);
  useEffect(() => {
    if (problem) fails(/password/i.test(problem.message) ? "It has a password." : "This PDF is damaged, or can’t be read.");
  }, [problem]);
  if (asks) return <><div className="paper vw"><Password key={`${asks.wasWrong}`} {...asks} /></div><Foot facts={["PDF", sized(bytes.size)]} /></>;
  if (!it) return <><div className="paper vw"><ComingPicture label="Reading the PDF" /></div><Foot facts={["PDF", sized(bytes.size)]} /></>;
  // A file that was written again can have other pages, and is as far down as the one before.
  return <Pages key={it.n} kept={kept.current} pdf={it.pdf} size={it.size} bytes={bytes.size} path={path} at={at} />;
}

function Password({ gives, wasWrong }: { gives: (password: string) => void; wasWrong: boolean }) {
  const [text, type] = useState("");
  return (
    <form className="vwpw" onSubmit={(event) => { event.preventDefault(); if (text) gives(text); }}>
      <Ui of="key-round" size={28} color="var(--dim)" />
      <label htmlFor="pdf-password">{wasWrong ? "That password is not right." : "This PDF has a password."}</label>
      <span><input id="pdf-password" type="password" className="well" autoFocus autoComplete="off" value={text} onChange={(event) => type(event.target.value)} /><button type="submit" className="ch go" disabled={!text}>Open</button></span>
    </form>
  );
}

/** Where each page begins, and the height of all of them. */
function placed(sizes: Size[], scale: number): { tops: number[]; high: number } {
  let high = GAP;
  const tops = sizes.map((it) => {
    const top = high;
    high += Math.round(it.height * scale) + GAP;
    return top;
  });
  return { tops, high };
}
const LEAST = 0.25;
const MOST = 5;

interface Kept { top: number; own: number | null; hasRail: boolean }
function Pages({ pdf, size, bytes, path, at, kept }: { kept: Kept; pdf: Pdf; size: Size; bytes: number; path: string; at: Conversation | null }) {
  const box = useRef<HTMLDivElement>(null);
  const [room, setRoom] = useState({ width: 500, height: 700 });
  const [own, setOwn] = useState(kept.own);
  const [top, setTop] = useState(kept.top);
  const [hasRail, setRail] = useState(kept.hasRail);
  Object.assign(kept, { top, own, hasRail });
  const [sizes, setSizes] = useState<Size[]>(() => Array.from({ length: pdf.count }, () => size));
  const [picked, pick] = useState<{ first: number; last: number; text: string; top: number; bottom: number } | null>(null);
  useLayoutEffect(() => {
    const eye = new ResizeObserver(() => box.current?.clientWidth && setRoom({ width: box.current.clientWidth, height: box.current.clientHeight }));
    box.current!.scrollTop = kept.top;
    eye.observe(box.current!);
    return () => eye.disconnect();
  }, []);
  const widest = useMemo(() => sizes.reduce((most, it) => Math.max(most, it.width), 1), [sizes]);
  const fit = Math.min(1.6, Math.max(LEAST, (room.width - 32) / widest));
  const scale = own ?? fit;
  const { tops, high } = useMemo(() => placed(sizes, scale), [sizes, scale]);
  const page = Math.max(0, tops.findLastIndex((it) => it <= top + room.height * 0.4));
  // What is in view stays there when the pages get another size.
  const held = useRef({ tops, scale });
  useLayoutEffect(() => {
    const was = held.current;
    held.current = { tops, scale };
    if (was.tops === tops) return;
    const it = box.current!;
    const n = Math.max(0, was.tops.findLastIndex((one) => one <= it.scrollTop));
    it.scrollTop = tops[n]! + ((it.scrollTop - was.tops[n]!) * scale) / was.scale;
  }, [tops, scale]);
  const isReal = useCallback((n: number, real: Size) => setSizes((was) => (Math.abs(was[n]!.width - real.width) < 1 && Math.abs(was[n]!.height - real.height) < 1 ? was : was.with(n, real))), []);
  const zoomTo = (to: number | null) => {
    pick(null);
    setOwn(to === null ? null : Math.max(LEAST, Math.min(MOST, to)));
  };
  const now = useRef({ scale, zoomTo });
  now.current = { scale, zoomTo };
  useEffect(() => {
    const it = box.current!;
    // Two fingers on a trackpad come as a wheel with Control.
    const wheel = (event: WheelEvent) => {
      if (!event.ctrlKey && !event.metaKey) return;
      event.preventDefault();
      now.current.zoomTo(now.current.scale * Math.exp(-event.deltaY * 0.01));
    };
    it.addEventListener("wheel", wheel, { passive: false });
    return () => it.removeEventListener("wheel", wheel);
  }, []);
  const show = (n: number) => box.current!.scrollTo({ top: tops[Math.max(0, Math.min(pdf.count, n) - 1)]! - GAP });
  const selects = () => {
    const all = getSelection();
    if (!all?.rangeCount || !at) return;
    const range = all.getRangeAt(0);
    const pageOf = (node: Node) => (node instanceof Element ? node : node.parentElement)?.closest<HTMLElement>(".vwpg");
    const [from, to] = [pageOf(range.startContainer), pageOf(range.endContainer)];
    const text = all.toString().trim();
    if (!from || !text || !box.current!.contains(from)) return;
    const [rect, outer] = [range.getBoundingClientRect(), box.current!.getBoundingClientRect()];
    const by = outer.height / box.current!.offsetHeight || 1;
    const place = (y: number) => (y - outer.top) / by + box.current!.scrollTop;
    const first = Number(from.dataset.n);
    pick({ first, last: Math.max(first, Number(to?.dataset.n ?? first)), text, top: place(rect.top), bottom: place(rect.bottom) });
  };
  const [from, to] = [Math.max(0, tops.findLastIndex((it) => it <= top) - 1), tops.findLastIndex((it) => it < top + room.height) + 1];
  return (
    <>
      <div className="paper vw" style={{ display: "flex" }}>
        {hasRail && <Rail pdf={pdf} sizes={sizes} page={page} show={show} />}
        <div
          ref={box} className="vwd scroll" tabIndex={0} role="group" aria-label="The pages" onScroll={({ currentTarget }) => setTop(currentTarget.scrollTop)}
          onMouseDown={(event) => !(event.target as Element).closest(".beside-pick") && pick(null)} onMouseUp={(event) => !(event.target as Element).closest(".beside-pick") && setTimeout(selects)}
        >
          <div style={{ position: "relative", height: high, width: Math.max(widest * scale + 32, room.width), margin: "0 auto" }}>
            {sizes.slice(from, to + 1).map((it, k) => (
              <Page key={from + k} pdf={pdf} n={from + k} size={it} scale={scale} top={tops[from + k]!} isReal={isReal} show={show} />
            ))}
          </div>
          {picked && at && (
            <Beside top={picked.top} bottom={picked.bottom}>
              <PickedBar
                at={at} of={null} name={picked.first === picked.last ? `Page ${picked.first}` : `Pages ${picked.first} to ${picked.last}`} canAttach clear={() => { pick(null); getSelection()?.removeAllRanges(); }}
                attach={(note) => at.attachLines({ excerpt: { path, first: picked.first, last: picked.last, text: picked.text, part: true }, ...(note ? { note } : {}) })}
              />
            </Beside>
          )}
        </div>
      </div>
      <Foot facts={["PDF", sized(bytes), ...(pdf.isCut ? [`First ${pdf.count.toLocaleString()} pages`] : [])]}>
        <span className="vwn">
          <button type="button" className={`ib sm ${hasRail ? "on" : ""}`} aria-label="Small pages" title={hasRail ? "Hide the small pages" : "Show small pages"} aria-pressed={hasRail} onClick={() => setRail(!hasRail)}><Ui of="gallery-vertical-end" size={15} /></button>
          <label>
            Page <input
              type="text" inputMode="numeric" aria-label="Page" className="well" key={page} defaultValue={page + 1} onFocus={(event) => event.currentTarget.select()}
              onKeyDown={(event) => event.key === "Enter" && show(Number(event.currentTarget.value) || 1)}
            /> of {pdf.count.toLocaleString()}
          </label>
        </span>
        <ZoomButtons
          scale={scale} isFit={own === null} by={zoomTo} fits="Fit the width"
          step={(d) => zoomTo(d > 0 ? STEPS.find((it) => it > scale * 1.01) ?? MOST : STEPS.findLast((it) => it < scale * 0.99) ?? LEAST)}
        />
      </Foot>
    </>
  );
}

/** A canvas in `box` with the page at `scale`. What was drawn stays until the next one is whole. */
function useDrawn(pdf: Pdf, box: RefObject<HTMLElement | null>, page: PDFPageProxy | null, scale: number, wait: number, dots?: number): boolean {
  const [isThere, setThere] = useState(false);
  const was = useRef(false);
  useEffect(() => {
    if (!page) return;
    let drawing: ReturnType<typeof draws> | null = null;
    // A zoom has many steps, and only the last one is worth its work.
    const timer = setTimeout(() => {
      drawing = draws(page, scale, dots);
      const { canvas } = drawing;
      pdf.while(drawing.done).then(() => {
        box.current?.replaceChildren(canvas);
        was.current = true;
        setThere(true);
      }, () => {});
    }, was.current ? wait : 0);
    return () => {
      clearTimeout(timer);
      drawing?.stop();
    };
  }, [page, scale]);
  return isThere;
}
function usePage(pdf: Pdf, n: number): PDFPageProxy | null {
  const [page, set] = useState<PDFPageProxy | null>(null);
  useEffect(() => {
    let isOver = false;
    pdf.page(n + 1).then((it) => !isOver && set(it), () => {});
    return () => {
      isOver = true;
    };
  }, [pdf, n]);
  return page;
}

function Page({ pdf, n, size, scale, top, isReal, show }: { pdf: Pdf; n: number; size: Size; scale: number; top: number; isReal: (n: number, size: Size) => void; show: (page: number) => void }) {
  const [canvas, words] = [useRef<HTMLDivElement>(null), useRef<HTMLDivElement>(null)];
  const openLink = useContext(OpenLink);
  const page = usePage(pdf, n);
  const isThere = useDrawn(pdf, canvas, page, scale, 120);
  const [links, setLinks] = useState<PdfLink[]>([]);
  useEffect(() => {
    if (!page) return;
    const { width, height } = page.getViewport({ scale: 1 });
    isReal(n, { width, height });
    let isOver = false;
    void pdf.while(wordsOver(page, words.current!, () => isOver)).catch(() => {});
    pdf.while(linksOf(page)).then((it) => !isOver && setLinks(it), () => {});
    return () => {
      isOver = true;
    };
  }, [page]);
  return (
    <div className="vwpg" data-n={n + 1} role="group" aria-label={`Page ${n + 1}`} style={{ top, width: size.width * scale, height: size.height * scale, "--total-scale-factor": scale } as React.CSSProperties}>
      <div ref={canvas} className="vwink" />
      {!isThere && <ComingPicture label={`Reading page ${n + 1}`} />}
      <div ref={words} className="textLayer" />
      {links.map(({ box, url, to }, k) => (
        <button
          key={k} type="button" className="vwln" aria-label={url ?? "Go to another page"} title={url ?? undefined}
          style={{ left: `${box.left * 100}%`, top: `${box.top * 100}%`, width: `${box.width * 100}%`, height: `${box.height * 100}%` }}
          onClick={() => (url ? openLink(url) : void pdf.pageOf(to).then((it) => it && show(it)))}
        />
      ))}
    </div>
  );
}

/** The width of a small page. */
const SMALL = 60;
function Rail({ pdf, sizes, page, show }: { pdf: Pdf; sizes: Size[]; page: number; show: (page: number) => void }) {
  const box = useRef<HTMLDivElement>(null);
  const [view, setView] = useState({ top: 0, high: 700 });
  const tops = useMemo(() => {
    let high = 12;
    return [...sizes.map((it) => {
      const top = high;
      high += Math.round((it.height / it.width) * SMALL) + 30;
      return top;
    }), high];
  }, [sizes]);
  useLayoutEffect(() => {
    const it = box.current!;
    setView({ top: it.scrollTop, high: it.clientHeight });
  }, []);
  useEffect(() => {
    const it = box.current!;
    if (tops[page]! < it.scrollTop || tops[page + 1]! > it.scrollTop + it.clientHeight) it.scrollTop = tops[page]! - it.clientHeight / 3;
  }, [page]);
  const [from, to] = [Math.max(0, tops.findLastIndex((it) => it <= view.top)), tops.findLastIndex((it) => it < view.top + view.high)];
  return (
    <div ref={box} className="vwr scroll" role="group" aria-label="Small pages" onScroll={({ currentTarget }) => setView({ top: currentTarget.scrollTop, high: currentTarget.clientHeight })}>
      <div style={{ position: "relative", height: tops.at(-1) }}>
        {sizes.slice(from, to + 1).map((it, k) => <Small key={from + k} pdf={pdf} n={from + k} size={it} top={tops[from + k]!} isOn={page === from + k} press={() => show(from + k + 1)} />)}
      </div>
    </div>
  );
}
function Small({ pdf, n, size, top, isOn, press }: { pdf: Pdf; n: number; size: Size; top: number; isOn: boolean; press: () => void }) {
  const canvas = useRef<HTMLSpanElement>(null);
  const page = usePage(pdf, n);
  useDrawn(pdf, canvas, page, SMALL / size.width, 0);
  return (
    <button type="button" aria-label={`Go to page ${n + 1}`} aria-current={isOn || undefined} style={{ top }} onClick={press}>
      <span ref={canvas} style={{ height: Math.round((size.height / size.width) * SMALL) }} />{n + 1}
    </button>
  );
}
