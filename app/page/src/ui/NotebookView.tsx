import { type ReactNode, useEffect, useMemo, useState } from "react";
import { sized } from "../model/bytes";
import { colored, inked } from "../model/colors";
import type { Spot } from "../model/files";
import { type Notebook, type Output, pictureIn } from "../model/notebook";
import { DOTS_MOST, sizeIn } from "../model/picture-size";
import { drawingOf } from "../model/preview";
import { spelledCode } from "../model/seen";
import { Pictures, Rich } from "./Rich";
import { useSpot } from "./spot";
import { Foot } from "./Zoom";

const Ink = ({ code, language }: { code: string; language: string }) => {
  const lines = useMemo(() => colored(spelledCode(code), language), [code, language]);
  return <pre>{lines.map((line, n) => <div key={n}>{line.length ? line.map((it, k) => <span key={k} style={inked(it.color)}>{it.text}</span>) : " "}</div>)}</pre>;
};

/** A picture of a cell, which a notebook has in itself. */
function Drawn({ make, ground }: { make: () => Blob | null | Promise<Blob | null>; ground: boolean }) {
  const [url, setUrl] = useState<string | null>(null);
  const [isOut, setOut] = useState(false);
  useEffect(() => {
    let own: string | null = null;
    let isOver = false;
    void Promise.resolve(make()).then((blob) => {
      if (isOver) return;
      if (blob) setUrl((own = URL.createObjectURL(blob)));
      else setOut(true);
    });
    return () => {
      isOver = true;
      if (own) URL.revokeObjectURL(own);
    };
  }, []);
  if (isOut) return <p className="o no">This picture can’t be shown.</p>;
  // A chart is made for a white page, and often has no ground of its own.
  return <img className={`o ${ground ? "pg" : ""}`} alt="What the cell drew" src={url ?? undefined} onError={() => setOut(true)} />;
}
const small = async (blob: Blob | null) => {
  if (!blob) return null;
  const size = sizeIn(new Uint8Array(await blob.slice(0, 64 * 1024).arrayBuffer()));
  return size && size.width * size.height > DOTS_MOST ? null : blob;
};

function Said({ it }: { it: Output }): ReactNode {
  switch (it.is) {
    case "text": return <pre className={`o ${it.isError ? "er" : ""}`}>{spelledCode(it.text.replace(/\n$/, ""))}</pre>;
    case "picture": return <Drawn make={() => small(pictureIn(it))} ground />;
    case "drawing": return <Drawn ground make={() => {
      const drawing = drawingOf(it.code, true);
      return drawing && new Blob([drawing.source], { type: "image/svg+xml" });
    }} />;
    case "words": return <div className="o"><Rich text={it.text} /></div>;
    case "left out": return <p className="o no">{it.what} is not shown here.</p>;
  }
}

export function NotebookView({ it, size, spot }: { it: Notebook; size: number; spot: Spot }) {
  const box = useSpot(spot);
  const count = it.cells.length;
  return (
    <>
      <div className="paper vw"><div ref={box} className="vwnb scroll">
        {!count && <p className="none">This notebook is empty.</p>}
        {it.cells.map((cell, n) => (cell.is === "words" ? <Words key={n} cell={cell} /> : (
          <div key={n} className="vwce">
            <span className="n" title={cell.n === null ? undefined : "The order it ran in"}>{cell.n}</span>
            <div>{cell.code && <Ink code={cell.code} language={it.language} />}{cell.out.map((one, k) => <Said key={k} it={one} />)}</div>
          </div>
        )))}
      </div></div>
      <Foot facts={[`${count.toLocaleString()} cell${count === 1 ? "" : "s"}`, it.speaks, sized(size)]} />
    </>
  );
}
function Words({ cell }: { cell: { text: string; pictures: Map<string, string> } }) {
  // Only what the notebook has in itself is shown.
  const pictures = useMemo(() => ({
    isLight: false,
    of: async (link: string) => {
      const [type, data] = cell.pictures.get(link.replace(/^attachment:/, ""))?.split(";") ?? [];
      const blob = type && data ? await small(pictureIn({ type, data })) : null;
      return blob && URL.createObjectURL(blob);
    },
  }), [cell]);
  return <div className="vwmd"><Pictures.Provider value={pictures}><Rich text={cell.text} /></Pictures.Provider></div>;
}
