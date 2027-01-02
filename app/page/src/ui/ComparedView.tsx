import type * as Servo from "servo-protocol";
import { useEffect, useRef, useState } from "react";
import { type Bytes, held, sized, whole } from "../model/bytes";
import type { Changes } from "../model/changes";
import type { Conversation } from "../model/conversation";
import type { Spot } from "../model/files";
import { type FileKind, kindOfBytes, kindOfText } from "../model/kinds";
import { ComingPicture } from "./Coming";
import { FileView } from "./FileView";
import { Other } from "./OtherViews";
import { PictureChange } from "./PictureView";
import { SheetChange } from "./TableView";
import { useRead } from "./useBytes";

export type Side = "before" | "after";
/** The two ways to see a change of a text that is also something else. The last one says whether it is the lines. */
export const FORMS = [["Formatted", "eye", false], ["Source", "code", true]] as const;
const TOGETHER: ReadonlySet<FileKind> = new Set(["picture", "svg", "table", "other"]);
/** Whether `file` was there before and is now, and only one of the two shows at a time. */
export const hasSides = (file: Servo.ChangedFile, is: FileKind) => file.status !== "added" && file.status !== "deleted" && !TOGETHER.has(is);

interface Both { was: Bytes | null; is: Bytes | null; kind: FileKind; words: [string, string] | null }
const NONE = held(new Uint8Array());

/** A file that changed, as what it is: both states of it at once, or one after the other. */
export function Compared({ changes, file, path, is, side, at, show, toLines }: {
  changes: Changes; file: Servo.ChangedFile; path: string; is: FileKind; side: Side; at: Conversation | null;
  show: (() => void) | null; toLines: (() => void) | null;
}) {
  const state = changes.stateOf(file);
  const { it, problem } = useRead<Both>(state, async (isOver) => {
    const [was, now] = await Promise.all([file.status === "added" ? null : changes.contentOf(file, "before"), file.status === "deleted" ? null : changes.contentOf(file, "after")]);
    const kind = kindOfText(file.path) ?? kindOfBytes(file.path, await (now ?? was ?? NONE).read(0, 512));
    if (kind !== "table" || !was || !now) return { was, is: now, kind, words: null };
    const [one, other] = await Promise.all([whole(was, isOver), whole(now, isOver)]);
    return one && other && { was, is: now, kind, words: [new TextDecoder().decode(one), new TextDecoder().decode(other)] };
  });
  const [failed, setFailed] = useState<{ of: Both; why: string } | null>(null);
  const spot = useRef<Spot>({ top: 0, left: 0, height: 0 });
  useEffect(() => {
    // A change that is too long to tell by value still has its lines.
    if (problem && toLines) toLines();
  }, [problem]);
  const name = file.path.split("/").at(-1)!;
  const size = file.sizes?.[1] ?? file.sizes?.[0] ?? null;
  if (problem) return <Other path={file.path} name={name} size={size} why={problem.message.endsWith(".") ? problem.message : `${problem.message}.`} show={show} />;
  if (!it) return <div className="paper vw"><ComingPicture label="Reading the file" /></div>;
  const { was, is: now, kind, words } = it;
  if (failed?.of === it) return <Other path={file.path} name={name} size={size} why={failed.why} show={show} />;
  if (was && now && (kind === "picture" || kind === "svg")) return <PictureChange before={was} after={now} path={file.path} fails={(why) => setFailed({ of: it, why })} />;
  if (words) return <SheetChange before={words[0]} after={words[1]} path={file.path} instead={<TooMuch press={toLines} />} />;
  if (kind === "other" && was && now) return <Other path={file.path} name={name} size={null} why={was.size === now.size ? `Its content changed, and it still has ${sized(now.size)}.` : `It had ${sized(was.size)} before, and has ${sized(now.size)} now.`} show={show} />;
  const isBefore = !now || (side === "before" && !!was);
  // What is from before is in no folder, and can go with no message.
  return <FileView key={`${kind} ${isBefore}`} is={kind} bytes={(isBefore ? was : now) ?? NONE} path={isBefore ? file.path : path} at={isBefore ? null : at} spot={spot.current} show={isBefore ? null : show} />;
}
const TooMuch = ({ press }: { press: (() => void) | null }) => (
  <div className="paper vw vwo"><p>Too much of it changed to compare it value by value.</p>{press && <button type="button" className="ch go lg" onClick={press}>Show its lines</button>}</div>
);
