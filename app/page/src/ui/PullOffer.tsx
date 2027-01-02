import type * as Servo from "servo-protocol";
import { useEffect } from "react";
import type { Conversation } from "../model/conversation";
import { isPending } from "../model/pulls";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { Ui } from "./icons";
import { Agree } from "./PullEdit";
import { PullIcon } from "./PullParts";

/** A pull request that the session opened and that auto-merge doesn't look after yet, with the button for that. */
export function PullOffer({ at, block }: { at: Conversation; block: Servo.BlockCommon & Servo.NoteBlock }) {
  const { number } = block.pull!;
  useStore(at);
  const merging = useStore(at.merging);
  useStore(at.repository);
  const own = at.pull?.number === number ? at.pull : null;
  const it = at.mergeOf(number) ?? own;
  // One that is stored is not opened for this: the project's pull requests say enough.
  const asks = at.handle !== null && at.merge === null;
  useEffect(() => void (asks && at.readMerge()), [at, asks]);
  const isOn = merging.isOn(number);
  return (
    <div className="pof" data-b={block.order}>
      <div className="pofl">
        {it ? <PullIcon of={it} size={15} /> : <span style={{ display: "flex" }}><Ui of="git-pull-request" size={15} /></span>}
        <button type="button" className="poft cut" title="Open the pull request" onClick={() => at.opensToFix(number, null)}>Opened #{number}{it && " "}{it && <b>{spelled(it.title)}</b>}</button>
        {it && isPending(it.state) && (isOn
          ? <span className="pofo"><Ui of="auto-merge" size={14} color="var(--ok)" />Auto-Merge is on</span>
          : <button type="button" className="ch sml" title="Servo looks after it until it can merge" disabled={merging.isTurning(number)} onClick={() => void merging.turn(number, true)}>Turn on Auto-Merge</button>)}
      </div>
      {!isOn && <Agree at={at} number={number} />}
    </div>
  );
}
