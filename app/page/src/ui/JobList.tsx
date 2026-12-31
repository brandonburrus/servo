import type * as Servo from "servo-protocol";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Conversation } from "../model/conversation";
import type { Place } from "../model/place";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { ago, clock } from "../model/words";
import { useBelow } from "./below";
import { Icon, Line } from "./icons";
import { Grow } from "./Parts";

const ENDED = "M4 8h8";
const nameOf = (it: Servo.JobInfo) => it.name || it.command.split("\n")[0]!;

/** How a job ended, for who can't tell it from the mark. */
function endOf(it: Servo.JobInfo): string {
  const code = it.exit_code != null ? `exit code ${it.exit_code}` : it.signal != null ? `signal ${it.signal}` : null;
  const said =
    it.state === "running" ? "Running" : it.state === "finished" ? "Finished"
    : it.state === "failed" ? "Failed" : it.state === "stopped" ? "Stopped" : "Nobody knows how it ended";
  return [said, it.state === "failed" ? code : null, it.reason ? spelled(it.reason) : null].filter(Boolean).join(", ");
}

const Mark = ({ of: { state } }: { of: Servo.JobInfo }) =>
  state === "running" ? <Icon of="SPIN" />
  : state === "finished" ? <Icon of="CHECK" />
  : state === "failed" ? <Icon of="CROSS" />
  : <Line d={ENDED} size={14} stroke={1.9} color="var(--dim)" />;

/** The button for the background jobs, while there are any. */
export function JobsButton({ at, place }: { at: Conversation; place: Place }) {
  const jobs = useStore(at.jobs);
  if (jobs.isEmpty) return null;
  return (
    <button
      data-jobs type="button" className="ib njob" aria-label={`Background jobs, ${jobs.count} running`} title="Background jobs" aria-expanded={place.areJobsOpen}
      onClick={() => place.toJobs(!place.areJobsOpen)}
    >
      <Icon of="TERM" /><span className="cnt">{jobs.count}</span>
    </button>
  );
}

/** The background jobs of a session, each with its output and a button that stops it. */
export function JobList({ at, place }: { at: Conversation; place: Place }) {
  const jobs = useStore(at.jobs);
  const isOpen = place.areJobsOpen && !jobs.isEmpty;
  const own = useRef<HTMLDivElement>(null);
  useBelow(isOpen, () => document.querySelector(".grp [data-jobs]"), own);
  useEffect(() => (isOpen ? jobs.watch() : undefined), [jobs, isOpen]);
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!isOpen) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [isOpen]);
  return (
    <>
      {isOpen && <button type="button" className="veil" aria-label="Close" onClick={() => place.toJobs(false)} />}
      <div
        ref={own} className={`glass pop tr scroll ${isOpen ? "on" : ""}`} role="group" aria-label="Background jobs" inert={!isOpen}
        style={{
          position: "absolute", top: 0, left: 0, width: 400, maxWidth: "calc(100% - 28px)", maxHeight: "calc(100% - 68px)", overflow: "auto",
          boxSizing: "border-box", borderRadius: 16, padding: 6, zIndex: 4,
        }}
      >
        {jobs.problem && <p className="mnote" role="status" style={{ paddingTop: 6 }}>{jobs.problem.message}</p>}
        {jobs.list.map((it) => {
          const name = spelled(nameOf(it));
          const isLive = it.state === "running";
          const isShown = jobs.open === it.id;
          const isStopping = jobs.stopping.has(it.id);
          return (
            <div key={it.id}>
              <div style={{ display: "flex", alignItems: "center" }}>
                <button
                  type="button" className="row" aria-expanded={isShown} title={spelled(it.command)} onClick={() => jobs.show(isShown ? null : it.id)}
                  style={{ flex: 1, minWidth: 0, display: "flex", alignItems: "center", gap: 10, height: 44, padding: "0 10px", borderRadius: 10 }}
                >
                  <span role="img" aria-label={endOf(it)} title={endOf(it)} style={{ width: 14, flex: "none" }}><Mark of={it} /></span>
                  <span style={{ flex: 1, minWidth: 0 }}>
                    <span className="cut" style={{ display: "block", fontWeight: 600, lineHeight: "17px" }}>{name}</span>
                    <code className="cut" style={{ display: "block", fontSize: 11.5, lineHeight: "16px", color: "var(--dim)" }}>{spelled(it.command.split("\n")[0]!)}</code>
                  </span>
                  <span className="num">{timeOf(it, now)}</span>
                </button>
                {isLive && (
                  <button
                    type="button" className="ib sm" aria-label={`Stop ${name}`} title={isStopping ? "Stopping" : "Stop"} disabled={isStopping}
                    onClick={() => void jobs.stop(it.id)} style={{ color: "var(--bad)", margin: "0 6px" }}
                  ><Icon of="STOP" /></button>
                )}
              </div>
              <Grow show={isShown}><Log log={isShown ? jobs.log : null} /></Grow>
            </div>
          );
        })}
      </div>
    </>
  );
}

const timeOf = (it: Servo.JobInfo, now: number) => {
  const end = it.state === "running" ? now : it.ended_at_ms;
  if (end == null) return null;
  return end - it.started_at_ms < 60_000 ? clock((end - it.started_at_ms) / 1000) : ago(it.started_at_ms, end);
};

/** What a job printed. It stays at the end, unless the owner reads further up. */
function Log({ log }: { log: Servo.JobLog | null }) {
  const own = useRef<HTMLPreElement>(null);
  const isAtEnd = useRef(true);
  useLayoutEffect(() => {
    const it = own.current;
    if (it && isAtEnd.current) it.scrollTop = it.scrollHeight;
  }, [log]);
  return (
    <pre
      ref={own} className="paper scroll" tabIndex={0} aria-label="What it printed"
      onScroll={({ currentTarget: it }) => (isAtEnd.current = it.scrollTop + it.clientHeight > it.scrollHeight - 8)}
      style={{ margin: "2px 4px 8px", padding: "11px 13px", borderRadius: 10, fontSize: 11.5, lineHeight: "18px", whiteSpace: "pre-wrap", overflowWrap: "anywhere", maxHeight: 300, overflow: "auto", userSelect: "text" }}
    >
      {log?.more && <span style={{ color: "var(--dim)" }}>{"The beginning is left out\n"}</span>}
      {log && (log.text ? spelled(log.text.replace(/\n$/, "")) : <span style={{ color: "var(--dim)" }}>It printed nothing yet</span>)}
      {log?.truncated && <span style={{ color: "var(--dim)" }}>{"\nThe log is full, so what came after this was not kept"}</span>}
    </pre>
  );
}
