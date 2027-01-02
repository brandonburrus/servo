import { useEffect, useMemo, useRef, useState } from "react";
import { type Bytes, sized, whole } from "../model/bytes";
import { formatOf, typeOf } from "../model/kinds";
import { DOTS_MOST, sizeOf } from "../model/picture-size";
import { drawingOf } from "../model/preview";
import { ComingPicture } from "./Coming";
import { Ui } from "./icons";
import { Segments } from "./Segments";
import { useRead } from "./useBytes";
import { Foot, type Ground, Stage, ZoomButtons, useZoom } from "./ZoomBox";

interface Seen { url: string; width: number; height: number; isClear: boolean; size: number | null; format: string }

/** Whether something behind the picture would show. */
function isClear(it: HTMLImageElement): boolean {
  const canvas = Object.assign(document.createElement("canvas"), { width: 48, height: 48 });
  const ink = canvas.getContext("2d", { willReadFrequently: true })!;
  ink.drawImage(it, 0, 0, 48, 48);
  try {
    return ink.getImageData(0, 0, 48, 48).data.some((value, n) => n % 4 === 3 && value < 250);
  } catch {
    return true;
  }
}
const UNSHOWN = "This system can’t show this picture.";

/** The picture once it is there, or why it can't be. An SVG runs nothing and loads nothing as one. */
function usePicture(bytes: Bytes, path: string): { it: Seen | null; problem: string | null } {
  const isDrawn = /\.svg$/i.test(path);
  const { it: source, problem } = useRead(bytes, async (isOver) => {
    if (!isDrawn) {
      const said = await sizeOf(bytes);
      if (!said) throw new Error(UNSHOWN);
      if (said.width * said.height > DOTS_MOST) throw new Error(`This picture has ${said.width.toLocaleString()} × ${said.height.toLocaleString()} dots, which is too large to show here.`);
      const all = await whole(bytes, isOver);
      return all && { blob: new Blob([all], { type: typeOf(path) || "image/png" }), size: null };
    }
    const drawing = drawingOf(new TextDecoder().decode(await bytes.read(0, bytes.size)), true);
    if (!drawing) throw new Error("This drawing can’t be shown.");
    return { blob: new Blob([drawing.source], { type: "image/svg+xml" }), size: drawing.real };
  });
  const [it, set] = useState<Seen | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const shown = useRef<string | null>(null);
  useEffect(() => {
    if (!source) return;
    let isOver = false;
    const url = URL.createObjectURL(source.blob);
    const image = new Image();
    image.onload = () => {
      if (isOver) return;
      const real = source.size ?? { width: image.naturalWidth, height: image.naturalHeight };
      if (!real.width || !real.height) return setFailed(UNSHOWN);
      // The one before stays until this one is ready, so that nothing blinks when a file is written again.
      if (shown.current) URL.revokeObjectURL(shown.current);
      shown.current = url;
      setFailed(null);
      set({ url, ...real, isClear: !/^(?:jpe?g|bmp)$/i.test(path.split(".").at(-1)!) && isClear(image), size: bytes.size, format: formatOf(path) });
    };
    image.onerror = () => !isOver && setFailed(UNSHOWN);
    image.src = url;
    return () => {
      isOver = true;
      if (shown.current !== url) URL.revokeObjectURL(url);
    };
  }, [source]);
  useEffect(() => () => {
    if (shown.current) URL.revokeObjectURL(shown.current);
  }, []);
  return { it, problem: problem?.message ?? failed };
}

export function Picture({ bytes, path, name, fails }: { bytes: Bytes; path: string; name: string; fails: (why: string) => void }) {
  const { it, problem } = usePicture(bytes, path);
  useEffect(() => {
    if (problem) fails(problem);
  }, [problem]);
  return it ? <Shown it={it} name={name} /> : <><div className="paper vw"><ComingPicture label={`Reading ${name}`} /></div><Foot facts={[formatOf(path), sized(bytes.size)]} /></>;
}
/** One that the page has already, such as from a message. */
export function PictureAt({ url, path, name }: { url: string; path: string; name: string }) {
  const [it, set] = useState<Seen | null>(null);
  useEffect(() => {
    const image = new Image();
    image.onload = () => image.naturalWidth && set({ url, width: image.naturalWidth, height: image.naturalHeight, isClear: isClear(image), size: null, format: formatOf(path) });
    image.src = url;
  }, [url]);
  return it ? <Shown it={it} name={name} /> : <div className="paper vw"><ComingPicture label={`Reading ${name}`} /></div>;
}
function Shown({ it, name }: { it: Seen; name: string }) {
  const zoom = useZoom(it.width, it.height);
  const [ground, setGround] = useState<Ground>("checks");
  return (
    <>
      <div className="paper vw"><Stage zoom={zoom} width={it.width} height={it.height} ground={it.isClear ? ground : null} label={name}><img src={it.url} alt={name} draggable={false} /></Stage></div>
      <Foot facts={[`${it.width} × ${it.height}`, it.format, ...(it.size === null ? [] : [sized(it.size)])]}>
        {it.isClear && (
          <span className="vwg" role="group" aria-label="What lies behind it">
            {([["checks", "Checks"], ["light", "Light"], ["dark", "Dark"]] as const).map(([one, says]) => <button key={one} type="button" className={`vwgb ${one}`} aria-label={says} title={`${says} behind it`} aria-pressed={ground === one} onClick={() => setGround(one)} />)}
          </span>
        )}
        <ZoomButtons {...zoom} />
      </Foot>
    </>
  );
}

