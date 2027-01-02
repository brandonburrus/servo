import { type ReactNode, useEffect, useMemo, useState } from "react";
import { type Packed, type Row, listed, rowsIn } from "../model/archive";
import { type Bytes, sized, whole } from "../model/bytes";
import { formatOf } from "../model/kinds";
import { spelled } from "../model/seen";
import { SHOW_FILE } from "../model/system";
import { Coming, ComingTree } from "./Coming";
import { FileIcon } from "./FileIcon";
import { Ui } from "./icons";
import { useRead } from "./useBytes";
import { Foot } from "./ZoomBox";

/** What is in an archive, without any of it being unpacked to a place where it could do something. */
export function Archive({ bytes, fails }: { bytes: Bytes; fails: (why: string) => void }) {
  const { it, problem } = useRead(bytes, (isOver) => listed(bytes, isOver));
  useEffect(() => {
    if (problem) fails(`${problem.message}.`);
  }, [problem]);
  if (!it) return <><div className="paper vw"><ComingTree label="Reading what is in it" /></div><Foot facts={[sized(bytes.size)]} /></>;
  const count = it.files.length;
  return <><div className="paper vw"><Packing files={it.files} /></div><Foot facts={[`${it.isCut ? "First " : ""}${count.toLocaleString()} file${count === 1 ? "" : "s"}`, it.format, sized(bytes.size)]} /></>;
}
/** So many rows are drawn at first, and with each press. */
const ROWS = 500;
function Packing({ files }: { files: Packed[] }) {
  const rows = useMemo(() => rowsIn(files), [files]);
  const [count, setCount] = useState(ROWS);
  return (
    <div className="vwz2 scroll">
      {!rows.length && <p>It is empty.</p>}
      {rows.slice(0, count).map((it: Row, n) => (it.is === "folder" ? <p key={n}><Ui of="folder" size={16} color="var(--dim)" /><span title={it.path}>{spelled(it.path)}</span></p>
        : <p key={n} className={it.isInside ? "in" : ""}><FileIcon path={it.name} size={16} /><span title={it.path}>{spelled(it.name)}</span>{it.bytes !== null && <em>{sized(it.bytes)}</em>}</p>))}
      {rows.length > count && <button type="button" className="cbm" onClick={() => setCount(count + ROWS * 4)}><Ui of="chevron-down" size={14} />Show more files</button>}
    </div>
  );
}

const LETTERS = [..."ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789&@#%$€£?!()[]{}*+=<>/"];
let fonts = 0;
/** A font, in words that the owner can change. The browser refuses one that is damaged. */
export function Font({ bytes, path, fails }: { bytes: Bytes; path: string; fails: (why: string) => void }) {
  const { it, problem } = useRead(bytes, async (isOver) => {
    const all = await whole(bytes, isOver);
    if (!all) return null;
    const face = new FontFace(`Viewed ${(fonts += 1)}`, all.buffer);
    await face.load().catch(() => {
      throw new Error("This font is damaged, or of a kind that can’t be shown.");
    });
    return face;
  });
  const [text, type] = useState("The quick brown fox jumps over the lazy dog");
  useEffect(() => {
    if (problem) fails(problem.message);
  }, [problem]);
  useEffect(() => {
    if (!it) return;
    document.fonts.add(it);
    return () => void document.fonts.delete(it);
  }, [it]);
  const facts = [formatOf(path), sized(bytes.size)];
  if (!it) return <><div className="paper vw"><Coming label="Reading the font" className="vwme">{[70, 60, 48, 40].map((w) => <i key={w} style={{ width: `${w}%`, height: w / 3, borderRadius: 8 }} />)}</Coming></div><Foot facts={facts} /></>;
  const fontFamily = `"${it.family.replace(/"/g, "")}"`;
  return (
    <>
      <div className="paper vw"><div className="vwfo scroll">
        <input type="text" className="well" aria-label="Words to see in this font" value={text} onChange={(event) => type(event.target.value)} />
        {[36, 24, 18, 14].map((size) => <p key={size}><span>{size}</span><b style={{ fontFamily, fontSize: size }}>{text || " "}</b></p>)}
        <div style={{ fontFamily }}>{LETTERS.map((one) => <i key={one}>{one}</i>)}</div>
      </div></div>
      <Foot facts={facts} />
    </>
  );
}

/** A file that has no view. `why` says so when it should have had one. */
export function Other({ path, name, size, why, show }: {
  path: string; name: string; size: number | null; why?: string | null;
  /** Shows it in its folder. Nothing where that is on another computer. */
  show: (() => void) | null;
}) {
  const facts: ReactNode[] = [formatOf(path), ...(size === null ? [] : [sized(size)])];
  return (
    <div className="paper vw vwo">
      <FileIcon path={path} size={48} /><b className="cut">{spelled(name)}</b><p>{facts.map((it, n) => <span key={n}>{it}</span>)}</p>
      {why && <p className="why">{why}</p>}
      {show && <button type="button" className="ch go lg" onClick={show}>{SHOW_FILE}</button>}
    </div>
  );
}
