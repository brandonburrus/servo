import type * as Servo from "servo-protocol";
import { useState } from "react";
import { spelled } from "../model/seen";
import { type Setup, checkerNote, costOfChecks, idOf, receivers } from "../model/setup";
import { useStore } from "../model/store";
import { Awaited, ComingRows } from "./Coming";
import { Icon } from "./icons";
import { KeyFields, Models, Radio, Wrong } from "./ProviderForm";

/** Which model looks at commands before they run, or none. */
export function Checkers({ setup, isBusy, done }: { setup: Setup; isBusy: boolean; done: () => void }) {
  useStore(setup);
  const key = setup.checkerKey;
  const { checker, checkers } = setup;
  const isOn = (it: Servo.ReviewerChoice) => typeof checker === "object" && checker?.model === it.model;
  // One that is not among those that are offered was picked from all of them.
  const own = typeof checker === "object" && checker && !setup.offeredChecker ? idOf(checker.model) : "";
  const [isAll, setAll] = useState(own !== "");
  const says = setup.lacksKey ? "Paste its key to go on" : "You can change it in Settings";
  return (
    <>
      <div style={{ display: "flex", alignItems: "baseline", margin: "24px 2px 7px" }}>
        <h2 className="chkh" style={{ flex: 1 }}>A model checks</h2>
        <span className="chkh" style={{ fontWeight: 400 }}>Cost of 100 checks</span>
      </div>
      <div className="card2" role="radiogroup" aria-label="A model checks">
        {!checkers && <ComingRows label="Reading the models that can check" as="srow" end={48} rows={[[130, 230], [110, 200]]} />}
        {checkers?.map((it) => (
          <div key={it.model} className="chkr">
            <Radio className="chkb" isOn={isOn(it)} pick={() => setup.checksWith({ model: it.model })}>
              <span style={{ flex: 1, minWidth: 0 }}>
                <span className="chk1">
                  {spelled(it.title || idOf(it.model))}{it.setup && ` from ${spelled(it.provider)}`}
                  {it.fallback && <span className="rec">Recommended</span>}
                </span>
                <span className="p2">{checkerNote(it, it.model === setup.main)}</span>
              </span>
              <span className="chk3">{costOfChecks(it.price)}</span>
            </Radio>
            {isOn(it) && !!it.new_to?.length && (
              <div className="jv">
                <p>
                  <b>{spelled(receivers(it).names)} will receive your commands.</b> {spelled(receivers(it).through)} It gets what you typed, each
                  command no rule decides, the earlier ones, and facts such as the folder and branch. Known secrets are removed. Output and
                  replies are never sent.
                </p>
                {key && <KeyFields key={it.setup!.name} store={key} title={it.setup!.title} hint={`Paste your key for ${spelled(it.setup!.title)}`} usual={it.setup!.key_env ?? []} />}
                {key && <KeyState store={key} />}
              </div>
            )}
          </div>
        ))}
        {setup.models.length > 0 && (
          <div className="chkr">
            <button type="button" className="chkb" style={{ minHeight: 44 }} aria-expanded={isAll} onClick={() => setAll(!isAll)}>
              <span style={{ width: 16 }} />
              <span style={{ flex: 1, fontSize: 14 }}>Another model…</span>
              <span style={{ color: "var(--dim)", transform: isAll ? "rotate(90deg)" : undefined }}><Icon of="CHEV" /></span>
            </button>
            {isAll && (
              <div style={{ paddingBottom: 14 }}>
                <Models setup={setup} chosen={own} label="Another model" pick={(id) => setup.checksWith({ model: `${setup.at!.name}/${id}` })} />
              </div>
            )}
          </div>
        )}
      </div>
      <h2 className="chkh" style={{ margin: "18px 2px 7px" }}>Without a model</h2>
      <div className="card2" role="radiogroup" aria-label="Without a model">
        {([["manual", "Ask me about each command", "Commands that only read run at once"], ["all", "Run everything", "Nothing is checked, and nobody is asked"]] as const).map(
          ([id, name, note]) => (
            <div key={id} className="chkr">
              <Radio className="chkb" isOn={checker === id} pick={() => setup.checksWith(id)}>
                <span style={{ flex: 1, minWidth: 0 }}><span className="chk1">{name}</span><span className="p2">{note}</span></span>
              </Radio>
            </div>
          ),
        )}
      </div>
      {setup.problem && <Wrong problem={setup.problem} />}
      {setup.isHalf && !setup.isAdding && <p className="says" role="status">Your provider is set up, but the model that checks commands is not</p>}
      <div className="foot1">
        <span role="status">{isBusy || setup.isAdding ? <Awaited>Saving your choices</Awaited> : says}</span>
        {setup.isHalf && !setup.isAdding && (
          <button
            type="button" className="ch"
            onClick={() => {
              setup.goesWithout();
              done();
            }}
          >
            Go on without it
          </button>
        )}
        <button type="button" className="ch go lg" disabled={!checker || setup.lacksKey || isBusy || setup.isAdding} onClick={done}>
          {setup.isHalf ? "Try again" : "Continue"}
        </button>
      </div>
    </>
  );
}

function KeyState({ store }: { store: NonNullable<Setup["checkerKey"]> }) {
  const { check } = useStore(store);
  return check.is === "bad" ? <Wrong problem={check.problem} /> : null;
}
