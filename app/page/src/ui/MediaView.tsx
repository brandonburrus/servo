import { type PointerEvent as Press, type KeyboardEvent, type ReactNode, useEffect, useRef, useState } from "react";
import { type Bytes, sized } from "../model/bytes";
import type { Conversation } from "../model/conversation";
import { formatOf, typeOf } from "../model/kinds";
import { LONGEST, peaksOf } from "../model/peaks";
import { Line, Ui, WIDE } from "./icons";
import { Coming } from "./Coming";
import { useUrl } from "./useBytes";
import { Foot } from "./ZoomBox";

const Play = ({ isOn, size = 16 }: { isOn: boolean; size?: number }) => (
  <svg aria-hidden width={size} height={size} viewBox="0 0 16 16" fill="currentColor">
    {isOn ? <path d="M4 2.8h2.6v10.4H4zM9.400 2.800H12v10.400H9.400z" /> : <path d="M4.300 2.700c0-.7.8-1.100 1.400-.8l8 5.200c.5.400.5 1.200 0 1.600l-8 5.300c-.6.400-1.400 0-1.400-.8z" />}
  </svg>
);
const SOUND = "M7.300 3.100 4.500 5.400H2.700a.7.700 0 0 0-.7.700v3.800c0 .4.300.7.700.7h1.800l2.800 2.300c.400.300 1 0 1-.5V3.600c0-.5-.6-.8-1-.5M10.700 6a2.800 2.800 0 0 1 0 4M12.700 4a5.600 5.600 0 0 1 0 8";
const MUTE = "M7.300 3.100 4.500 5.400H2.700a.7.700 0 0 0-.7.700v3.800c0 .4.300.7.700.7h1.800l2.800 2.300c.400.300 1 0 1-.5V3.600c0-.5-.6-.8-1-.5M11 6.200l3.500 3.600M14.500 6.200 11 9.800";
const LOOP = "M11.300 1.300 14 4l-2.700 2.700M2 7.300V6.700A2.700 2.700 0 0 1 4.700 4H14M4.700 14.700 2 12l2.700-2.700M14 8.700v.6A2.700 2.700 0 0 1 11.300 12H2";

/** A time in it, in minutes and seconds. */
const clock = (s: number) => (s >= 3600 ? `${Math.floor(s / 3600)}:${String(Math.floor((s / 60) % 60)).padStart(2, "0")}:${String(Math.floor(s % 60)).padStart(2, "0")}` :  `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`);

