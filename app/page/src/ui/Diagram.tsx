import { type ReactNode, createElement, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type { Diagrams } from "../model/diagram";
import type { Drawing, Shape } from "../model/drawing";
import { Dialog } from "./Dialog";
import { Icon, Line, Ui } from "./icons";
import { useCopy, useSought } from "./Parts";

const GROW = "M9.5 2.500H13.500V6.500M13.500 2.500 9 7M6.500 13.500H2.500V9.500M2.500 13.500 7 9";

const watchLook = (heard: () => void) => {
  const it = document.querySelector(".sv");
  const watch = new MutationObserver(heard);
  if (it) watch.observe(it, { attributes: true, attributeFilter: ["class"] });
  return () => watch.disconnect();
};
const useIsLight = () => useSyncExternalStore(watchLook, () => !!document.querySelector(".sv.light"));

/** How small a picture is drawn so that it fits beside the text. What is still wider scrolls. */
const SMALLEST = 0.8;

const camel = (name: string) => name.replace(/-(\w)/g, (_, it: string) => it.toUpperCase());

/** The picture as the page's own elements. Its names begin with `id`, since a picture can be on the page twice. */
function Picture({ it, id, label, scale = 1 }: { it: Drawing; id: string; label: string; scale?: number }) {
  const own = (value: string) => value.replace(/(url\(\s*["']?#)/g, `$1${id}`);
  const draw = (shape: Shape | string, at: number): ReactNode => {
    if (typeof shape === "string") return shape;
    const { class: className, id: name, ...rest } = shape.attributes;
    return createElement(
      shape.name,
      {
        key: at, className, ...(name ? { id: id + name } : {}),
        ...Object.fromEntries(Object.entries(rest).map(([key, value]) => [camel(key), own(value)])),
        style: Object.fromEntries(Object.entries(shape.style).map(([key, value]) => [key.startsWith("--") ? key : camel(key), own(value)])),
        ...(shape === it.root ? { width: it.width * scale, height: it.height * scale, role: "img", "aria-label": label } : {}),
      },
      ...shape.inside.map(draw),
    );
  };
  return draw(it.root, 0);
}

/** The picture as large as the window lets it be. What would get too small to read scrolls. */
function Whole({ it, id, close }: { it: Drawing; id: string; close: () => void }) {
  const place = useRef<HTMLDivElement>(null);
  const [scale, setScale] = useState(1);
  useLayoutEffect(() => {
    const own = place.current!;
    const measure = () => {
      const { paddingLeft, paddingTop } = getComputedStyle(own);
      const fits = Math.min((own.offsetWidth - 2 * parseFloat(paddingLeft)) / it.width, (own.offsetHeight - 2 * parseFloat(paddingTop)) / it.height);
      setScale(Math.max(0.75, Math.min(2, fits)));
    };
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(own);
    return () => watch.disconnect();
  }, [it]);
  return (
    <Dialog title="Diagram" className="diabig" width={1400} close={close}>
      <div className="scroll diaw" ref={place} data-first tabIndex={0} role="group" aria-label="The whole diagram"><div className="dia"><Picture it={it} id={id} label="Diagram" scale={scale} /></div></div>
    </Dialog>
  );
}

/** A fence with a diagram in it: its picture, or its text while there is none and when the owner asks for it. The picture has no box and no name. */
export function Diagram({ code, by, title, isOpen, children }: { code: string; by: Diagrams; title: ReactNode; isOpen: boolean; children: ReactNode }) {
  const isLight = useIsLight();
  const id = useId().replace(/\W/g, "");
  const [, came] = useState(0);
  const [isSource, setSource] = useState(false);
  const [isSought, setSought] = useState(false);
  const [isWhole, setWhole] = useState(false);
  const [room, setRoom] = useState(Infinity);
  const [isDone, copy] = useCopy(() => code);
  const own = useRef<HTMLFieldSetElement>(null);
  const place = useRef<HTMLDivElement>(null);
  const last = useRef<{ code: string; it: Drawing } | null>(null);

  const now = isOpen ? null : by.drawn(code, isLight);
  useEffect(() => {
    if (isOpen || now !== undefined) return;
    let isOver = false;
    void by.draw(code, isLight).then(() => !isOver && came((n) => n + 1));
    return () => {
      isOver = true;
    };
  }, [code, by, isLight, isOpen]);
  if (now) last.current = { code, it: now };
  // In the other look it stays as it is until the new one is drawn.
  const drawing = now ?? (now === undefined && last.current?.code === code ? last.current.it : null);
  const fits = drawing ? room / drawing.width : 1;
  const scale = Math.max(SMALLEST, Math.min(1, fits));
  const picture = useMemo(() => drawing && <Picture it={drawing} id={id} label="Diagram" scale={scale} />, [drawing, id, scale]);
  const shows = !!picture && !isSource && !isSought;
  const isWaiting = now === undefined && !drawing;
  const isAlone = shows || (isWaiting && !isOpen && !isSought);

  // A search goes to a word of the text, which is shown for as long as it is there.
  useSought(own, setSought);
  useLayoutEffect(() => {
    const it = place.current;
    if (!it || !drawing) return;
    const measure = () => {
      const { paddingLeft, paddingRight } = getComputedStyle(it);
      setRoom(it.clientWidth - parseFloat(paddingLeft) - parseFloat(paddingRight));
    };
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(it);
    return () => watch.disconnect();
  }, [drawing, shows]);

  return (
    <fieldset className={`cb ${isAlone ? "bare" : picture || isOpen ? "" : "nop"}`} ref={own} data-seek data-dia={shows ? "drawn" : "text"}>
      {!isAlone && <legend>{title}</legend>}
      <div className="cbh">
        {shows && <button type="button" className="ib sm" aria-label="Show source" title="Show source" onClick={() => setSource(true)}><Ui of="code" size={16} /></button>}
        {picture && !shows && <button type="button" className="tx" aria-pressed onClick={() => (setSource(false), setSought(false))}>Show diagram</button>}
        {shows && fits < 1 && <button type="button" className="ib sm" aria-label="Show the whole diagram" title="Show the whole diagram" onClick={() => setWhole(true)}><Line d={GROW} size={14} /></button>}
        <button type="button" className="ib sm" aria-label="Copy the diagram" title="Copy the diagram" onClick={copy}><Icon of={isDone ? "CHECK" : "COPY"} /></button>
      </div>
      {/* A search counts the words of the text also while the picture is shown. */}
      <pre hidden={shows} style={isWaiting ? { visibility: "hidden" } : {}}>{children}</pre>
      {shows && <div className="scroll diap" ref={place}><div className="dia">{picture}</div></div>}
      {isWhole && drawing && <Whole it={drawing} id={`${id}w`} close={() => setWhole(false)} />}
    </fieldset>
  );
}
