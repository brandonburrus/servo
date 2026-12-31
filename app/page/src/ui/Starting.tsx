import { useEffect, useState } from "react";
import type { Desk } from "../model/desk";
import { Bar, Coming } from "./Coming";
import { Lights } from "./Lights";
import { Loading } from "./Loading";
import { ComingTalk } from "./Session";

/** How long the shape of the window stands for what is read, in milliseconds. After that it is a wait, which has the logo. */
const WAITS = 700;

/** The window until its sessions are read. It is on the screen from the first picture on. */
export function Starting({ desk, hasSide }: { desk: Desk; hasSide: boolean }) {
  const [isLate, setLate] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setLate(true), WAITS);
    return () => clearTimeout(timer);
  }, []);
  if (isLate) return <Loading />;
  // Nobody knows yet whether it is the first start, which has no sessions beside it.
  const isKnown = desk.isRead && (desk.own.roots.length > 0 || !!desk.own.chats);
  return (
    <div style={{ position: "absolute", inset: 0, overflow: "hidden", display: "flex" }}>
      {hasSide && isKnown && (
        <div className="slot side" style={{ flex: "none", position: "relative" }}>
          <div className="side1" style={{ position: "absolute", top: 8, bottom: 8, left: 8, width: "calc(var(--sw,272px) - 8px)", boxSizing: "border-box", borderRadius: "var(--corner)", padding: "0 8px 12px" }}>
            <div data-tauri-drag-region style={{ display: "flex", alignItems: "center", height: "calc(var(--strip) - 16px)", paddingLeft: 10 }}><Lights margin={12} /></div>
            <Coming label="Reading the sessions" style={{ display: "flex", flexDirection: "column", paddingTop: 46 }}>
              {[96, 150, 120, 170, 84, 140, 110].map((w, n) => (
                <div key={n} style={{ display: "flex", alignItems: "center", gap: 9, height: 28, padding: "0 7px" }}><Bar w={15} h={15} r={5} /><Bar w={w} /></div>
              ))}
            </Coming>
          </div>
        </div>
      )}
      <div data-tauri-drag-region style={{ flex: 1, minWidth: 0 }}>
        {isKnown && <div className="col" style={{ margin: "0 auto", paddingTop: 80 }}><ComingTalk /></div>}
      </div>
    </div>
  );
}
