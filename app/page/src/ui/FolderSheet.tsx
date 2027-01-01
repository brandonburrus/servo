import { useEffect, useRef, useState } from "react";
import type { Folders } from "../model/folders";
import type { Looks } from "../model/look";
import { rootOf } from "../model/look";
import { useStore } from "../model/store";
import { useLight } from "./light";
import { ComingRows } from "./Coming";
import { Dialog } from "./Dialog";
import { Icon, Ui } from "./icons";

/** Choose a folder of the computer that Servo runs on. It is over whatever the page shows. */
export function FolderLayer({ folders, looks }: { folders: Folders; looks: Looks }) {
  useStore(folders);
  const root = rootOf(useStore(looks).now, useLight());
  if (!folders.act) return null;
  return <div className={`${root.className} layer`} style={root.style as React.CSSProperties}><FolderSheet folders={folders} act={folders.act} /></div>;
}

function FolderSheet({ folders, act }: { folders: Folders; act: "Open" | "Save" }) {
  const { path, list, trail, problem, isReading } = folders;
  const [typed, setTyped] = useState(path);
  const rows = useRef<HTMLDivElement>(null);
  useEffect(() => {
    setTyped(path);
    rows.current?.scrollTo(0, 0);
  }, [path]);
  const isMoved = typed.trim() !== path;
  const name = trail.at(-1)?.name;
  return (
    <Dialog title={act === "Save" ? "Choose where to save" : "Choose a folder"} width={560} close={() => folders.close()}>
      <nav className="trail" aria-label="Folders above">
        {trail.map((it, at) => (
          <span key={it.path} style={{ display: "flex", alignItems: "center" }}>
            {at > 0 && trail[at - 1]!.name !== "/" && <span aria-hidden style={{ color: "var(--dim)" }}>/</span>}
            <button type="button" className={`tx t13 ${it.path === path ? "tink" : ""}`} onClick={() => void folders.go(it.path)}>{it.name}</button>
          </span>
        ))}
      </nav>
      <div className="fds scroll" ref={rows} aria-busy={isReading}>
        {list.map((it) => (
          <button key={it.path} type="button" onClick={() => void folders.go(it.path)}>
            <Ui of="folder" size={16} color="var(--dim)" />
            <span className="cut" style={{ flex: 1, textAlign: "left" }}>{it.path.slice(it.path.lastIndexOf("/") + 1)}</span>
            {it.repository && <span className="flr"><Ui of="git-branch" size={13} />git</span>}
            <span style={{ color: "var(--dim)", display: "flex" }}><Icon of="CHEV" /></span>
          </button>
        ))}
        {!list.length && isReading && <ComingRows label="Reading the folder" as="skf" icon={16} rows={[96, 130, 74, 110, 88]} />}
        {!list.length && !isReading && <p>No folders in here.</p>}
        {folders.hasMore && <p>There are more. Type the path of one that is missing.</p>}
      </div>
      {problem && <p className="serr" role="alert">{[problem.message, problem.hint].filter(Boolean).join(". ")}</p>}
      <form className="sbtns" onSubmit={(event) => { event.preventDefault(); if (isMoved) void folders.go(typed); else folders.choose(); }}>
        <input
          type="text" className="well" data-first="" aria-label="Path" value={typed} spellCheck={false} autoComplete="off"
          style={{ flex: 1, minWidth: 0, height: 28, boxSizing: "border-box", borderRadius: 9, fontSize: 13 }} onChange={(event) => setTyped(event.target.value)}
        />
        <button type="button" className="ch lt" onClick={() => folders.close()}>Cancel</button>
        <button type="submit" className="ch go" disabled={isReading || !path}><span className="cut" style={{ maxWidth: 160 }}>{isMoved ? "Go to it" : act === "Save" ? "Save here" : `Open ${name}`}</span></button>
      </form>
    </Dialog>
  );
}
