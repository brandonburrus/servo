import type * as Servo from "servo-protocol";
import { useState } from "react";
import type { Conversation } from "../model/conversation";
import { Icon } from "./icons";

/** What can be done with lines that the owner picked, in the changes or in a file. */
export function PickedBar({ at, of, canAttach, isBelow = false, clear }: {
  at: Conversation; of: { excerpt: Servo.Excerpt; name: string } | null; canAttach: boolean;
  /** At the lower edge of what it is in, and otherwise under the last line. */
  isBelow?: boolean; clear: () => void;
}) {
  const [note, setNote] = useState<string | null>(null);
  const attach = (words?: string) => {
    if (!of || !canAttach) return;
    at.attachLines({ excerpt: of.excerpt, ...(words ? { note: words } : {}) });
    clear();
  };
  return (
    <div className="glass selbar in" style={{ ...(isBelow ? { bottom: 10 } : { top: 5 }), maxWidth: "calc(100% - 16px)", boxSizing: "border-box" }}>
      <span className="stx">{of?.name}</span>
      {canAttach && note === null && (
        <>
          <button type="button" className="ch go" onClick={() => attach()} style={{ display: "flex", alignItems: "center", gap: 6 }}><Icon of="CLIP" />Attach as context</button>
          <button type="button" className="tx tink" aria-label="Comment" title="Comment" onClick={() => setNote("")}><Icon of="NOTE" /><span className="stl">Comment</span></button>
        </>
      )}
      {note !== null && (
        <>
          <input
            type="text" aria-label="Comment" placeholder="What should change here?" value={note} autoFocus style={{ flex: "0 1 210px", minWidth: 0, paddingLeft: 10, fontSize: 13 }}
            onChange={(event) => setNote(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && note.trim() && !event.nativeEvent.isComposing) attach(note.trim());
              if (event.key === "Escape") setNote(null);
            }}
          />
          <button type="button" className="ch go" disabled={!note.trim()} onClick={() => attach(note.trim())}>Add</button>
        </>
      )}
      <button type="button" className="ib sm" data-clear aria-label="Clear the selection" title="Clear the selection" onClick={clear}><Icon of="X" /></button>
    </div>
  );
}
