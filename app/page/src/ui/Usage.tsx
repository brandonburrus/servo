import type * as Servo from "servo-protocol";
import { useEffect, useMemo, useState } from "react";
import type { Conversation } from "../model/conversation";
import type { Desk } from "../model/desk";
import { Problem } from "../model/server";
import { RANGES, type Used, dayName, dayOf, share, tokens, usageOf } from "../model/usage";
import { cost } from "../model/words";
import { Bar, Coming } from "./Coming";
import { Dialog } from "./Dialog";
import { Icon } from "./icons";
import { Told } from "./Told";
import { Segments } from "./Segments";

const SCOPES = ["This session", "This project", "All sessions"] as const;
type Scope = (typeof SCOPES)[number];
const costOf = (it: Servo.SpendingCost | null | undefined) =>
  it ? it.input + it.output + it.cache_reads + it.cache_writes + (it.charged ?? 0) : null;
type Entry = Parameters<typeof usageOf>[0][number];

export function UsageDialog({ at, desk, offers, close }: { at: Conversation; desk: Desk; offers: Servo.ModelOffers | null; close: () => void }) {
  const [scope, setScope] = useState<Scope>(at.isChat ? "This session" : "This project");
  const [range, setRange] = useState(1);
  const [read, setRead] = useState<Partial<Record<Scope, { entries: Entry[]; notes: string[] } | Problem>>>({});
  useEffect(() => {
    if (read[scope]) return;
    let isOver = false;
    const get = async () => {
      if (scope === "This session") {
        if (at.isNew) return { entries: [], notes: [] };
        const { report } = await at.spent();
        return {
          entries: (report?.entries ?? []).map((it) => ({ model: it.model, requests: it.requests, usage: it.usage, cost: costOf(it.cost) })),
          notes: [],
        };
      }
      const it = await desk.server.ask("usage", scope === "This project" ? { cwd: at.cwd } : {});
      const notes = [
        ...(it.unread?.length ? [`${it.unread.length} ${it.unread.length === 1 ? "session" : "sessions"} could not be read and are not counted.`] : []),
        ...(it.unplaced && scope === "This project" ? [`${it.unplaced} more may be of this project, but their folder is gone.`] : []),
      ];
      return { entries: it.rows ?? [], notes };
    };
    get().then(
      (it) => !isOver && setRead((all) => ({ ...all, [scope]: it })),
      (error: unknown) => !isOver && setRead((all) => ({ ...all, [scope]: Problem.of(error) })),
    );
    return () => {
      isOver = true;
    };
  }, [at, scope]);
  const it = read[scope];
  const [, days] = RANGES[range]!;
  const hasDays = scope !== "This session";
  const used = useMemo(
    () => (it && !(it instanceof Problem) ? usageOf(it.entries, hasDays && days !== null ? dayOf(Date.now() - (days - 1) * 86_400_000) : null) : null),
    [it, days, hasDays],
  );
  const nameOf = (model: string) => {
    const [provider, ...id] = model.split("/");
    return offers?.providers.find((one) => one.name === provider)?.models.find((one) => one.id === id.join("/"))?.display_name ?? id.join("/");
  };
  const most = Math.max(...(used?.days ?? []).map((one) => one.cost ?? 0), 1);
  const row = (one: Used, name: string, isSum = false) => (
    <div key={one.name} role="row" className={isSum ? "sum" : ""}>
      <span role="rowheader" className="cut" title={one.name}>{name}</span>
      {[one.requests.toLocaleString("en-US"), tokens(one.input), tokens(one.output), share(one), one.cost === null ? "Unknown" : cost(one.cost)]
        .map((value, n) => <span key={n} role="cell">{value}</span>)}
    </div>
  );
  return (
    <Dialog
      title="Usage" width={720} close={close}
      tools={hasDays && (
        <label className="tx spick">
          <select aria-label="Time" value={range} onChange={(event) => setRange(Number(event.target.value))}>
            {RANGES.map(([name], n) => <option key={name} value={n}>{name}</option>)}
          </select>
          <Icon of="DOWN" />
        </label>
      )}
    >
      <Segments label="Count" style={{ alignSelf: "flex-start" }}>
        {SCOPES.filter((one) => !at.isChat || one !== "This project").map((one) => <button key={one} type="button" className={`sg ${one === scope ? "on" : ""}`} aria-pressed={one === scope} onClick={() => setScope(one)}>{one}</button>)}
      </Segments>
      <div className="scroll sbody" style={{ gap: 20, minHeight: 220 }}>
        {it instanceof Problem ? <Told isError text={it.message} hint={it.hint} />
        : !used ? (
          <Coming label="Counting" className="ut">
            {[96, 120, 84].map((w) => <div key={w}><span><Bar w={w} /></span>{[34, 44, 40, 48, 38].map((w, n) => <span key={n} style={{ display: "flex", justifyContent: "flex-end" }}><Bar w={w} /></span>)}</div>)}
          </Coming>
        )
        : !used.models.length ? <p className="pnote">{scope === "This session" ? "Nothing was sent in this session yet." : "Nothing was sent in this time."}</p>
        : (
          <>
            <div className="ut" role="table" aria-label="Usage by model">
              <div role="row" className="uh">{["Model", "Requests", "Input", "Output", "From cache", "Cost"].map((one) => <span key={one} role="columnheader">{one}</span>)}</div>
              {used.models.map((one) => row(one, nameOf(one.name)))}
              {used.models.length > 1 && row(used.all, "All", true)}
            </div>
            {used.days.length > 0 && (
              <section>
                <h3 className="gh">By day</h3>
                <div className="ud">
                  {used.days.map((one) => (
                    <div key={one.day}><span>{dayName(one.day)}</span><i><b style={{ width: `${Math.round(((one.cost ?? 0) / most) * 100)}%` }} /></i><span>{one.cost === null ? "Unknown" : cost(one.cost)}</span></div>
                  ))}
                </div>
              </section>
            )}
            {it!.notes.map((one) => <p key={one} className="pnote">{one}</p>)}
          </>
        )}
      </div>
    </Dialog>
  );
}
