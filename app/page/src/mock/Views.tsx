import { type PointerEvent as Press, type ReactNode, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { colored, inked } from "../model/colors";
import type { Conversation } from "../model/conversation";
import { FileIcon } from "../ui/FileIcon";
import { Icon, Line, Ui, WIDE } from "../ui/icons";
import { Beside, PickedBar } from "../ui/PickedBar";
import { Rich } from "../ui/Rich";
import { Segments } from "../ui/Segments";
import { CELLS, CHANGED_ROWS, HEAD, type View } from "./data";

const Play = ({ isOn, size = 16 }: { isOn: boolean; size?: number }) => (
  <svg aria-hidden width={size} height={size} viewBox="0 0 16 16" fill="currentColor">
    {isOn ? <path d="M4 2.8h2.6v10.4H4zM9.400 2.800H12v10.400H9.400z" /> : <path d="M4.300 2.700c0-.7.8-1.100 1.400-.8l8 5.200c.5.400.5 1.200 0 1.600l-8 5.300c-.6.400-1.400 0-1.400-.8z" />}
  </svg>
);
const MINUS = "M3.200 8h9.600";
const SOUND = "M7.300 3.100 4.500 5.400H2.700a.7.700 0 0 0-.7.700v3.800c0 .4.300.7.700.7h1.800l2.800 2.300c.400.300 1 0 1-.5V3.600c0-.5-.6-.8-1-.5M10.700 6a2.800 2.800 0 0 1 0 4M12.700 4a5.600 5.600 0 0 1 0 8";
const MUTE = "M7.300 3.100 4.500 5.400H2.700a.7.700 0 0 0-.7.700v3.800c0 .4.300.7.700.7h1.800l2.800 2.300c.400.300 1 0 1-.5V3.600c0-.5-.6-.8-1-.5M11 6.200l3.500 3.600M14.500 6.200 11 9.800";
const LOOP = "M11.300 1.300 14 4l-2.700 2.700M2 7.300V6.700A2.700 2.700 0 0 1 4.700 4H14M4.700 14.700 2 12l2.700-2.700M14 8.700v.6A2.700 2.700 0 0 1 11.300 12H2";

/** What stands under a file: what it is, and what changes how it is seen. */
const Foot = ({ facts, children }: { facts: ReactNode[]; children?: ReactNode }) => (
  <div className="vwf"><span className="vwfs">{facts.map((it, n) => <span key={n}>{it}</span>)}</span>{children}</div>
);
const clock = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;

/* Zoom */
const STEPS = [0.1, 0.25, 0.5, 0.75, 1, 1.5, 2, 3, 4, 8, 16, 32];
interface Zoom { scale: number; x: number; y: number; isFit: boolean; by: (to: number | null, at?: { x: number; y: number }) => void; step: (d: 1 | -1) => void; move: (x: number, y: number) => void; box: (it: HTMLDivElement | null) => void }
function useZoom(width: number, height: number): Zoom {
  const [it, box] = useState<HTMLDivElement | null>(null);
  const [room, setRoom] = useState({ w: 400, h: 400 });
  const [own, set] = useState<{ s: number | null; x: number; y: number }>({ s: null, x: 0, y: 0 });
  useLayoutEffect(() => {
    if (!it) return;
    const eye = new ResizeObserver(() => it.clientWidth && setRoom({ w: it.clientWidth, h: it.clientHeight }));
    eye.observe(it);
    return () => eye.disconnect();
  }, [it]);
  const fit = Math.min(1, (room.w - 32) / width, (room.h - 32) / height);
  const keep = (s: number, x: number, y: number) => {
    const [mx, my] = [Math.max(0, (width * s - room.w) / 2 + 24), Math.max(0, (height * s - room.h) / 2 + 24)];
    return { x: Math.max(-mx, Math.min(mx, x)), y: Math.max(-my, Math.min(my, y)) };
  };
  const scale = own.s ?? fit;
  const by: Zoom["by"] = (to, at = { x: 0, y: 0 }) => set((was) => {
    if (to === null) return { s: null, x: 0, y: 0 };
    const from = was.s ?? fit;
    const s = Math.max(Math.min(fit, 0.1), Math.min(32, to));
    return { s, ...keep(s, at.x - ((at.x - was.x) * s) / from, at.y - ((at.y - was.y) * s) / from) };
  });
  return {
    scale, x: own.x, y: own.y, isFit: own.s === null, by, box,
    step: (d) => by(d > 0 ? STEPS.find((it) => it > scale * 1.01) ?? 32 : STEPS.findLast((it) => it < scale * 0.99) ?? 0.1),
    move: (x, y) => set((was) => ({ ...was, ...keep(was.s ?? fit, was.x + x, was.y + y) })),
  };
}
const ZoomButtons = ({ scale, isFit, step, by, fits = "Fit in the panel" }: Pick<Zoom, "scale" | "isFit" | "step" | "by"> & { fits?: string }) => (
  <span className="vwz">
    <button type="button" className="ib sm" aria-label="Zoom out" title="Zoom out" onClick={() => step(-1)}><Line d={MINUS} /></button>
    <button type="button" className="tx vwp" title={isFit ? "Show its real size" : fits} onClick={() => by(isFit ? 1 : null)}>{Math.round(scale * 100)}%</button>
    <button type="button" className="ib sm" aria-label="Zoom in" title="Zoom in" onClick={() => step(1)}><Icon of="PLUS" /></button>
  </span>
);

type Ground = "checks" | "light" | "dark";
/** Where a picture lies. It is dragged, and zoomed at the pointer. */
function Stage({ zoom, width, height, ground = null, label, isMain = true, children }: { zoom: Zoom; width: number; height: number; ground?: Ground | null; label: string; isMain?: boolean; children: ReactNode }) {
  const mine = useRef<HTMLDivElement>(null);
  const now = useRef(zoom);
  now.current = zoom;
  const [isHeld, hold] = useState(false);
  const { box: measure } = zoom;
  useLayoutEffect(() => { if (isMain) measure(mine.current); }, [isMain, measure]);
  useEffect(() => {
    const it = mine.current!;
    const wheel = (event: WheelEvent) => {
      event.preventDefault();
      const z = now.current;
      const box = it.getBoundingClientRect();
      if (event.ctrlKey || event.metaKey) z.by(z.scale * Math.exp(-event.deltaY * 0.01), { x: event.clientX - box.left - box.width / 2, y: event.clientY - box.top - box.height / 2 });
      else z.move(-event.deltaX, -event.deltaY);
    };
    it.addEventListener("wheel", wheel, { passive: false });
    return () => it.removeEventListener("wheel", wheel);
  }, []);
  const at = (event: { clientX: number; clientY: number }) => {
    const box = mine.current!.getBoundingClientRect();
    return { x: event.clientX - box.left - box.width / 2, y: event.clientY - box.top - box.height / 2 };
  };
  return (
    <div
      ref={mine} className={`vws ${isHeld ? "held" : ""}`} tabIndex={0} role="group" aria-label={label}
      onPointerDown={(event) => { if (event.button) return; event.currentTarget.setPointerCapture(event.pointerId); hold(true); }}
      onPointerMove={(event) => isHeld && zoom.move(event.movementX, event.movementY)} onPointerUp={() => hold(false)} onPointerCancel={() => hold(false)}
      onDoubleClick={(event) => zoom.by(zoom.isFit ? Math.max(1, zoom.scale * 2) : null, at(event))}
      onKeyDown={(event) => {
        if (event.metaKey || event.ctrlKey) return;
        const to = { ArrowLeft: [40, 0], ArrowRight: [-40, 0], ArrowUp: [0, 40], ArrowDown: [0, -40] }[event.key];
        if (to) zoom.move(to[0]!, to[1]!);
        else if (event.key === "+" || event.key === "=") zoom.step(1);
        else if (event.key === "-") zoom.step(-1);
        else if (event.key === "0") zoom.by(null);
        else return;
        event.preventDefault();
      }}
    >
      <div className={`vwi ${ground ?? ""} ${zoom.scale >= 3 ? "px" : ""}`} style={{ width: width * zoom.scale, height: height * zoom.scale, transform: `translate(-50%,-50%) translate(${zoom.x}px,${zoom.y}px)` }}>{children}</div>
    </div>
  );
}

function Picture({ it, name }: { it: View & { is: "picture" }; name: string }) {
  const zoom = useZoom(it.width, it.height);
  const [ground, setGround] = useState<Ground>("checks");
  return (
    <>
      <div className="paper vw"><Stage zoom={zoom} width={it.width} height={it.height} ground={it.isClear ? ground : null} label={name}><img src={it.url} alt={name} draggable={false} /></Stage></div>
      <Foot facts={[`${it.width} × ${it.height}`, it.kind, it.size]}>
        {it.isClear && (
          <span className="vwg" role="group" aria-label="What lies behind it">
            {(["checks", "light", "dark"] as const).map((one) => <button key={one} type="button" className={`vwgb ${one}`} aria-label={{ checks: "Checks", light: "Light", dark: "Dark" }[one]} title={{ checks: "Checks behind it", light: "Light behind it", dark: "Dark behind it" }[one]} aria-pressed={ground === one} onClick={() => setGround(one)} />)}
          </span>
        )}
        <ZoomButtons {...zoom} />
      </Foot>
    </>
  );
}

/* PDF */
const PAGE = 595;
const PAGE_H = 842;
function Pdf({ it, at, path }: { it: View & { is: "pdf" }; at: Conversation; path: string }) {
  const box = useRef<HTMLDivElement>(null);
  const [room, setRoom] = useState(500);
  const [own, setOwn] = useState<number | null>(null);
  const [page, setPage] = useState(1);
  const [hasRail, setRail] = useState(false);
  const [picked, pick] = useState<{ page: number; text: string; top: number; bottom: number } | null>(null);
  useLayoutEffect(() => {
    const eye = new ResizeObserver(() => box.current && setRoom(box.current.clientWidth));
    eye.observe(box.current!);
    return () => eye.disconnect();
  }, []);
  const scale = own ?? Math.min(1.6, (room - 32) / PAGE);
  const tall = PAGE_H * scale + 14;
  const show = (n: number) => box.current!.scrollTo({ top: (n - 1) * tall, behavior: "smooth" });
  const zoomTo = (to: number | null) => {
    const it = box.current!;
    const part = it.scrollTop / tall;
    setOwn(to);
    requestAnimationFrame(() => (it.scrollTop = part * (PAGE_H * (to ?? Math.min(1.6, (room - 32) / PAGE)) + 14)));
  };
  const selects = () => {
    const all = getSelection()!;
    const from = all.rangeCount ? (all.getRangeAt(0).startContainer.parentElement?.closest<HTMLElement>(".vwpg") ?? null) : null;
    const text = all.toString().trim();
    if (!from || !text) return;
    const [rect, outer] = [all.getRangeAt(0).getBoundingClientRect(), box.current!.getBoundingClientRect()];
    const down = box.current!.scrollTop - outer.top;
    pick({ page: Number(from.dataset.n), text, top: rect.top + down, bottom: rect.bottom + down });
  };
  return (
    <>
      <div className="paper vw" style={{ display: "flex" }}>
        {hasRail && (
          <div className="vwr scroll" role="group" aria-label="Pages">
            {it.pages.map((html, n) => (
              <button key={n} type="button" aria-label={`Page ${n + 1}`} aria-current={page === n + 1} onClick={() => show(n + 1)}>
                <span><i className="vwpg" aria-hidden style={{ transform: `scale(${60 / PAGE})` }} dangerouslySetInnerHTML={{ __html: html }} /></span>{n + 1}
              </button>
            ))}
          </div>
        )}
        <div
          ref={box} className="vwd scroll" onScroll={({ currentTarget: one }) => setPage(Math.min(it.pages.length, Math.floor((one.scrollTop + one.clientHeight * 0.4) / tall) + 1))}
          onMouseDown={() => pick(null)} onMouseUp={() => setTimeout(selects)}
        >
          {it.pages.map((html, n) => (
            <div key={n} className="vwpo" style={{ width: PAGE * scale, height: PAGE_H * scale }}>
              <div className="vwpg" data-n={n + 1} style={{ transform: `scale(${scale})` }} dangerouslySetInnerHTML={{ __html: html }} />
            </div>
          ))}
          {picked && (
            <Beside top={picked.top} bottom={picked.bottom}>
              <PickedBar
                at={at} of={null} name={`Page ${picked.page}`} canAttach clear={() => { pick(null); getSelection()?.removeAllRanges(); }}
                attach={(note) => at.attachLines({ excerpt: { path, first: picked.page, last: picked.page, text: picked.text, part: true }, ...(note ? { note } : {}) })}
              />
            </Beside>
          )}
        </div>
      </div>
      <Foot facts={[it.size]}>
        <span className="vwn">
          <button type="button" className={`ib sm ${hasRail ? "on" : ""}`} aria-label="Pages" title={hasRail ? "Hide the small pages" : "Show small pages"} aria-pressed={hasRail} onClick={() => setRail(!hasRail)}><Ui of="gallery-vertical-end" size={15} /></button>
          <label>Page <input type="text" inputMode="numeric" aria-label="Page" className="well" key={page} defaultValue={page} onFocus={(event) => event.currentTarget.select()} onKeyDown={(event) => { if (event.key === "Enter") show(Math.max(1, Math.min(it.pages.length, Number(event.currentTarget.value) || 1))); }} /> of {it.pages.length}</label>
        </span>
        <ZoomButtons scale={scale} isFit={own === null} by={zoomTo} step={(d) => zoomTo(d > 0 ? STEPS.find((one) => one > scale * 1.01) ?? 4 : Math.max(0.25, STEPS.findLast((one) => one < scale * 0.99) ?? 0.25))} fits="Fit the width" />
      </Foot>
    </>
  );
}

/* Sound and film */
const SPEEDS = [1, 1.25, 1.5, 2, 0.5];
/** The whole file, so that any place in it can be gone to. */
function useWhole(url: string) {
  const [is, set] = useState<string>();
  useEffect(() => {
    let own: string | undefined;
    let isOver = false;
    void fetch(url).then((it) => it.blob()).then((it) => { if (!isOver) set((own = URL.createObjectURL(it))); }, () => set(url));
    return () => { isOver = true; if (own) URL.revokeObjectURL(own); };
  }, [url]);
  return is;
}
function usePlayer<It extends HTMLMediaElement>() {
  const own = useRef<It>(null);
  const [now, set] = useState({ isOn: false, at: 0, length: 0, speed: 1, isMute: false, isLoop: false });
  const change = (it: Partial<typeof now>) => set((was) => ({ ...was, ...it }));
  useEffect(() => {
    if (!now.isOn) return;
    let frame = 0;
    const tick = () => { if (own.current) change({ at: own.current.currentTime }); frame = requestAnimationFrame(tick); };
    tick();
    return () => cancelAnimationFrame(frame);
  }, [now.isOn]);
  const flip = () => (own.current!.paused ? void own.current!.play().catch(() => {}) : own.current!.pause());
  return {
    own, now, flip,
    seek: (to: number) => { own.current!.currentTime = Math.max(0, Math.min(now.length || 0, to)); change({ at: own.current!.currentTime }); },
    faster: () => { const speed = SPEEDS[(SPEEDS.indexOf(now.speed) + 1) % SPEEDS.length]!; own.current!.playbackRate = speed; change({ speed }); },
    mute: () => { own.current!.muted = !now.isMute; change({ isMute: !now.isMute }); },
    loop: () => { own.current!.loop = !now.isLoop; change({ isLoop: !now.isLoop }); },
    hears: {
      onPlay: () => change({ isOn: true }), onPause: () => change({ isOn: false }),
      onLoadedMetadata: (event: { currentTarget: HTMLMediaElement }) => Number.isFinite(event.currentTarget.duration) && change({ length: event.currentTarget.duration }),
    },
    keys: (event: React.KeyboardEvent) => {
      if (event.key === " ") flip();
      else if (event.key === "ArrowLeft" || event.key === "ArrowRight") { const d = event.key === "ArrowLeft" ? -1 : 1; own.current!.currentTime += d; change({ at: own.current!.currentTime }); }
      else return;
      event.preventDefault();
    },
  };
}
type Player = ReturnType<typeof usePlayer>;
const Controls = ({ it, children }: { it: Pick<Player, "now" | "flip" | "faster">; children?: ReactNode }) => (
  <>
    <button type="button" className="vwplay" aria-label={it.now.isOn ? "Pause" : "Play"} title={`${it.now.isOn ? "Pause" : "Play"} (Space)`} onClick={it.flip}><Play isOn={it.now.isOn} /></button>
    <span className="vwt">{clock(it.now.at)} <span>of {clock(Math.round(it.now.length))}</span></span>
    <span style={{ flex: 1 }} />
    <button type="button" className="tx vwp" title="How fast it plays" onClick={it.faster}>{it.now.speed}×</button>
    {children}
  </>
);
const drags = (to: (part: number) => void) => {
  const at = (event: Press<HTMLElement>) => { const box = event.currentTarget.getBoundingClientRect(); to(Math.max(0, Math.min(1, (event.clientX - box.left) / box.width))); };
  return { onPointerDown: (event: Press<HTMLElement>) => { event.currentTarget.setPointerCapture(event.pointerId); at(event); }, onPointerMove: (event: Press<HTMLElement>) => { if (event.buttons & 1) at(event); } };
};
function Sound({ it, name }: { it: View & { is: "audio" }; name: string }) {
  const player = usePlayer<HTMLAudioElement>();
  const { now } = player;
  const part = now.length ? now.at / now.length : 0;
  const most = Math.max(...it.peaks);
  return (
    <>
      <div className="paper vw vwa" tabIndex={0} role="group" aria-label={name} onKeyDown={player.keys}>
        <audio ref={player.own} src={useWhole(it.url)} preload="metadata" {...player.hears} />
        <div className="vwav" role="slider" aria-label="Place in the sound" aria-valuemin={0} aria-valuemax={Math.round(now.length)} aria-valuenow={Math.round(now.at)} tabIndex={-1} {...drags((to) => player.seek(to * now.length))}>
          <svg viewBox="0 0 480 120" preserveAspectRatio="none">{it.peaks.map((peak, n) => { const h = Math.max(2, (peak / most) * 114); return <rect key={n} x={n * 3} y={60 - h / 2} width={2} height={h} rx={1} className={n / it.peaks.length < part ? "on" : ""} />; })}</svg>
          <i style={{ left: `${part * 100}%` }} />
        </div>
        <div className="vwc"><Controls it={player}><button type="button" className={`ib sm ${now.isLoop ? "on" : ""}`} aria-label="Repeat" title="Repeat" aria-pressed={now.isLoop} onClick={player.loop}><Line d={LOOP} /></button></Controls></div>
      </div>
      <Foot facts={it.facts} />
    </>
  );
}
const FILM = document.createElement("video").canPlayType('video/mp4; codecs="avc1.42E01E"') ? "mock/demo.mp4" : "mock/demo.webm";
function Film({ it, name, at }: { it: View & { is: "video" }; name: string; at: Conversation }) {
  const player = usePlayer<HTMLVideoElement>();
  const box = useRef<HTMLDivElement>(null);
  const { now } = player;
  const frame = () => {
    const film = player.own.current!;
    const canvas = Object.assign(document.createElement("canvas"), { width: film.videoWidth, height: film.videoHeight });
    canvas.getContext("2d")!.drawImage(film, 0, 0);
    canvas.toBlob(async (blob) => blob && at.attach([{ name: `${name.replace(/\..*/, "")}-${clock(film.currentTime).replace(":", "-")}.png`, bytes: new Uint8Array(await blob.arrayBuffer()) }]));
  };
  return (
    <>
      <div ref={box} className="paper vw vwv" tabIndex={0} role="group" aria-label={name} onKeyDown={player.keys}>
        <div className="vwvs" onClick={player.flip}><video ref={player.own} src={useWhole(FILM)} preload="auto" playsInline {...player.hears} /></div>
        <div className="vwsc" role="slider" aria-label="Place in the video" aria-valuemin={0} aria-valuemax={Math.round(now.length)} aria-valuenow={Math.round(now.at)} tabIndex={-1} {...drags((to) => player.seek(to * now.length))}><i style={{ width: `${now.length ? (now.at / now.length) * 100 : 0}%` }} /></div>
        <div className="vwc">
          <Controls it={player}>
            <button type="button" className="ib sm" aria-label={now.isMute ? "Sound on" : "Sound off"} title={now.isMute ? "Sound on" : "Sound off"} onClick={player.mute}><Line d={now.isMute ? MUTE : SOUND} /></button>
            <button type="button" className="ib sm" aria-label="Attach this frame to the message" title="Attach this frame to the message" onClick={frame}><Ui of="camera" size={16} /></button>
            <button type="button" className="ib sm" aria-label="Full screen" title="Full screen" onClick={() => void (document.fullscreenElement ? document.exitFullscreen() : box.current!.requestFullscreen()).catch(() => {})}><Line d={WIDE} size={14} /></button>
          </Controls>
        </div>
      </div>
      <Foot facts={it.facts} />
    </>
  );
}

/* Tables */
const isNumber = (it: string) => /^-?\d+(\.\d+)?$/.test(it);
/** As the file has it. */
const said = (it: string) => it;
function Table({ head, rows, first = 2, lacks = "No row has that.", typed = "", at, path }: { head: string[]; rows: string[][]; first?: number; lacks?: string; typed?: string; at?: Conversation; path?: string }) {
  const [sort, setSort] = useState<{ at: number; d: 1 | -1 } | null>(null);
  const [picked, pick] = useState<[a: number, b: number] | null>(null);
  const [place, setPlace] = useState({ top: 0, bottom: 0, left: 0 });
  const box = useRef<HTMLDivElement>(null);
  const numbers = useMemo(() => head.map((_, n) => rows.slice(0, 50).every((it) => isNumber(it[n]!))), [head, rows]);
  const all = useMemo(() => {
    const words = typed.trim().toLowerCase();
    const own = rows.map((cells, n) => ({ n: n + first, cells })).filter((it) => !words || it.cells.some((one) => one.toLowerCase().includes(words)));
    return sort ? own.sort((a, b) => sort.d * (numbers[sort.at] ? Number(a.cells[sort.at]) - Number(b.cells[sort.at]) : a.cells[sort.at]!.localeCompare(b.cells[sort.at]!))) : own;
  }, [rows, typed, sort, numbers, first]);
  const [from, to] = picked ? [Math.min(...picked), Math.max(...picked)] : [-1, -1];
  useLayoutEffect(() => {
    if (!picked) return;
    const trs = box.current!.querySelectorAll<HTMLElement>("tbody tr");
    if (trs[to]) setPlace({ left: box.current!.scrollLeft, top: trs[from]!.offsetTop, bottom: trs[to]!.offsetTop + trs[to]!.offsetHeight });
  }, [picked, from, to]);
  const chosen = all.slice(from, to + 1);
  return (
    <div ref={box} className="vwb scroll" onScroll={({ currentTarget: { scrollLeft: left } }) => picked && left !== place.left && setPlace({ ...place, left })}>
      <table>
        <thead><tr><th className="n" />{head.map((it, n) => (
          <th key={it} className={numbers[n] ? "num" : ""} aria-sort={sort?.at === n ? (sort.d === 1 ? "ascending" : "descending") : undefined}>
            <button type="button" title={`Sort by ${it}`} onClick={() => { pick(null); setSort(sort?.at !== n ? { at: n, d: 1 } : sort.d === 1 ? { at: n, d: -1 } : null); }}>{it}{sort?.at === n && <Ui of={sort.d === 1 ? "chevron-up" : "chevron-down"} size={12} />}</button>
          </th>
        ))}</tr></thead>
        <tbody>{all.map((it, n) => (
          <tr key={it.n} className={n >= from && n <= to ? "s" : ""}>
            <td className="n" title="Choose this row. With Shift, all up to it" onMouseDown={(event) => { event.preventDefault(); if (at) pick(event.shiftKey && picked ? [picked[0], n] : [n, n]); }} onMouseEnter={(event) => event.buttons & 1 && picked && pick([picked[0], n])}>{it.n}</td>
            {it.cells.map((one, k) => <td key={k} className={numbers[k] ? "num" : ""} title={one.length > 24 ? one : undefined}>{said(one)}</td>)}
          </tr>
        ))}</tbody>
      </table>
      {!all.length && <p className="none" style={{ padding: 20 }}>{lacks}</p>}
      {picked && at && path && chosen.length > 0 && (
        <Beside top={place.top} bottom={place.bottom} left={place.left}>
          <PickedBar
            at={at} of={null} name={chosen.length === 1 ? `Row ${chosen[0]!.n}` : `${chosen.length} rows`} canAttach clear={() => pick(null)}
            attach={(note) => at.attachLines({ excerpt: { path, first: Math.min(...chosen.map((it) => it.n)), last: Math.max(...chosen.map((it) => it.n)), text: [head, ...chosen.map((it) => it.cells)].map((it) => it.join(",")).join("\n"), ...(sort || typed ? { part: true } : {}) }, ...(note ? { note } : {}) })}
          />
        </Beside>
      )}
    </div>
  );
}
const countOf = (rows: string[][], typed: string) => {
  const words = typed.trim().toLowerCase();
  const n = words ? rows.filter((it) => it.some((one) => one.toLowerCase().includes(words))).length : rows.length;
  return words ? `${n.toLocaleString()} of ${rows.length.toLocaleString()} rows` : `${n.toLocaleString()} rows`;
};
const Filter = ({ typed, type }: { typed: string; type: (it: string) => void }) => (
  <label className="vwq well"><Icon of="FILTER" /><input type="text" aria-label="Filter the rows" placeholder="Filter rows" value={typed} onChange={(event) => type(event.target.value)} onKeyDown={(event) => event.key === "Escape" && type("")} /></label>
);
function Sheet({ it, at, path }: { it: View & { is: "table" }; at: Conversation; path: string }) {
  const [typed, type] = useState("");
  return (
    <>
      <div className="paper vw"><Table head={it.head} rows={it.rows} typed={typed} at={at} path={path} /></div>
      <Foot facts={[countOf(it.rows, typed), `${it.head.length} columns`, it.size]}><Filter typed={typed} type={type} /></Foot>
    </>
  );
}
function Database({ it }: { it: View & { is: "database" } }) {
  const [n, choose] = useState(0);
  const [typed, type] = useState("");
  const table = it.tables[n]!;
  return (
    <>
      <div className="paper vw vwdb">
        <div className="vwts" role="tablist" aria-label="Tables">{it.tables.map((one, k) => <button key={one.name} type="button" role="tab" className="tx" aria-selected={k === n} onClick={() => { choose(k); type(""); }}><Ui of="table" size={14} />{one.name}</button>)}</div>
        <Table key={table.name} head={table.head} rows={table.rows} first={1} typed={typed} />
      </div>
      <Foot facts={[countOf(table.rows, typed), "SQLite, read only", it.size]}><Filter typed={typed} type={type} /></Foot>
    </>
  );
}

/* A notebook */
const Ink = ({ code }: { code: string }) => <pre>{colored(code, "python").map((line, n) => <div key={n}>{line.length ? line.map((it, k) => <span key={k} style={inked(it.color)}>{it.text}</span>) : " "}</div>)}</pre>;
const MEDIANS = [["Business", "61", "82"], ["Free", "58", "84"], ["Team", "121", "81"]] as const;
function Notebook({ it }: { it: View & { is: "notebook" } }) {
  return (
    <>
      <div className="paper vw"><div className="vwnb scroll">
        {CELLS.map((cell, n) => "md" in cell ? <div key={n} className="vwmd"><Rich text={cell.md} /></div> : (
          <div key={n} className="vwce">
            <span className="n" title="The order it ran in">{cell.n}</span>
            <div><Ink code={cell.code} />
              {cell.out === "text" && <pre className="o">(240, 7214903)</pre>}
              {cell.out === "table" && <table className="o"><thead><tr><th>plan</th><th>keys</th><th>p95</th></tr></thead><tbody>{MEDIANS.map((row) => <tr key={row[0]}>{row.map((one) => <td key={one}>{one}</td>)}</tr>)}</tbody></table>}
              {cell.out === "chart" && <svg className="o" viewBox="0 0 420 150" role="img" aria-label="Median p95 of each plan"><rect width="420" height="150" fill="#fff" rx="6" /><g fontSize="12" fill="#333"><text x="210" y="20" textAnchor="middle">Median p95 in milliseconds</text>{MEDIANS.map(([name, , ms], k) => <g key={name}><text x="76" y={55 + k * 34} textAnchor="end">{name}</text><rect x="84" y={40 + k * 34} width={Number(ms) * 3.4} height="22" fill="#1f77b4" /><text x={90 + Number(ms) * 3.4} y={55 + k * 34}>{ms}</text></g>)}</g></svg>}
            </div>
          </div>
        ))}
      </div></div>
      <Foot facts={[`${CELLS.length} cells`, "Python 3.13", it.size]} />
    </>
  );
}

const LETTERS = [..."ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789&@#%$€£?!()[]{}*+=<>/"];
function Font({ it }: { it: View & { is: "font" } }) {
  const [text, type] = useState("Each key gets 100 requests a minute");
  return (
    <>
      <div className="paper vw"><div className="vwfo scroll">
        <input type="text" aria-label="Words to see in this font" value={text} onChange={(event) => type(event.target.value)} />
        {[36, 24, 18, 14].map((size) => <p key={size}><span>{size}</span><b style={{ fontSize: size }}>{text || " "}</b></p>)}
        <div>{LETTERS.map((one) => <i key={one}>{one}</i>)}</div>
      </div></div>
      <Foot facts={it.facts} />
    </>
  );
}
function Archive({ it }: { it: View & { is: "archive" } }) {
  const folders = [...new Set(it.files.map(([path]) => path.split("/").slice(0, -1).join("/")))].sort((a, b) => b.localeCompare(a));
  return (
    <>
      <div className="paper vw"><div className="vwz2 scroll">
        {folders.map((folder) => (
          <div key={folder}>
            {folder && <p><Ui of="folder" size={16} color="var(--dim)" /><span>{folder}</span></p>}
            {it.files.filter(([path]) => path.split("/").slice(0, -1).join("/") === folder).map(([path, size]) => <p key={path} style={folder ? { paddingLeft: 38 } : {}}><FileIcon path={path} size={16} /><span>{path.split("/").at(-1)}</span><em>{size}</em></p>)}
          </div>
        ))}
      </div></div>
      <Foot facts={[`${it.files.length} files`, "ZIP", it.size]} />
    </>
  );
}
function Other({ it, name }: { it: View & { is: "other" }; name: string }) {
  return (
    <>
      <div className="paper vw vwo">
        <FileIcon path={name} size={48} /><b>{name}</b><p>{it.kind}, {it.size}</p>
        <span><button type="button" className="ch go lg">Quick Look</button><button type="button" className="ch lt">Show in Finder</button></span>
      </div>
      <Foot facts={["Servo has no view for this kind of file"]} />
    </>
  );
}

export function FileView({ it, path, at }: { it: View; path: string; at: Conversation }) {
  const name = path.split("/").at(-1)!;
  switch (it.is) {
    case "pdf": return <Pdf it={it} at={at} path={path} />;
    case "picture": return <Picture it={it} name={name} />;
    case "audio": return <Sound it={it} name={name} />;
    case "video": return <Film it={it} name={name} at={at} />;
    case "table": return <Sheet it={it} at={at} path={path} />;
    case "notebook": return <Notebook it={it} />;
    case "database": return <Database it={it} />;
    case "font": return <Font it={it} />;
    case "archive": return <Archive it={it} />;
    case "other": return <Other it={it} name={name} />;
  }
}

/* What changed */
type How = "beside" | "slide" | "fade";
export function PictureChange({ before, after }: { before: View & { is: "picture" }; after: View & { is: "picture" } }) {
  const [how, setHow] = useState<How>("beside");
  const [part, setPart] = useState(0.5);
  const zoom = useZoom(after.width, after.height);
  const img = (it: typeof before, name: string, style = {}) => <img src={it.url} alt={name} draggable={false} style={style} />;
  return (
    <>
      <div className={`paper vw vwpc ${how}`}>
        {how === "beside" ? ([["Before", before], ["After", after]] as const).map(([name, it], n) => (
          <div key={name}><p><b>{name}</b><span>{it.width} × {it.height}</span><span>{it.size}</span></p><Stage zoom={zoom} width={it.width} height={it.height} label={name} isMain={!n}>{img(it, name)}</Stage></div>
        )) : (
          <div>
            <p><b>Before</b><span style={{ flex: 1 }} /><b>After</b></p>
            <Stage zoom={zoom} width={after.width} height={after.height} label="Before and after">
              {img(before, "Before")}{img(after, "After", how === "slide" ? { clipPath: `inset(0 0 0 ${part * 100}%)` } : { opacity: part })}
              {how === "slide" && <span className="vwsl" style={{ left: `${part * 100}%` }} role="slider" aria-label="Where before ends" aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(part * 100)} tabIndex={0}
                onKeyDown={(event) => { const d = { ArrowLeft: -0.02, ArrowRight: 0.02 }[event.key]; if (!d) return; event.preventDefault(); event.stopPropagation(); setPart(Math.max(0, Math.min(1, part + d))); }}
                onPointerDown={(event) => { event.stopPropagation(); event.currentTarget.setPointerCapture(event.pointerId); }}
                onPointerMove={(event) => { if (!(event.buttons & 1)) return; const box = event.currentTarget.parentElement!.getBoundingClientRect(); setPart(Math.max(0, Math.min(1, (event.clientX - box.left) / box.width))); }}><i><Ui of="arrow-right-left" size={13} /></i></span>}
            </Stage>
            {how === "fade" && <input type="range" aria-label="How much of after shows" min={0} max={1} step={0.01} value={part} onChange={(event) => setPart(Number(event.target.value))} />}
          </div>
        )}
      </div>
      <div className="vwf">
        <Segments label="How to compare" className="pvw">{([["beside", "Side by side"], ["slide", "Slider"], ["fade", "Fade"]] as const).map(([id, name]) => <button key={id} type="button" className={`sg ${how === id ? "on" : ""}`} aria-pressed={how === id} onClick={() => setHow(id)}>{name}</button>)}</Segments>
        <span style={{ flex: 1 }} /><ZoomButtons {...zoom} />
      </div>
    </>
  );
}
export const TableChange = () => (
  <>
    <div className="paper vw"><div className="vwb vwtc scroll"><table>
      <thead><tr><th className="n" />{HEAD.map((it, n) => <th key={it} className={n > 2 && n < 6 ? "num" : ""}><span>{it}</span></th>)}</tr></thead>
      <tbody>{CHANGED_ROWS.map((it, k) => it.is === "gap" ? <tr key={k} className="gap"><td colSpan={8}>{it.rows} rows are the same</td></tr> : (
        <tr key={k} className={`r-${it.is}`}><td className="n">{it.n}</td>{it.cells.map((one, n) => <td key={n} className={`${n > 2 && n < 6 ? "num" : ""} ${typeof one === "string" ? "" : "c"}`}>{typeof one === "string" ? said(one) : <><del>{said(one[0])}</del> <ins>{said(one[1])}</ins></>}</td>)}</tr>
      ))}</tbody>
    </table></div></div>
    <Foot facts={["2 rows changed", "2 new", "1 removed"]} />
  </>
);
