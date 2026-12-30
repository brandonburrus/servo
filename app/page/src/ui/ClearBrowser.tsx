import type * as Servo from "servo-protocol";
import type { Profiles } from "../model/browser/profiles";
import { sized } from "../model/words";
import { Dialog } from "./Dialog";
import { Fact } from "./ManageSheet";

const size = (bytes: number) => (bytes ? sized(bytes) : "Nothing");

/** What the owner is asked before all that pages saved for a project is deleted. */
export function ClearBrowser({ profiles, of, name, close }: { profiles: Profiles; of: Servo.BrowserProject; name: string; close: () => void }) {
  const isBusy = profiles.clearing === of.project;
  const sites = profiles.cookies(of).length;
  const signedOut = sites ? `You are signed out of ${sites} ${sites === 1 ? "site" : "sites"}` : "No site has cookies";
  return (
    <Dialog title={`Clear the browser of ${name}?`} width={560} close={close}>
      <div className="card2">
        <Fact name="What sites saved" help={signedOut} value={size(of.bytes - of.cache_bytes)} />
        <Fact name="Cache" help="Pages load it again" value={size(of.cache_bytes)} />
      </div>
      <div className="sbtns">
        <span className="snote">The sites that Servo may open stay. This can’t be undone.</span>
        <button type="button" className="ch lt" data-first="" onClick={close}>Cancel</button>
        <button type="button" className="ch del" disabled={isBusy} onClick={() => void profiles.clear(of).then(close)}>{isBusy ? "Clearing…" : `Clear ${sized(of.bytes)}`}</button>
      </div>
    </Dialog>
  );
}
