import type * as Servo from "servo-protocol";
import { type ReactNode, useEffect, useState } from "react";
import type { Desk } from "../model/desk";
import type { Place } from "../model/place";
import { lookOf } from "../model/pulls";
import { short, spelled } from "../model/seen";
import { Problem } from "../model/server";
import { type From, fromBranch } from "../model/starts";
import { useStore } from "../model/store";
import type icons from "../design/ui.json";
import { ComingRows } from "./Coming";
import { Icon, Ui } from "./icons";
import { MenuItem, useMenuKeys } from "./RowMenu";

type What = "branch" | "pull" | "worktree";
const NAMES: Record<What, string> = { branch: "A branch", pull: "A pull request", worktree: "An existing worktree" };
/** Who has the menu open for so long wants something in it, in milliseconds. */
const STAYS = 300;
/** From this many on, a list can be searched. */
const SEARCHED = 9;

interface Choice {
  id: string;
  name: string;
  note: string;
  icon?: ReactNode;
  pick: () => void;
}

/** A new session in a project: a plain one, or one that goes on from something, first what kind of thing and then which one. */
export function CreateFrom({ root, x, y, above, desk, place, close }: { root: string; x: number; y: number; above: number; desk: Desk; place: Place; close: () => void }) {
  useStore(desk);
  const pulls = useStore(desk.pullsOf(root));
  const [what, setWhat] = useState<What | null>(null);
  const [now, setNow] = useState<Servo.Branches | Problem | null>(null);
  const [typed, setTyped] = useState("");
  const keys = useMenuKeys<HTMLDivElement>(true);
  useEffect(() => {
    let isHere = true;
    desk.server.call("workspaces.branches", { folder: root }, (it) => void (isHere && setNow(it)));
    return () => void (isHere = false);
  }, [root]);
  // They are there once the owner wants to choose one. A double click that only passes by asks GitHub nothing.
  useEffect(() => {
    const timer = setTimeout(() => pulls.ahead(null), STAYS);
    return () => clearTimeout(timer);
  }, [pulls, pulls.isShown]);
  // It never lies over its button, where the second click of two goes. Without room below it is above.
  const isAbove = y > innerHeight - 196;
  const signedOut = desk.github?.via === "none";

  const go = (does: () => void) => () => {
    close();
    does();
  };
  const from = (at: From) => go(() => place.newFrom(root, at));
  const known = now instanceof Problem ? null : now;
  const choices: Choice[] =
    what === "branch" ? [...(known?.current ? [{ name: known.current, age: "", remote: false }] : []), ...(known?.branches ?? [])].map((it) => ({ id: it.name, name: it.name, note: it.remote ? "on origin" : "", pick: from(fromBranch(it)) }))
    : what === "worktree" ? (known?.worktrees ?? []).map((it) => ({ id: it.path, name: it.branch ?? short(it.path), note: it.branch ? short(it.path).split("/").at(-1)! : "", pick: from({ cwd: it.path }) }))
    : pulls.open.map((it) => {
      const { icon, color, name } = lookOf(it.state);
      return { id: `${it.number}`, name: it.title, note: `#${it.number}`, icon: <span role="img" aria-label={name} style={{ display: "flex", color }}><Ui of={icon} size={15} /></span>, pick: go(() => void place.newFromPull(root, it)) };
    });
  const words = typed.trim().toLowerCase();
  const found = choices.filter((it) => `${it.name} ${it.note}`.toLowerCase().includes(words));
  const isReading = what === "pull" ? !pulls.openAt && !pulls.problem : !now;
  const problem = what === "pull" ? (pulls.openAt ? null : pulls.problem) : now instanceof Problem ? now.message : null;
  const none = words ? "Nothing is called that" : what === "pull" ? "No pull request is open" : what === "worktree" ? "There is no other worktree" : "There is no branch";

  const kind = (it: What, icon: keyof typeof icons) => (
    <button
      type="button" className="opt" role="menuitem" onClick={() => {
        setTyped("");
        setWhat(it);
        if (it === "pull") pulls.openAt ? pulls.ahead(null) : pulls.readOpen();
        keys.ref.current?.focus();
      }}
    >
      <Ui of={icon} size={15} stroke={1.4} color="var(--dim)" /><span style={{ flex: 1, textAlign: "left" }}>{NAMES[it]}</span>
      <span style={{ display: "flex", color: "var(--dim)" }}><Icon of="CHEV" /></span>
    </button>
  );
  return (
    <div
      {...keys} className="glass pop tl2 on" role="menu" aria-label="New session"
      style={{ position: "absolute", left: x, ...(isAbove ? { bottom: innerHeight - above } : { top: Math.max(8, Math.min(y, innerHeight - (what ? 360 : 196))) }), width: what ? 272 : 226, boxSizing: "border-box", borderRadius: 16, padding: 6, zIndex: 5, outline: "none" }}
    >
      {!what ? (
        <>
          <MenuItem name="New Session" icon="message-square-plus" keys="Double-click" pick={go(() => place.new(root))} />
          <div className="sepl" />
          <h3 className="mh">Or start from</h3>
          {kind("branch", "git-branch")}
          {pulls.isShown ? kind("pull", "git-pull-request")
          : signedOut && (
            <button type="button" className="opt" role="menuitem" onClick={go(() => desk.host.openSettings("github"))}>
              <Ui of="git-pull-request" size={15} stroke={1.4} color="var(--dim)" /><span style={{ flex: 1, textAlign: "left" }}>Sign in to GitHub…</span>
            </button>
          )}
          {kind("worktree", "folder-git-2")}
        </>
      ) : (
        <>
          <button type="button" className="opt" role="menuitem" aria-label="Back" onClick={() => { setWhat(null); keys.ref.current?.focus(); }}>
            <span style={{ display: "flex", color: "var(--dim)" }}><Icon of="BACK" /></span><span style={{ flex: 1, textAlign: "left", fontWeight: 600 }}>{NAMES[what]}</span>
          </button>
          {choices.length >= SEARCHED && (
            <label className="well fldb"><Icon of="FINDT" /><input type="text" aria-label="Find one" placeholder="Find" autoFocus spellCheck={false} value={typed} onChange={(event) => setTyped(event.target.value)} /></label>
          )}
          <div className="scroll" style={{ maxHeight: "min(280px,40vh)", overflowY: "auto" }}>
            {found.map((it) => (
              <button key={it.id} type="button" className="opt" role="menuitem" title={spelled(it.name)} onClick={it.pick}>
                {it.icon}<span className="cut" style={{ flex: 1, textAlign: "left" }}>{spelled(it.name)}</span>
                <span className="cut" style={{ flex: "0 1 auto", maxWidth: 96, fontSize: 12, color: "var(--dim)" }}>{spelled(it.note)}</span>
              </button>
            ))}
            {!found.length && (isReading ? <ComingRows label="Reading" as="opt" rows={[130, 96, 150]} end={36} {...(what === "pull" ? { icon: 15 } : {})} /> : <p className="mnote" style={{ padding: "6px 10px" }}>{problem ?? none}</p>)}
          </div>
        </>
      )}
    </div>
  );
}
