import { type ReactNode, useState } from "react";
import { Problem } from "../model/server";
import { Bar, Coming } from "./Coming";

export const NAME = /^[a-z][a-z0-9]*(-[a-z0-9]+)*$/;
export const SPELLED = "Small letters, digits and single dashes, with a letter first";

export const Waiting = ({ label }: { label: string }) => (
  <Coming label={label} className="skel">
    {[[150, 110], [180, 130]].map((rows, n) => (
      <div key={n} className="card2">
        {rows.map((width) => <div key={width} className="srow"><Bar w={width} /><span style={{ marginLeft: "auto" }}><Bar w={96} /></span></div>)}
      </div>
    ))}
  </Coming>
);
export const Gone = ({ what }: { what: string }) => <p className="none">This {what} is not there any more.</p>;

/** The button that ends a form, with what happens then beside it. */
export const Ends = ({ note, children }: { note: string; children: ReactNode }) => (
  <div style={{ display: "flex", alignItems: "center", gap: 10, paddingLeft: 14 }}>
    <span className="p2" style={{ flex: 1, minWidth: 0, marginRight: 6, overflowWrap: "anywhere" }}>{note}</span>{children}
  </div>
);

/** The line that removes something, once it was asked again. */
export function Removing({ label, help, asks, says, name = "Remove", yes = name, also, run }: {
  label: string; help?: string | undefined; asks: string; says: string; name?: string; yes?: string; also?: { name: string; run: () => void } | undefined; run: () => void;
}) {
  const [isAsking, setAsking] = useState(false);
  const bad = { color: "var(--bad)" };
  return (
    <div className="card2">
      <div className="srow">
        <span style={{ flex: 1, minWidth: 0 }}>
          <span className="lb">{isAsking ? asks : label}</span>
          {(isAsking ? says : help) && <span className="hp">{isAsking ? says : help}</span>}
        </span>
        {isAsking ? (
          <>
            <button type="button" className="ch lt" autoFocus onClick={() => setAsking(false)}>Cancel</button>
            {also && <button type="button" className="ch lt" style={bad} onClick={also.run}>{also.name}</button>}
            <button type="button" className="ch lt" style={bad} onClick={run}>{yes}</button>
          </>
        ) : <button type="button" className="ch lt" onClick={() => setAsking(true)}>{name}…</button>}
      </div>
    </div>
  );
}

/** Runs one thing at a time, and keeps why it did not work. */
export function useDoing() {
  const [isBusy, setBusy] = useState(false);
  const [problem, setProblem] = useState<Problem | null>(null);
  const does = async (run: () => Promise<void>) => {
    if (isBusy) return;
    setBusy(true);
    setProblem(null);
    try {
      await run();
    } catch (error) {
      setProblem(Problem.of(error));
    }
    setBusy(false);
  };
  return { isBusy, problem, does };
}
