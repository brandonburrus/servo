import type * as Servo from "servo-protocol";
import { useEffect, useMemo, useState } from "react";
import type { Desk } from "../model/desk";
import { Problem } from "../model/server";
import { useStore } from "../model/store";
import { spelled } from "../model/seen";
import { RANGES, type Used, dayName, dayOf, share, tokens, usageOf } from "../model/usage";
import { cost } from "../model/words";
import { Bar, Coming } from "./Coming";
import { Choice } from "./NewAutomation";
import { modelName, useOffers } from "./models";
import { Page, Wrong } from "./OwnPages";

const ALL = "";
/** What every model used and cost, in all projects or in one. */
export function Usage({ desk }: { desk: Desk }) {
  useStore(desk);
  const [scope, setScope] = useState(ALL);
  const [range, setRange] = useState(1);
  const [read, setRead] = useState<Record<string, Servo.UsageReport | Problem>>({});
  const offers = useOffers(desk);
  const isReady = desk.server.state.is === "ready";
  useEffect(() => {
    if (!isReady) return;
    let isOver = false;
    desk.server.ask("usage", scope ? { cwd: scope } : {}).catch(Problem.of).then((it) => !isOver && setRead((all) => ({ ...all, [scope]: it })));
    return () => {
      isOver = true;
    };
  }, [desk, scope, isReady]);
  const it = read[scope];
  const [name, days] = RANGES[range]!;
  const used = useMemo(() => (it && !(it instanceof Problem) ? usageOf(it.rows ?? [], days !== null ? dayOf(Date.now() - (days - 1) * 86_400_000) : null) : null), [it, days]);
  const most = Math.max(...(used?.days ?? []).map((one) => one.cost ?? 0), 1);
  const notes = it && !(it instanceof Problem) ? [
    ...(it.unread?.length ? [`${it.unread.length} ${it.unread.length === 1 ? "session" : "sessions"} could not be read and are not counted.`] : []),
    ...(it.unplaced && scope ? [`${it.unplaced} more may be of this project, but their folder is gone.`] : []),
  ] : [];
  const priced = (units: number | null) => (units === null ? "Unknown" : cost(units));
  const row = (one: Used, name: string, isSum = false) => (
    <div key={one.name} role="row" className={isSum ? "sum" : ""}>
      <span role="rowheader" className="cut" title={one.name}>{spelled(name)}</span>
      {[one.requests.toLocaleString("en-US"), tokens(one.input), tokens(one.output), share(one), priced(one.cost)].map((value, n) => <span key={n} role="cell">{value}</span>)}
    </div>
  );
  return (
    <Page name="Usage">
      <div className="at-top">
        <div className="at-day"><span>{name}</span>{used && <b>{priced(used.all.cost)}</b>}</div>
        <span style={{ flex: 1 }} />
        <Choice label="Projects" value={scope} of={[[ALL, "All projects"], ...desk.own.roots.map((root) => [root, desk.nameOf(root)] as const)]} pick={setScope} />
        <Choice label="Time" value={String(range)} of={RANGES.map(([name], n) => [String(n), name] as const)} pick={(it) => setRange(Number(it))} />
      </div>
      {it instanceof Problem ? <Wrong of={it} />
      : !used ? (
        <Coming label="Counting" className="ut">
          {[96, 120, 84].map((w) => <div key={w}><span><Bar w={w} /></span>{[34, 44, 40, 48, 38].map((w, n) => <span key={n} style={{ display: "flex", justifyContent: "flex-end" }}><Bar w={w} /></span>)}</div>)}
        </Coming>
      )
      : !used.models.length ? <p className="at-lead">Nothing was sent in this time.</p>
      : (
        <div className="at-two">
          <div className="at-left">
            <section aria-label="By model">
              <h3 className="ph">By model</h3>
              <div className="card2">
                <div className="ut" role="table" aria-label="Usage by model">
                  <div role="row" className="uh">{["Model", "Requests", "Input", "Output", "From cache", "Cost"].map((one) => <span key={one} role="columnheader">{one}</span>)}</div>
                  {used.models.map((one) => row(one, modelName(offers, one.name)))}
                  {used.models.length > 1 && row(used.all, "All", true)}
                </div>
              </div>
            </section>
            {notes.map((one) => <p key={one} className="at-says">{one}</p>)}
          </div>
          <aside className="at-right">
            <section aria-label="By day">
              <h3 className="ph">By day</h3>
              <div className="card2 rf-days">
                <div className="ud">
                  {used.days.map((one) => <div key={one.day}><span>{dayName(one.day)}</span><i><b style={{ width: `${Math.round(((one.cost ?? 0) / most) * 100)}%` }} /></i><span>{priced(one.cost)}</span></div>)}
                </div>
              </div>
            </section>
          </aside>
        </div>
      )}
    </Page>
  );
}
