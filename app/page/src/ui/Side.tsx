import { useEffect, useRef } from "react";
import type { Conversation } from "../model/conversation";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { Icon } from "./icons";
import { useCopy } from "./Parts";
import { Rich } from "./Rich";
import { Told } from "./Told";

/**
 * A question beside the conversation, in a column of its own at the right. Without room for one it covers the side panel, or when it
 * `isAlone` the conversation. A page of the browser lies over the app and follows a moment later, so the question `isLate` beside one. When it `isFirst`, the window's buttons are over it.
 */
export function SidePane({ at, width, isAlone, isFirst, isLate }: { at: Conversation; width: string; isAlone: boolean; isFirst: boolean; isLate: boolean }) {
  const slash = useStore(at.slash);
  const { side, isSideOpen: isOpen, sideDraft: draft, sideCalls } = slash;
  const field = useRef<HTMLInputElement>(null);
  const calls = useRef(sideCalls);
  useEffect(() => {
    if (calls.current !== sideCalls) field.current?.focus({ preventScroll: true });
    calls.current = sideCalls;
  }, [sideCalls]);
  const [isCopied, copy] = useCopy(() => side?.text ?? "");
  const hide = () => {
    slash.hideSide();
    document.querySelector<HTMLElement>(".mdin")?.focus({ preventScroll: true });
  };
  return (
    <aside className={`pane aside ${isOpen ? "on" : ""} ${isAlone ? "alone" : ""} ${isLate ? "late" : ""}`} aria-label="Side question" inert={!isOpen} style={{ width, borderRadius: "var(--corner)" }}>
      <div className="strip" data-tauri-drag-region style={{ display: "flex", alignItems: "center", gap: 8, height: "calc(var(--strip) - 16px)", flex: "none", marginBottom: 5, padding: `0 10px 0 ${isFirst ? "var(--clear)" : "18px"}` }}>
        <h2 className="ph" style={{ flex: 1 }}>Side question</h2>
        <button type="button" className="ib sm" aria-label="Hide" title="Hide" data-hide onClick={hide}><Icon of="X" /></button>
      </div>
      <div className="scroll" aria-live="polite" style={{ flex: 1, minHeight: 0, overflow: "auto", padding: "4px 18px 18px", display: "flex", flexDirection: "column", gap: 14 }}>
        {side ? <p style={{ margin: 0, fontSize: 15, lineHeight: "22px", fontWeight: 600, textWrap: "pretty", overflowWrap: "anywhere" }}>{spelled(side.question)}</p>
        : <p style={{ margin: 0, lineHeight: "20px", color: "var(--dim)" }}>Ask about the conversation without adding to it. Servo keeps working while you read.</p>}
        {side && (
          side.problem ? <Told isError text={side.problem.message} hint={side.problem.hint} />
          : side.text === null ? <span style={{ display: "flex", alignItems: "center", gap: 9, color: "var(--dim)" }}><Icon of="SPIN" />Thinking</span>
          : <Rich text={side.text} />
        )}
        {side?.text != null && (
          <div style={{ display: "flex", gap: 8 }}>
            <button type="button" className="ch sml" onClick={() => {
              at.write([at.draft, side.text!].filter(Boolean).join("\n\n"));
              hide();
            }}>Put in message</button>
            <button type="button" className="ch sml" onClick={copy}>{isCopied ? "Copied" : "Copy"}</button>
          </div>
        )}
      </div>
      <form style={{ padding: "0 12px 12px" }} onSubmit={(event) => {
        event.preventDefault();
        slash.askSide();
      }}>
        <div className="well" style={{ display: "flex", alignItems: "center", gap: 6, borderRadius: 20, padding: "3px 3px 3px 14px" }}>
          <input
            ref={field} type="text" aria-label="Side question" placeholder={side ? "Ask something else" : "Ask a side question"} value={draft}
            onChange={(event) => slash.writeSide(event.target.value)} style={{ fontSize: 14 }}
          />
          <button type="submit" className={`send ${draft.trim() ? "" : "quiet"}`} aria-label="Ask" style={{ transform: "scale(.88)" }}><span className="i1"><Icon of="UP" /></span></button>
        </div>
      </form>
    </aside>
  );
}
