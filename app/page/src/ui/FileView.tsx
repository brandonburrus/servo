import { type ReactNode, Suspense, lazy, useCallback, useEffect, useMemo, useState } from "react";
import { type Kind, kindOf } from "../model/blocks";
import { type Bytes, held, whole } from "../model/bytes";
import type { Conversation } from "../model/conversation";
import type { Desk } from "../model/desk";
import type { Spot } from "../model/files";
import { type FileKind, codeOf, isDrawn, kindOfText, showsAs } from "../model/kinds";
import { type Notebook, isMarimo, marimoOf, notebookOf } from "../model/notebook";
import { Special } from "./Blocks";
import { Entire } from "./Box";
import { ComingPicture, ComingText } from "./Coming";
import { Film, Sound } from "./MediaView";
import { NotebookView } from "./NotebookView";
import { Archive, Font, Other } from "./OtherViews";
import { Picture } from "./PictureView";
import { PullsNear } from "./PullLinks";
import { Code } from "./Rich";
import { DatabaseView, SheetView } from "./TableView";
import { isSecret } from "../model/secrets";
import { useRead } from "./useBytes";

const PdfView = lazy(() => import("./PdfView"));

/** The most of a file that is read whole for its view. Of a PDF, a database, and an archive only parts are read. */
const MOST: Partial<Record<FileKind, number>> = {
  audio: 256 * 1024 * 1024, video: 512 * 1024 * 1024, picture: 64 * 1024 * 1024, font: 64 * 1024 * 1024, table: 32 * 1024 * 1024, notebook: 32 * 1024 * 1024, svg: 4 * 1024 * 1024,
};
/** What is larger is not opened as a text either. */
const TEXT_MOST = 4 * 1024 * 1024;

/** A file that shows as what it is. `at` is there where a part of it can go with a message. */
export function FileView({ is, bytes, path, at, spot, show = null, hasLog = false }: {
  is: FileKind; bytes: Bytes; path: string; at: Conversation | null; spot: Spot;
  show?: (() => void) | null; hasLog?: boolean;
}) {
  const name = path.split("/").at(-1)!;
  const [failed, setFailed] = useState<{ of: Bytes; why: string } | null>(null);
  const fails = useCallback((why?: string) => setFailed({ of: bytes, why: why ?? "This system can’t play this file." }), [bytes]);
  const isLarge = bytes.size > (MOST[is] ?? Infinity);
  const other = (why: string | null) => <Other path={path} name={name} size={bytes.size} why={why} show={show} />;
  if (isLarge) return other("This file is too large to show here.");
  if (failed?.of === bytes) return other(failed.why);
  const own = { bytes, path, name, at, fails };
  switch (is) {
    case "pdf": return <Suspense fallback={<div className="paper vw"><ComingPicture label="Reading the PDF" /></div>}><PdfView {...own} /></Suspense>;
    case "picture": case "svg": return <Picture {...own} />;
    case "audio": return <Sound {...own} />;
    case "video": return <Film {...own} />;
    case "font": return <Font {...own} />;
    case "archive": return <Archive {...own} />;
    case "database": return <DatabaseView bytes={bytes} hasLog={hasLog} fails={fails} />;
    case "table": case "notebook": return <AsText {...own} is={is} spot={spot} />;
    case "code": case "other": return other(bytes.size > TEXT_MOST ? "This file is too large to show here, or no text." : null);
  }
}

/** One that is too large for the editor, or that is from before a change. */
function AsText({ is, bytes, path, at, spot, fails }: { is: "table" | "notebook"; bytes: Bytes; path: string; at: Conversation | null; spot: Spot; fails: (why: string) => void }) {
  const { it: text, problem } = useRead(bytes, async (isOver) => {
    const all = await whole(bytes, isOver);
    return all && new TextDecoder().decode(all);
  });
  const notebook = useMemo(() => (is === "notebook" && text !== null ? notebookOf(text) : null), [is, text]);
  const why = problem?.message ?? (text !== null && is === "notebook" && !notebook ? "This notebook is damaged." : null);
  useEffect(() => {
    if (why) fails(why);
  }, [why]);
  if (text === null || why) return <div className="paper vw"><ComingText isCode label="Reading the file" /></div>;
  return notebook ? <NotebookView it={notebook} size={bytes.size} spot={spot} /> : <SheetView text={text} size={bytes.size} path={path} spot={spot} at={at} />;
}

/** What a text shows as, when that is more than its lines. */
export type Formed = { is: "table" } | { is: "svg" } | { is: "notebook"; notebook: Notebook } | { is: "code"; kind: Kind | null; language: string };
export function formOf(path: string, text: string): Formed | null {
  if (!text.trim()) return null;
  const is = kindOfText(path);
  if (is === "table" || is === "svg") return { is };
  if (is === "notebook") {
    const notebook = notebookOf(text);
    return notebook && { is, notebook };
  }
  if (isMarimo(path, text)) return { is: "notebook", notebook: marimoOf(text) };
  const language = codeOf(path) ?? "";
  // A file whose name says nothing can have a key in it.
  if (!language) return isSecret(text, "") ? { is: "code", kind: "secret", language } : null;
  if (isDrawn(language)) return { is: "code", kind: null, language };
  const kind = kindOf(text, language);
  return showsAs(kind) ? { is: "code", kind, language } : null;
}

/** A text as what it says. `scrolled` puts what has no box of its own into one. */
export function TextView({ form, text, path, at, desk, spot, scrolled }: { form: Formed; text: string; path: string; at: Conversation; desk: Desk; spot: Spot; scrolled: (children: ReactNode) => ReactNode }) {
  const isDrawing = form.is === "svg";
  const bytes = useMemo(() => (isDrawing ? held(new TextEncoder().encode(text)) : null), [isDrawing, text]);
  const near = useMemo(() => ({ at, desk }), [at, desk]);
  const size = useMemo(() => new Blob([text]).size, [text]);
  switch (form.is) {
    case "table": return <SheetView text={text} size={size} path={path} spot={spot} at={at} />;
    case "svg": return <FileView is="svg" bytes={bytes!} path={path} at={at} spot={spot} />;
    case "notebook": return <NotebookView it={form.notebook} size={size} scrolled={scrolled} />;
    case "code": return scrolled(
      <PullsNear.Provider value={near}><Entire.Provider value>
        {form.kind ? <Special kind={form.kind} code={text.replace(/\n$/, "")} language={form.language} title={null} isNamed /> : <Code code={text.replace(/\n$/, "")} language={form.language} />}
      </Entire.Provider></PullsNear.Provider>,
    );
  }
}
