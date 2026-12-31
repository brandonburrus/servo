import { areDrawn } from "../model/ask";
import { type Asking, type Automations, titleOf } from "../model/automations";
import { limitOf, micros, tokens } from "../model/flow-run";
import { spelled } from "../model/seen";
import { Problem } from "../model/server";
import { useStore } from "../model/store";
import { sentence } from "../model/words";
import { Bar, Coming } from "./Coming";
import { Dialog } from "./Dialog";
import { TOO_OLD, Wrong, once } from "./OwnPages";
import { Sections } from "./Sections";

type Of<K extends Asking["is"]> = Extract<Asking, { is: K }>;

/** What the owner is asked about an automation: whether it may be on, to run it past a limit, and whether to delete it. */
export function AutomationDialogs({ automations, removed }: { automations: Automations; removed: () => void }) {
  useStore(automations);
  const { asking } = automations;
  if (!asking) return null;
  const all = automations;
  return asking.is === "remove" ? <Remove {...{ all, asking, removed }} /> : asking.is === "full" ? <Full {...{ all, asking }} /> : <Look key={asking.name} {...{ all, asking }} />;
}

const nameOf = (all: Automations, name: string) => {
  const it = all.find(name);
  return it ? titleOf(it) : spelled(name);
};

function Remove({ all, asking: { name, problem, isBusy }, removed }: { all: Automations; asking: Of<"remove">; removed: () => void }) {
  const close = () => all.close();
  return (
    <Dialog title={`Delete “${nameOf(all, name)}”?`} width={440} close={close}>
      <p className="wgp">Its file and its scripts are deleted. The sessions of its runs stay. This can’t be undone.</p>
      <Wrong of={problem} />
      <div className="sbtns">
        <button type="button" className="ch lt" data-first="" onClick={close}>Cancel</button>
        <button type="button" className="ch del" disabled={isBusy} onClick={once(() => void all.remove().then((is) => is && removed()))}>Delete</button>
      </div>
    </Dialog>
  );
}

function Full({ all, asking: { name, why, problem, isBusy } }: { all: Automations; asking: Of<"full"> }) {
  const close = () => all.close();
  const it = all.find(name);
  const detail = all.detail(name);
  const limits = detail instanceof Problem ? null : detail?.limits;
  return (
    <Dialog title={`Run “${nameOf(all, name)}” anyway?`} width={520} close={close}>
      <p className="slead">{spelled(sentence(why))}</p>
      {it && limits && (
        <div className="card2">
          <div className="srow"><span style={{ flex: 1 }}>Today<span className="ds">Of at most {limits.day_cost_micros != null ? limitOf(limits.day_cost_micros) : tokens(limits.day_tokens ?? 0)} and {limits.day_runs} runs</span></span><span className="num">{limits.day_cost_micros != null ? micros(it.today.cost_micros) : tokens(it.today.tokens)}, {it.today.runs} {it.today.runs === 1 ? "run" : "runs"}</span></div>
          <div className="srow"><span style={{ flex: 1 }}>This run<span className="ds">It stops there, as always</span></span><span className="num">Up to {limits.cost_micros != null ? limitOf(limits.cost_micros) : tokens(limits.tokens ?? 0)}</span></div>
        </div>
      )}
      <Wrong of={problem} />
      <div className="sbtns">
        <span className="snote">What it costs still counts for today.</span>
        <button type="button" className="ch lt" data-first="" onClick={close}>Cancel</button>
        <button type="button" className="ch go" disabled={isBusy || all.isStarting(name)} onClick={once(() => void all.run(name, true))}>Run it</button>
      </div>
    </Dialog>
  );
}

function Look({ all, asking: { name, offer, problem, isBusy } }: { all: Automations; asking: Of<"look"> }) {
  const close = () => all.close();
  const isWhole = !offer || areDrawn(offer.page.sections);
  return (
    <Dialog title={`Turn on “${nameOf(all, name)}”?`} width={640} close={close}>
      {offer ? <><p className="slead">{spelled(sentence(offer.page.about))}</p><div className="scroll sbody at-sheet"><Sections of={offer.page.sections} /></div></>
      : !problem && <Coming label="Reading the automation" className="wgc"><Bar w="60%" /><Bar w="80%" /><Bar w="55%" /><Bar w="72%" /></Coming>}
      <Wrong of={isWhole ? problem : TOO_OLD} />
      <div className="sbtns">
        <button type="button" className="ch lt" data-first="" style={{ marginRight: "auto" }} onClick={close}>{offer ? "Leave it off" : "Close"}</button>
        {offer && isWhole && <button type="button" className="ch go" disabled={isBusy} onClick={once(() => void all.turnOn(name))}>Turn it on</button>}
      </div>
    </Dialog>
  );
}
