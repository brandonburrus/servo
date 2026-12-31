import type * as Servo from "servo-protocol";
import type { ReactNode } from "react";
import { spelled } from "../model/seen";
import { Written, WidgetLine } from "./Widgets";

type Line = Servo.QuestionLine;

/** What Servo says before a question is answered. Lines of one kind that follow each other stand together. */
export function QuestionLines({ lines }: { lines: Line[] }) {
  const groups: Line[][] = [];
  const kindOf = (it: Line) => (it.type === "row" && it.widget != null ? "widget" : it.type === "added" || it.type === "removed" ? "change" : it.type);
  let isApart = true;
  for (const it of lines) {
    // An empty line only keeps what is around it apart.
    if (it.type === "text" && !it.text.trim()) {
      isApart = true;
      continue;
    }
    const last = groups.at(-1);
    if (!isApart && last && kindOf(last[0]!) === kindOf(it)) last.push(it);
    else groups.push([it]);
    isApart = false;
  }
  return <div className="wgc">{groups.map((group, n) => <Group key={n} lines={group} />)}</div>;
}

/** `row` without the spaces before it, which only a terminal needs. */
const flush = ([first, ...rest]: Servo.WidgetPiece[]): Servo.WidgetPiece[] =>
  !first ? [] : [first.kind === "text" ? { ...first, text: first.text.trimStart() } : first, ...rest];

function Group({ lines }: { lines: Line[] }): ReactNode {
  const first = lines[0]!;
  switch (first.type) {
    case "field":
      return (
        <dl className="wgd">
          {lines.flatMap((it, n) => (it.type === "field" ? [
            <dt key={`${n} name`}>{spelled(it.name)}</dt>, <dd key={n} style={it.warns ? { color: "var(--need)" } : {}}>{spelled(it.value)}</dd>,
          ] : []))}
        </dl>
      );
    case "row": {
      const rows = lines.flatMap((it) => (it.type === "row" ? [it.row] : []));
      if (first.widget != null) return <WidgetLine name={spelled(first.widget)} rows={rows} side="wgs" />;
      return <div>{rows.map((row, n) => <p key={n} className="wgr1"><Written row={flush(row)} /></p>)}</div>;
    }
    case "note": return <p className="wgp">{lines.map((it) => (it.type === "note" ? spelled(it.text) : "")).join(" ")}</p>;
    case "added":
    case "removed":
      return (
        <div className="paper wgdf">
          {lines.map((it, n) => ("text" in it ? <code key={n} className={it.type}>{it.type === "added" ? "+ " : "− "}{spelled(it.text)}</code> : null))}
        </div>
      );
    case "text": return <div>{lines.map((it, n) => <p key={n} className="wgr1">{it.type === "text" && spelled(it.text)}</p>)}</div>;
    default: return null;
  }
}
