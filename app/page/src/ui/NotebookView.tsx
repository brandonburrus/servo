import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import { held, sized } from "../model/bytes";
import { colored, inked } from "../model/colors";
import type { Spot } from "../model/files";
import { type Notebook, type Output, pictureIn } from "../model/notebook";
import { DOTS_MOST, sizeOf } from "../model/picture-size";
import { drawingOf } from "../model/preview";
import { spelledCode } from "../model/seen";
import { Pictures, Rich } from "./Rich";
import { useSpot } from "./spot";
import { Ui } from "./icons";
import { Foot } from "./ZoomBox";

const Ink = ({ code, language }: { code: string; language: string }) => {
  const lines = useMemo(() => colored(spelledCode(code), language), [code, language]);
  return <pre>{lines.map((line, n) => <div key={n}>{line.length ? line.map((it, k) => <span key={k} style={inked(it.color)}>{it.text}</span>) : " "}</div>)}</pre>;
};

/** A picture of a cell, which a notebook has in itself. */
function Drawn({ of, make, ground }: { of: string; make: () => Blob | null | Promise<Blob | null>; ground: boolean }) {
  const [url, setUrl] = useState<string | null>(null);
  const [isOut, setOut] = useState(false);
  useEffect(() => {
    setOut(false);
    let own: string | null = null;
    let isOver = false;
    void Promise.resolve(make()).then((blob) => {
      if (isOver) return;
      if (blob) setUrl((own = URL.createObjectURL(blob)));
      else setOut(true);
    });
    return () => {
      isOver = true;
      // It stays until the next one is there.
      const last = own;
      if (last) setTimeout(() => URL.revokeObjectURL(last), 1000);
    };
  }, [of]);
  if (isOut) return <p className="o no">This picture can’t be shown.</p>;
  // A chart is made for a white page, and often has no ground of its own.
  return <img className={`o ${ground ? "pg" : ""}`} alt="What the cell drew" src={url ?? undefined} onError={() => setOut(true)} />;
}
const small = async (blob: Blob | null) => {
  if (!blob) return null;
  const size = await sizeOf(held(new Uint8Array(await blob.arrayBuffer())));
  return size && size.width * size.height <= DOTS_MOST ? blob : null;
};

function Said({ it }: { it: Output }): ReactNode {
  switch (it.is) {
    case "text": return <pre className={`o ${it.isError ? "er" : ""}`}>{spelledCode(it.text.replace(/\n$/, ""))}</pre>;
    case "picture": return <Drawn of={it.data} make={() => small(pictureIn(it))} ground />;
    case "drawing": return <Drawn of={it.code} ground make={() => {
      const drawing = drawingOf(it.code, true);
      return drawing && new Blob([drawing.source], { type: "image/svg+xml" });
    }} />;
    case "words": return <div className="o"><Rich text={it.text} /></div>;
    case "left out": return <p className="o no">{it.what} is not shown here.</p>;
  }
}

/** So many cells are drawn at first, and with each press. */
const CELLS = 200;
export function NotebookView({ it, size, spot, scrolled }: {
  it: Notebook; size: number;
  /** A box for the cells that knows how to find a text in them. Without it they have one of their own. */
  scrolled?: (children: ReactNode) => ReactNode; spot?: Spot;
}) {
  const count = it.cells.length;
  const [most, setMost] = useState(CELLS);
  return (
    <>
      {(scrolled ?? ((children) => <Own spot={spot!}>{children}</Own>))(<div className="vwnb">
        {!count && <p className="none">This notebook is empty.</p>}
        {it.cells.slice(0, most).map((cell, n) => (cell.is === "words" ? <Words key={n} cell={cell} /> : (
          <div key={n} className="vwce">
            <span className="n" title={cell.n === null ? undefined : "The order it ran in"}>{cell.n}</span>
            <div>{cell.code && <Ink code={cell.code} language={it.language} />}{cell.out.map((one, k) => <Said key={k} it={one} />)}</div>
          </div>
        )))}
        {count > most && <button type="button" className="cbm" onClick={() => setMost(most + CELLS)}><Ui of="chevron-down" size={14} />Show more cells</button>}
      </div>)}
      <Foot facts={[`${count.toLocaleString()} cell${count === 1 ? "" : "s"}`, it.speaks, sized(size)]} />
    </>
  );
}
function Own({ spot, children }: { spot: Spot; children: ReactNode }) {
  const box = useSpot(spot);
  return <div className="paper vw"><div ref={box} className="scroll" style={{ position: "absolute", inset: 0, overflow: "auto", padding: "18px 14px 64px", boxSizing: "border-box" }}>{children}</div></div>;
}
function Words({ cell }: { cell: { text: string; pictures: Map<string, string> } }) {
  // Only what the notebook has in itself is shown.
  const made = useRef(new Set<string>());
  useEffect(() => () => {
    for (const url of made.current) setTimeout(() => URL.revokeObjectURL(url), 1000);
    made.current.clear();
  }, [cell]);
  const pictures = useMemo(() => ({
    isLight: false,
    of: async (link: string) => {
      const [type, data] = cell.pictures.get(link.replace(/^attachment:/, ""))?.split(";") ?? [];
      const blob = type && data ? await small(pictureIn({ type, data })) : null;
      if (!blob) return null;
      const url = URL.createObjectURL(blob);
      made.current.add(url);
      return url;
    },
  }), [cell]);
  return <div className="vwmd"><Pictures.Provider value={pictures}><Rich text={cell.text} /></Pictures.Provider></div>;
}