const HOW = [["beside", "Side by side"], ["slide", "Slider"], ["fade", "Fade"]] as const;
/** Two states of a picture, moved and zoomed as one. */
export function PictureChange({ before, after, path, fails }: { before: Bytes; after: Bytes; path: string; fails: (why: string) => void }) {
  const [was, is] = [usePicture(before, path), usePicture(after, path)];
  const problem = was.problem ?? is.problem;
  useEffect(() => {
    if (problem) fails(problem);
  }, [problem]);
  return was.it && is.it ? <Both before={was.it} after={is.it} /> : <><div className="paper vw"><ComingPicture label="Reading both pictures" /></div><Foot facts={[formatOf(path)]} /></>;
}
function Both({ before, after }: { before: Seen; after: Seen }) {
  const [how, setHow] = useState<(typeof HOW)[number][0]>("beside");
  const [part, setPart] = useState(0.5);
  // Both lie on the same ground, as large as the larger one.
  const [width, height] = [Math.max(before.width, after.width), Math.max(before.height, after.height)];
  const zoom = useZoom(width, height);
  const box = useRef<HTMLSpanElement>(null);
  const ground = before.isClear || after.isClear ? "checks" : null;
  const sizes = useMemo(() => (it: Seen) => ({ width: `${(it.width / width) * 100}%`, height: `${(it.height / height) * 100}%`, left: `${((1 - it.width / width) / 2) * 100}%`, top: `${((1 - it.height / height) / 2) * 100}%` }), [width, height]);
  const image = (it: Seen, name: string, style = {}) => <span className="vwim" style={style}><img src={it.url} alt={name} draggable={false} style={sizes(it)} /></span>;
  const slides = (clientX: number) => {
    const all = box.current!.parentElement!.getBoundingClientRect();
    setPart(Math.max(0, Math.min(1, (clientX - all.left) / all.width)));
  };
  return (
    <>
      <div className={`paper vw vwpc ${how}`}>
        {how === "beside" ? ([["Before", before], ["After", after]] as const).map(([name, it], n) => (
          <div key={name}><p><b>{name}</b><span>{it.width} × {it.height}</span>{it.size !== null && <span>{sized(it.size)}</span>}</p><Stage zoom={zoom} width={width} height={height} ground={ground} label={name} isMain={!n}>{image(it, name)}</Stage></div>
        )) : (
          <div key="both">
            <p><b>Before</b><span style={{ flex: 1 }} /><b>After</b></p>
            <Stage zoom={zoom} width={width} height={height} ground={ground} label="Before and after">
              {image(before, "Before", how === "slide" ? { clipPath: `inset(0 ${(1 - part) * 100}% 0 0)` } : { opacity: 1 - part })}
              {image(after, "After", how === "slide" ? { clipPath: `inset(0 0 0 ${part * 100}%)` } : { opacity: part })}
              {how === "slide" && (
                <span
                  ref={box} className="vwsl" style={{ left: `${part * 100}%` }} role="slider" aria-label="Where before ends" aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(part * 100)} tabIndex={0}
                  onKeyDown={(event) => {
                    const by = { ArrowLeft: -0.02, ArrowRight: 0.02 }[event.key];
                    if (!by) return;
                    event.preventDefault();
                    event.stopPropagation();
                    setPart(Math.max(0, Math.min(1, part + by)));
                  }}
                  onPointerDown={(event) => {
                    event.stopPropagation();
                    event.currentTarget.setPointerCapture(event.pointerId);
                  }}
                  onPointerMove={(event) => event.buttons & 1 && slides(event.clientX)}
                ><i><Ui of="arrow-right-left" size={13} /></i></span>
              )}
            </Stage>
            {how === "fade" && <input type="range" aria-label="How much of after shows" min={0} max={1} step={0.01} value={part} onChange={(event) => setPart(Number(event.target.value))} />}
          </div>
        )}
      </div>
      <div className="vwf">
        <Segments label="How to compare" className="pvw">{HOW.map(([id, name]) => <button key={id} type="button" className={`sg ${how === id ? "on" : ""}`} aria-pressed={how === id} onClick={() => setHow(id)}>{name}</button>)}</Segments>
        <span style={{ flex: 1 }} /><ZoomButtons {...zoom} />
      </div>
    </>
  );
}
