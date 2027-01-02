import { type CSSProperties, type KeyboardEvent, type PointerEvent, useCallback, useState } from "react";
import type * as Servo from "servo-protocol";
import type { Pictures } from "../model/pictures";
import { spelled } from "../model/seen";
import { Large, useUrls } from "./Attached";
import { Line } from "./icons";

const SIDE = "M2 3.5h5v9H2zM9 3.5h5v9H9z";
const SLIDE = "M8 2v12M5.5 5.5 3 8l2.5 2.5M10.5 5.5 13 8l-2.5 2.5";
const LARGER = "M10 2h4v4M14 2 9.5 6.5M6 14H2v-4M2 14l4.5-4.5";
const BOTH_WAYS = "M6 4.5 2.5 8 6 11.5M10 4.5 13.5 8 10 11.5";

/** The space between two that stand side by side, and how high they can be. */
const GAP = 12;
const MOST_HIGH = 360;
/** How high two can be that lie over each other, and how wide they are at least, so that the line can be held. */
const MOST_COMPARED = 520;
const LEAST_COMPARED = 240;

const ratioOf = (it: Servo.UserPicture) => Math.max(it.width, 1) / Math.max(it.height, 1);
const saidOf = (it: Servo.UserPicture) => spelled(it.caption || it.name);

/** The pictures that Servo shows the owner. Their sizes are known, so nothing moves when they come. */
export function ShownPictures({ block, pictures }: { block: Servo.PicturesBlock; pictures: Pictures }) {
  const files = block.pictures;
  const urls = useUrls(files, pictures);
  const canCompare = !!block.compare && files.length === 2;
  const [isSliding, setSliding] = useState(canCompare);
  const [open, setOpen] = useState<number | "both" | null>(null);
  const [at, setAt] = useState(50);
  const close = () => setOpen(null);
  const url = typeof open === "number" ? urls[open] : null;
  const isBoth = canCompare && isSliding;
  return (
    <div className="shw" role="group" aria-label={files.length > 1 ? "Pictures from Servo" : "A picture from Servo"}>
      {isBoth ? <Slider files={files} urls={urls} at={at} setAt={setAt} most={MOST_COMPARED} /> : <Beside files={files} urls={urls} open={setOpen} />}
      {canCompare && (
        <span className="shwb">
          <button type="button" className="ib" aria-label={isSliding ? "Side by side" : "Slide to compare"} title={isSliding ? "Side by side" : "Slide to compare"} onClick={() => setSliding(!isSliding)}><Line d={isSliding ? SIDE : SLIDE} /></button>
          <button type="button" className="ib" aria-label="Larger" title="Larger" onClick={() => setOpen(isSliding ? "both" : 0)}><Line d={LARGER} /></button>
        </span>
      )}
      {open === "both" && (
        <Large name={files.map(saidOf).join(", ")} title="Before and after" close={close}>
          <Slider files={files} urls={urls} at={at} setAt={setAt} isLarge />
        </Large>
      )}
      {typeof open === "number" && url && (
        <Large name={saidOf(files[open]!)} url={url} close={close} {...(files.length > 1 ? { of: { n: open, all: files.length, show: setOpen } } : {})} />
      )}
    </div>
  );
}

function Beside({ files, urls, open }: { files: Servo.UserPicture[]; urls: (string | null)[]; open: (n: number) => void }) {
  const all = files.reduce((sum, it) => sum + ratioOf(it), 0);
  // None is drawn larger than it is.
  const high = Math.min(MOST_HIGH, Math.max(...files.map((it) => it.height)));
  return (
    <div className="shwr" style={{ gap: GAP, maxWidth: all * high + GAP * (files.length - 1) }}>
      {files.map((it, n) => (
        <figure key={n} style={{ flex: `${ratioOf(it)} 1 0` }}>
          <button type="button" aria-label={`Open ${saidOf(it)}`} title={spelled(it.name)} style={{ aspectRatio: `${it.width} / ${it.height}` }} onClick={() => open(n)}>
            {urls[n] && <img src={urls[n]} alt={saidOf(it)} />}
          </button>
          <figcaption>{saidOf(it)}</figcaption>
        </figure>
      ))}
    </div>
  );
}

/** Two pictures over each other, with a line between them that can be moved. */
function Slider({ files, urls, at, setAt, most, isLarge = false }: {
  files: Servo.UserPicture[]; urls: (string | null)[]; at: number; setAt: (at: number) => void; most?: number; isLarge?: boolean;
}) {
  const [before, after] = files as [Servo.UserPicture, Servo.UserPicture];
  const ratio = ratioOf(before);
  const move = (to: number) => setAt(Math.min(100, Math.max(0, to)));
  const follow = (it: PointerEvent<HTMLElement>) => {
    const box = it.currentTarget.getBoundingClientRect();
    move(((it.clientX - box.left) / box.width) * 100);
  };
  const press = (it: KeyboardEvent) => {
    const to = { ArrowLeft: at - 5, ArrowRight: at + 5, Home: 0, End: 100 }[it.key];
    if (to === undefined || it.metaKey || it.ctrlKey || it.altKey) return;
    it.preventDefault();
    it.stopPropagation();
    move(to);
  };
  const focused = useCallback((it: HTMLElement | null) => it?.focus(), []);
  const wide = most ? Math.max(LEAST_COMPARED, Math.min(most, Math.max(before.height, after.height)) * ratio) : undefined;
  return (
    <div className="shwc" style={{ maxWidth: wide ?? `calc(80vh * ${ratio})` }}>
      <div
        className="shws" role="slider" tabIndex={0} aria-label="How much of the picture before shows" aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(at)}
        ref={isLarge ? focused : undefined} style={{ aspectRatio: `${before.width} / ${before.height}`, "--at": `${at}%` } as CSSProperties}
        onPointerDown={(it) => {
          if (it.button !== 0) return;
          it.currentTarget.setPointerCapture(it.pointerId);
          follow(it);
        }}
        onPointerMove={(it) => it.currentTarget.hasPointerCapture(it.pointerId) && follow(it)}
        onDoubleClick={() => move(50)} onKeyDown={press}
      >
        {urls[0] && <img src={urls[0]} alt={saidOf(before)} draggable={false} />}
        {urls[1] && <img src={urls[1]} alt={saidOf(after)} draggable={false} />}
        <span className="shwl"><i><Line d={BOTH_WAYS} size={18} /></i></span>
      </div>
      <div className="shwt"><span>{saidOf(before)}</span><span>{saidOf(after)}</span></div>
    </div>
  );
}
