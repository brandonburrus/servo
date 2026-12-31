import type * as Servo from "servo-protocol";
import { type ReactNode, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { Conversation } from "../model/conversation";
import type { Place } from "../model/place";
import { lookOf } from "../model/pulls";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { Awaited } from "./Coming";
import { Icon, Ui } from "./icons";
import { PullIcon } from "./PullParts";

const WIDTH = 248;
/** From this many on, the branches can be searched. */
const SEARCHED = 9;

/** How far the group that `button` is in ends from the right of the conversation. */
export function rightOf(button: HTMLElement) {
  const group = button.closest<HTMLElement>(".grp")!;
  return Math.round(button.closest("main")!.getBoundingClientRect().right - group.getBoundingClientRect().right);
}

/** The branch that a session works on. Its menu goes to another, makes one, or moves the session to a worktree. */
export function BranchButton({ at, place }: { at: Conversation; place: Place }) {
  useStore(at);
  useStore(place);
  const { now, doing } = useStore(at.branches);
  const [isOpen, setOpen] = useState(false);
  const [name, setName] = useState<string | null>(null);
  const [typed, setTyped] = useState("");
  const [right, setRight] = useState(0);
  /** The menu is beside the glass of its button, as it would be cut off in it. */
  const [main, setMain] = useState<HTMLElement | null>(null);
  const button = useRef<HTMLButtonElement | null>(null);
  useEffect(() => void at.branches.read(), [at, at.cwd]);

  const open = () => {
    // Its rows are there from the last time, and what is new comes in.
    void at.branches.read(true);
    setRight(rightOf(button.current!));
    setName(null);
    setTyped("");
    setOpen(true);
  };
  const calls = useRef(place.branchCalls);
  useEffect(() => {
    // `/branch` and `/worktree` open it.
    if (calls.current === place.branchCalls) return;
    calls.current = place.branchCalls;
    if (button.current) open();
  }, [place.branchCalls]);

  useStore(at.repository);
  const label = at.branchLabel;
  if (label === null) return null;
  const close = () => {
    setOpen(false);
    place.toField();
  };
  const here = at.branchHere;
  const pull = at.isNew ? null : at.pullHere;
  const rows: Servo.BranchRow[] = now?.branches ?? [];
  // The branch that the folder is on comes first, also when the new worktree starts from another.
  const all = [...(now?.current ? [{ name: now.current, age: "", remote: false }] : []), ...rows];
  const words = typed.trim().toLowerCase();
  const found = all.filter((it) => it.name.toLowerCase().includes(words));
  const make = () => {
    const wanted = name?.trim();
    if (!wanted) return;
    close();
    void at.chooseBranch(wanted, true);
  };
  const noteOf = (it: Servo.BranchRow) =>
    it.name === now?.current ? (now.changed ? `${now.changed.toLocaleString()} changed` : "") : it.remote ? "on origin" : "";
  const row = (icon: ReactNode, text: string, press: () => void, isOn?: boolean) => (
    <button type="button" className="opt" {...(isOn === undefined ? {} : { "aria-pressed": isOn })} onClick={press}>
      <span style={{ width: 14, display: "flex", color: "var(--dim)", flex: "none" }}>{icon}</span>
      <span style={{ flex: 1 }}>{text}</span>
      {isOn && <Icon of="TICK" />}
    </button>
  );
  // A session that has begun has its branch in the tip alone.
  const isNamed = at.isNew || !!doing;
  const isTree = now?.linked || at.makesWorktree;
  return (
    <>
      <button
        ref={(it) => { button.current = it; if (it) setMain(it.closest("main")); }} type="button" className={`ib ${isNamed ? "njob" : ""}`} aria-label={`Branch ${label}`} aria-expanded={isOpen} disabled={!!doing}
        title={doing ? `${doing}…` : `Branch ${spelled(label)}`} onClick={() => (isOpen ? close() : open())}
      >
        <Ui of={isTree ? "folder-git-2" : "git-branch"} size={15} />
        {isNamed && <span className="cut">{doing ? <Awaited>{doing}…</Awaited> : spelled(label)}</span>}
      </button>
      {main && createPortal(<>
      {isOpen && <button type="button" className="veil" aria-label="Close" style={{ position: "fixed" }} onClick={close} />}
      <div
        className={`glass pop tr ${isOpen ? "on" : ""}`} role="group" aria-label="Branch" inert={!isOpen}
        style={{ position: "absolute", top: 54, right, width: WIDTH, borderRadius: 16, padding: 6, boxSizing: "border-box", zIndex: 4 }}
      >
        {all.length >= SEARCHED && (
          <label className="well fldb"><Icon of="FINDT" /><input type="text" aria-label="Find a branch" placeholder="Find a branch" spellCheck={false} value={typed} onChange={(event) => setTyped(event.target.value)} /></label>
        )}
        <div className="scroll" style={{ maxHeight: "min(300px,40vh)", overflowY: "auto" }}>
          {found.map((it) => {
            const isOn = it.name === here;
            return (
              <button
                key={it.name} type="button" className="opt" aria-pressed={isOn} title={it.age ? `${it.name}, ${it.age}` : it.name}
                onClick={() => {
                  close();
                  if (!isOn) void at.chooseBranch(it.name);
                }}
              >
                <span style={{ width: 14, flex: "none", display: "flex" }}>{isOn && <Icon of="TICK" />}</span>
                <span className="cut" style={{ flex: 1 }}>{spelled(it.name)}</span>
                <span style={{ opacity: 0.8, fontSize: 12, whiteSpace: "nowrap" }}>{noteOf(it)}</span>
              </button>
            );
          })}
          {!found.length && <p className="mnote" style={{ padding: "6px 10px" }}>{words ? "No branch is called that" : "There is no other branch"}</p>}
        </div>
        <div className="sepl" />
        {pull && (
          <button
            type="button" className="opt" title={spelled(pull.title)}
            onClick={() => {
              close();
              at.pulls.show(pull.number);
              at.showPanel(true, "Pull requests");
            }}
          >
            <PullIcon of={pull} isMerging={!!at.mergeOf(pull.number)?.on} size={14} />
            <span className="cut" style={{ flex: 1 }}>Pull request {pull.number}, {lookOf(pull.state).name.toLowerCase()}</span>
          </button>
        )}
        {/* A new worktree gets a branch of its own by itself. */}
        {!at.makesWorktree && (name === null ? row(<Icon of="BRANCH" />, "New branch", () => setName("")) : (
          <div className="opt" style={{ boxSizing: "border-box" }}>
            <span style={{ width: 14, display: "flex", color: "var(--dim)", flex: "none" }}><Icon of="BRANCH" /></span>
            <input
              type="text" className="bare" aria-label="Name of the new branch" placeholder="Branch name" value={name} autoFocus spellCheck={false} autoCapitalize="off"
              onChange={(event) => setName(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter" && !event.nativeEvent.isComposing) make();
              }}
            />
            <button type="button" className="tx" disabled={!name.trim()} onClick={make}>Make</button>
          </div>
        ))}
        {at.isNew ? row(<Icon of="TREEI" />, "Work in a new worktree", () => at.toggleWorktree(), at.makesWorktree)
        : at.canMove && row(<Icon of="TREEI" />, "Move to a new worktree", () => {
          close();
          void at.moveToWorktree();
        })}
      </div>
      </>, main)}
    </>
  );
}
