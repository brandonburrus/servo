import { type ReactNode, useMemo, useState } from "react";
import guides from "../design/guides.json";
import { colored } from "../model/colors";
import { spelled } from "../model/seen";
import type { Problem } from "../model/server";
import { told } from "../model/words";
import { GAP } from "./below";
import { Icon, Line, Ui } from "./icons";
import type { MenuItem } from "./RowMenu";
import { useMenuKeys } from "./RowMenu";

/** What the pages of automations and workflows are made of. */

/** The mark of a workflow. It alone has their color. */
export const FlowIcon = ({ size = 16 }: { size?: number }) => <span className="fl-ic"><Line d={guides.workflow} size={size} /></span>;

export const Page = ({ name, children }: { name: string; children: ReactNode }) => (
  <div className="in hall scroll" role="region" aria-label={name} style={{ position: "absolute", inset: "60px 0 0", overflow: "auto" }}>
    <div className="hin at-in">{children}</div>
  </div>
);

export const Wrong = ({ of }: { of: Problem | string | null | undefined }) => of ? (
  <p className="serr" role="alert" style={{ display: "flex", gap: 9, margin: 0 }}>
    <span style={{ display: "flex", height: 19, alignItems: "center" }}><Ui of="triangle-alert" size={15} /></span><span>{typeof of === "string" ? of : told(of)}</span>
  </p>
) : null;

/** Where nothing can be turned on, because not all of it can be shown. */
export const TOO_OLD = "This app is too old to show all of it. Turn it on in a terminal";

/** How much of a limit is used up. */
export const Used = ({ part, label }: { part: number; label: string }) => (
  <span className="at-bar" role="img" aria-label={label}><i style={{ width: `${Math.min(100, Math.max(part > 0 ? 1 : 0, part * 100))}%` }} /></span>
);

export interface Fact { name: string; value: ReactNode; used?: { part: number; label: string }; as?: "need" | "name" }
export const Facts = ({ title, all }: { title: string; all: Fact[] }) => all.length > 0 && (
  <section>
    {title && <h3 className="ph">{title}</h3>}
    <div className="card2">
      {all.map(({ name, value, used, as = "" }, n) => (
        <div key={n} className={`at-fact ${as}`}><span>{spelled(name)}</span><span>{typeof value === "string" ? spelled(value) : value}</span>{used && <Used {...used} />}</div>
      ))}
    </div>
  </section>
);

/** A file, with a number at each of its lines. */
export function Numbered({ text, language, isWrapped = false }: { text: string; language: string; isWrapped?: boolean }) {
  const lines = useMemo(() => colored(text.replace(/\n$/, ""), language), [text, language]);
  return (
    <div className="paper at-code" tabIndex={0}>
      {lines.map((parts, at) => (
        <div key={at} className="ln wrap">
          <span className="n">{at + 1}</span>
          <span style={{ whiteSpace: isWrapped ? "pre-wrap" : "pre", paddingLeft: 12 }}>
            {parts.map((it, n) => <span key={n} style={it.color ? { color: `var(${it.color})` } : {}}>{spelled(it.text)}</span>)}
          </span>
        </div>
      ))}
    </div>
  );
}

/** The button with three dots, and what it opens. */
export function More({ children }: { children: (close: () => void) => ReactNode }) {
  const [isOpen, setOpen] = useState(false);
  const keys = useMenuKeys<HTMLSpanElement>(isOpen);
  const close = () => setOpen(false);
  return (
    <span style={{ position: "relative", display: "flex" }}>
      <button type="button" className="ib" aria-label="More" title="More" aria-haspopup="menu" aria-expanded={isOpen} onClick={() => setOpen(!isOpen)}><Icon of="MORE" /></button>
      {isOpen && <button type="button" className="veil" aria-label="Close" tabIndex={-1} style={{ position: "fixed" }} onClick={close} />}
      <span
        {...keys} className={`glass pop tr ${isOpen ? "on" : ""}`} role="menu" aria-label="More" inert={!isOpen}
        style={{ position: "absolute", top: `calc(100% + ${GAP}px)`, right: 0, width: 214, boxSizing: "border-box", borderRadius: 16, padding: 6, zIndex: 6, outline: "none" }}
      >
        {children(close)}
      </span>
    </span>
  );
}
export type MenuIcon = React.ComponentProps<typeof MenuItem>["icon"];

/** A second press of a double click does nothing. */
export const once = (act: () => void) => (event: React.MouseEvent) => {
  if (event.detail <= 1) act();
};