const SPEEDS = [1, 1.25, 1.5, 2, 0.5];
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
      onEnded: () => change({ isOn: false }),
      onLoadedMetadata: (event: { currentTarget: HTMLMediaElement }) => change({ length: Number.isFinite(event.currentTarget.duration) ? event.currentTarget.duration : 0 }),
    },
    keys: (event: KeyboardEvent) => {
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

/** It is read whole, so that any place in it can be gone to. */
const Reading = ({ part, size, name }: { part: number; size: number; name: string }) => (
  <>
    <div className="paper vw"><Coming label={`Reading ${name}`} className="vwme"><i style={{ width: "100%", height: 120, borderRadius: 10 }} /><i style={{ width: "40%", height: 12, borderRadius: 6 }} /></Coming></div>
    <Foot facts={[sized(size), ...(size > 8_000_000 && part > 0 ? [`${Math.round(part * 100)}% read`] : [])]} />
  </>
);

/** `fails` is for what this system can't play. */
export function Sound({ bytes, path, name, fails }: { bytes: Bytes; path: string; name: string; fails: (why?: string) => void }) {
  const { url, blob, part: read, problem } = useUrl(bytes, typeOf(path));
  const player = usePlayer<HTMLAudioElement>();
  const { now } = player;
  const [peaks, setPeaks] = useState<number[] | null>(null);
  useEffect(() => {
    if (problem) fails(problem.message);
  }, [problem]);
  useEffect(() => {
    if (!blob || !now.length || now.length > LONGEST) return;
    let isOver = false;
    void peaksOf(blob).then((it) => !isOver && setPeaks(it));
    return () => {
      isOver = true;
    };
  }, [blob, now.length]);
  if (!url) return <Reading part={read} size={bytes.size} name={name} />;
  const part = now.length ? now.at / now.length : 0;
  return (
    <>
      <div className="paper vw vwa" tabIndex={0} role="group" aria-label={name} onKeyDown={player.keys}>
        <audio ref={player.own} src={url} preload="metadata" {...player.hears} onError={() => fails()} />
        <div className={`vwav ${peaks ? "" : "flat"}`} role="slider" aria-label="Place in the sound" aria-valuemin={0} aria-valuemax={Math.round(now.length)} aria-valuenow={Math.round(now.at)} aria-valuetext={clock(now.at)} tabIndex={-1} {...drags((to) => player.seek(to * now.length))}>
          {peaks ? <svg viewBox={`0 0 ${peaks.length * 3} 120`} preserveAspectRatio="none">{peaks.map((peak, n) => { const h = Math.max(2, peak * 114); return <rect key={n} x={n * 3} y={60 - h / 2} width={2} height={h} rx={1} className={n / peaks.length < part ? "on" : ""} />; })}</svg>
            : <b><b style={{ width: `${part * 100}%` }} /></b>}
          <i style={{ left: `${part * 100}%` }} />
        </div>
        <div className="vwc"><Controls it={player}><button type="button" className={`ib sm ${now.isLoop ? "on" : ""}`} aria-label="Repeat" title="Repeat" aria-pressed={now.isLoop} onClick={player.loop}><Line d={LOOP} /></button></Controls></div>
      </div>
      <Foot facts={[formatOf(path), sized(bytes.size), ...(now.length ? [`${Math.round((bytes.size * 8) / now.length / 1000).toLocaleString()} kbps`] : [])]} />
    </>
  );
}

export function Film({ bytes, path, name, at, fails }: { bytes: Bytes; path: string; name: string; at: Conversation | null; fails: (why?: string) => void }) {
  const { url, part, problem } = useUrl(bytes, typeOf(path));
  const player = usePlayer<HTMLVideoElement>();
  const box = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState<[number, number] | null>(null);
  useEffect(() => {
    if (problem) fails(problem.message);
  }, [problem]);
  if (!url) return <Reading part={part} size={bytes.size} name={name} />;
  const { now } = player;
  const frame = () => {
    const film = player.own.current!;
    const canvas = Object.assign(document.createElement("canvas"), { width: film.videoWidth, height: film.videoHeight });
    canvas.getContext("2d")!.drawImage(film, 0, 0);
    canvas.toBlob(async (blob) => blob && at!.attach([{ name: `${name.replace(/\.[^.]*$/, "")}-${clock(film.currentTime).replaceAll(":", "-")}.png`, bytes: new Uint8Array(await blob.arrayBuffer()) }]));
  };
  return (
    <>
      <div ref={box} className="paper vw vwv" tabIndex={0} role="group" aria-label={name} onKeyDown={player.keys}>
        <div className="vwvs" onClick={player.flip}>
          <video
            ref={player.own} src={url} preload="auto" playsInline {...player.hears} onError={() => fails()}
            onLoadedMetadata={(event) => {
              player.hears.onLoadedMetadata(event);
              setSize([event.currentTarget.videoWidth, event.currentTarget.videoHeight]);
            }}
          />
        </div>
        <div className="vwsc" role="slider" aria-label="Place in the video" aria-valuemin={0} aria-valuemax={Math.round(now.length)} aria-valuenow={Math.round(now.at)} aria-valuetext={clock(now.at)} tabIndex={-1} {...drags((to) => player.seek(to * now.length))}><i style={{ width: `${now.length ? (now.at / now.length) * 100 : 0}%` }} /></div>
        <div className="vwc">
          <Controls it={player}>
            <button type="button" className="ib sm" aria-label={now.isMute ? "Sound on" : "Sound off"} title={now.isMute ? "Sound on" : "Sound off"} onClick={player.mute}><Line d={now.isMute ? MUTE : SOUND} /></button>
            {at && <button type="button" className="ib sm" aria-label="Attach this frame to the message" title="Attach this frame to the message" onClick={frame}><Ui of="camera" size={16} /></button>}
            <button type="button" className="ib sm" aria-label="Full screen" title="Full screen" onClick={() => void (document.fullscreenElement ? document.exitFullscreen() : box.current!.requestFullscreen()).catch(() => {})}><Line d={WIDE} size={14} /></button>
          </Controls>
        </div>
      </div>
      <Foot facts={[...(size?.[0] ? [`${size[0]} × ${size[1]}`] : []), formatOf(path), sized(bytes.size)]} />
    </>
  );
}
