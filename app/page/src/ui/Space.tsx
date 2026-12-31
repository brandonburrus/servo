import { room } from "../model/own-pages";
import { spelled } from "../model/seen";
import { type Stored, goesOf, partsOf } from "../model/stored";
import { told } from "../model/words";
import { Bar, Coming } from "./Coming";
import { Dialog } from "./Dialog";
import { Ui } from "./icons";

/** What all sessions take, by what it is, over the limits for it. */
export function Space({ stored, limit }: { stored: Stored; limit: string | null }) {
  const { report } = stored;
  if (!report) return stored.problem ? null : (
    <Coming label="Counting what the sessions take" className="card2" style={{ padding: "18px 18px 20px", display: "flex", flexDirection: "column", gap: 17 }}>
      <Bar w={84} />{[380, 160, 90, 60, 40].map((width) => <Bar key={width} w={width} />)}
    </Coming>
  );
  const parts = partsOf(report);
  const most = Math.max(...parts.map((it) => it.bytes), 1);
  return (
    <section className="card2" aria-label="All sessions" style={{ padding: "16px 18px 18px", display: "flex", flexDirection: "column", gap: 14 }}>
      <div style={{ display: "flex", alignItems: "baseline" }}>
        <h3 className="ph" style={{ flex: 1, margin: 0 }}>All sessions</h3>
        <span className="num" style={{ color: "var(--ink)" }}>{room(report.total)}{limit && ` of ${limit}`}</span>
      </div>
      <div className="bars">
        {parts.map((it) => (
          <div key={it.name} style={{ display: "contents" }}>
            <span>{it.name}</span>
            <span className="track" aria-hidden>{it.bytes > 0 && <i style={{ width: `${(it.bytes / most) * 100}%` }} />}</span>
            <span className="num" style={{ color: "var(--ink)" }}>{it.bytes ? room(it.bytes) : "None"}</span>
          </div>
        ))}
      </div>
    </section>
  );
}

/** What a trim takes away, before it does. */
export function TrimDialog({ stored }: { stored: Stored }) {
  const { trimming } = stored;
  if (!trimming) return null;
  const { session, report, problem, isBusy } = trimming;
  const goes = report && goesOf(report);
  const bytes = goes?.reduce((sum, it) => sum + it.bytes, 0) ?? 0;
  const count = report?.freed?.length ?? 0;
  return (
    <Dialog title={session ? `Trim “${session.title ? spelled(session.title) : "a session"}”?` : "Free up space"} width={460} close={stored.close}>
      {!report ? !problem && <Coming label="Counting what would go" className="wgc"><Bar w="90%" /><Bar w="70%" /><Bar w="60%" /></Coming>
      : !bytes ? <p className="wgp">There is nothing to remove now.</p>
      : (
        <>
          <p className="wgp">
            {session ? "The conversation stays, and you can go on with it." : `${count === 1 ? "One session is" : `${count} sessions are`} due. ${report.deleted?.length ? "" : `${count === 1 ? "Its conversation stays" : "Their conversations stay"}, and you can go on with ${count === 1 ? "it" : "any of them"}.`}`}
          </p>
          {!!report.deleted?.length && (
            <p className="serr" role="alert" style={{ display: "flex", gap: 9 }}>
              <span style={{ display: "flex", height: 19, alignItems: "center" }}><Ui of="triangle-alert" size={15} /></span>
              <span>{report.deleted.length === 1 ? "One session is" : `${report.deleted.length} sessions are`} deleted with the conversation, as session.storage.over_limit says.</span>
            </p>
          )}
          <div className="card2" style={{ margin: "14px 0 0" }}>
            {goes!.map((it) => (
              <div key={it.name} className="srow">
                <span style={{ flex: 1, minWidth: 0 }}><span className="lb">{it.name}</span>{it.loses && <span className="hp">{it.loses}</span>}</span>
                <span className="num" style={{ color: "var(--ink)" }}>{room(it.bytes)}</span>
              </div>
            ))}
          </div>
          <p className="wgp" style={{ marginTop: 12 }}>This can’t be undone.</p>
        </>
      )}
      {problem && (
        <p className="serr" role="alert" style={{ display: "flex", gap: 9 }}>
          <span style={{ display: "flex", height: 19, alignItems: "center" }}><Ui of="triangle-alert" size={15} /></span><span>{told(problem)}</span>
        </p>
      )}
      <div className="sbtns">
        <button type="button" className="ch lt" data-first="" onClick={stored.close}>{bytes ? "Cancel" : "Close"}</button>
        {bytes > 0 && <button type="button" className="ch del" disabled={isBusy} onClick={() => void stored.trim()}>{isBusy ? "Removing…" : `Remove ${room(bytes)}`}</button>}
      </div>
    </Dialog>
  );
}
