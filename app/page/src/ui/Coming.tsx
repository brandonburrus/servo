import type { CSSProperties, ReactNode } from "react";
import { Ui } from "./icons";

/**
 * What stands where something is read: its shape, in bars. A spinner says that a session works, so nothing that
 * loads has one. It comes late, so what is there at once never flashes.
 */
export function Coming({ label, className = "", style, children }: { label: string; className?: string; style?: CSSProperties; children: ReactNode }) {
  return <div className="soon" role="status" aria-label={label}><div aria-hidden className={`sk ${className}`} style={style}>{children}</div></div>;
}

type Wide = number | string;
export const Bar = ({ w, h = 10, r = h / 2 }: { w: Wide; h?: number; r?: number }) => <i style={{ width: w, height: h, borderRadius: r }} />;

/** Rows of a list. `as` is the class of the real ones, so nothing moves when they come. */
export function ComingRows({ label, as, rows, icon, end, className, style }: {
  label: string; as: string;
  /** How wide the name of each is, and the line under it. */
  rows: (Wide | [name: Wide, note: Wide])[];
  icon?: number; end?: number; className?: string; style?: CSSProperties;
}) {
  return (
    <Coming label={label} {...(className ? { className } : {})} {...(style ? { style } : {})}>
      {rows.map((it, n) => {
        const [name, note] = Array.isArray(it) ? it : [it];
        return (
          <div key={n} className={as}>
            {icon !== undefined && <Bar w={icon} h={icon} r={5} />}
            <span style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column", gap: 8 }}><Bar w={name} />{note !== undefined && <Bar w={note} h={8} />}</span>
            {end !== undefined && <Bar w={end} />}
          </div>
        );
      })}
    </Coming>
  );
}

/** Lines of a text, or of a file with `isCode`. */
export function ComingText({ label, isCode = false, lines = isCode ? 12 : 4, className }: { label: string; isCode?: boolean; lines?: number; className?: string }) {
  const widths = isCode ? [38, 52, 0, 46, 61, 44, 70, 30, 0, 42, 56, 24] : [94, 88, 91, 57];
  const steps = [0, 0, 0, 0, 1, 1, 2, 1, 0, 0, 1, 0];
  return (
    <Coming label={label} className={`skl ${className ?? ""}`}>
      {Array.from({ length: lines }, (_, n) => <Bar key={n} w={`${widths[n % widths.length]}%`} />).map((bar, n) =>
        <span key={n} style={isCode ? { paddingLeft: steps[n % steps.length]! * 22 } : {}}>{bar}</span>)}
    </Coming>
  );
}

/** The tree of files, or the files that changed. */
export const ComingTree = ({ label }: { label: string }) => (
  <Coming label={label} className="scroll fl">
    {([[0, 74], [1, 96], [1, 60], [0, 58], [1, 110], [1, 82], [1, 70], [0, 92], [0, 64]] as const).map(([depth, w], n) => (
      <div key={n} className="row nd" style={{ "--depth": depth } as CSSProperties}><span style={{ width: 12, flex: "none" }} /><Bar w={15} h={15} r={5} /><Bar w={w} /></div>
    ))}
  </Coming>
);

/** The tree with a file beside it, or under it. */
export const ComingFiles = ({ label, isAbove, hasTree }: { label: string; isAbove: boolean; hasTree: boolean }) => (
  <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: isAbove ? "column" : "row", gap: 6, padding: "0 8px 8px" }}>
    {hasTree && <div className={`flc ${isAbove ? "above" : "beside"}`}><ComingTree label={label} /></div>}
    <div className="codec" style={{ flex: 1, minWidth: 0, minHeight: 0, display: "flex", flexDirection: "column", paddingTop: 34 }}>
      <div className="paper" style={{ flex: 1, minHeight: 0, borderRadius: "var(--inner)" }}><ComingText isCode label="Reading the file" /></div>
    </div>
  </div>
);

/** The button that reads something again. What it has read stays, and its arrows fade in and out meanwhile. */
export const Again = ({ name, isReading, size = 14 }: { name?: string; isReading: boolean; size?: number }) => (
  <span className={isReading ? "wait1" : ""} style={{ display: "flex" }} {...(name && isReading ? { role: "img", "aria-label": name } : {})}><Ui of="refresh-cw" size={size} /></span>
);

/** A few words on what Servo waits for. */
export const Awaited = ({ children }: { children: ReactNode }) => <span className="wait1">{children}</span>;
