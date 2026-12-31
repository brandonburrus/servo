import type * as Servo from "servo-protocol";
import { spelled } from "../model/seen";
import { sentence, withHours } from "../model/words";
import { Numbered } from "./OwnPages";

/** The sections of a page that is read before an answer, such as what an automation may do. */
export const Sections = ({ of }: { of: Servo.QuestionSection[] }) => of.map((section, n) => (
  <section key={n}>
    {section.title && <h4>{spelled(section.title)}</h4>}
    {groupsOf(section.lines).map((lines, at) => <Group key={at} lines={section.title === "When" ? lines.map((it) => (it.type === "field" ? { ...it, value: withHours(it.value) } : it)) : lines} />)}
  </section>
));

/** Lines of one kind that follow each other stand together. */
function groupsOf(lines: Servo.QuestionLine[]): Servo.QuestionLine[][] {
  const groups: Servo.QuestionLine[][] = [];
  // What stays the same around a change is a note beside it.
  const hasChanges = lines.some((it) => it.type === "added" || it.type === "removed");
  const kindOf = (it: Servo.QuestionLine) => (it.type === "added" || it.type === "removed" || (hasChanges && it.type === "note") ? "change" : it.type);
  for (const it of lines) {
    const last = groups.at(-1);
    if (last && kindOf(last[0]!) === kindOf(it) && it.type !== "text") last.push(it);
    else groups.push([it]);
  }
  return groups;
}

function Group({ lines }: { lines: Servo.QuestionLine[] }) {
  const first = lines[0]!;
  if (first.type === "field")
    return <dl>{lines.flatMap((it, n) => it.type !== "field" ? [] : [<dt key={`${n} name`}>{spelled(sentence(it.name))}</dt>, <dd key={n} style={it.warns ? { color: "var(--need)" } : {}}>{spelled(sentence(it.value))}</dd>])}</dl>;
  if (first.type === "text")
    return !first.text.trim() ? null : first.language ? <Numbered text={first.text} language={first.language} /> : <div className="paper" style={{ whiteSpace: "pre-line" }}>{spelled(first.text)}</div>;
  if (lines.some((it) => it.type === "added" || it.type === "removed"))
    return <Change lines={lines} />;
  if (first.type === "note") return <p>{lines.map((it) => ("text" in it ? spelled(it.text) : "")).join(" ")}</p>;
  return null;
}

/** The lines of a change. What only stands around them has no sign. */
export const Change = ({ lines }: { lines: Servo.QuestionLine[] }) => (
  <div className="paper at-code" tabIndex={0} role="group" aria-label="What is different">
    {lines.map((it, n) => {
      if (!("text" in it) || !it.text) return null;
      const sign = it.type === "added" ? "+" : it.type === "removed" ? "−" : "";
      return (
        <div key={n} className={`ln ${sign === "+" ? "a" : sign ? "d" : ""}`} style={sign ? {} : { color: "var(--dim)" }}>
          <span className="k">{sign}</span><span style={{ whiteSpace: "pre" }}>{spelled(it.text)}</span>
        </div>
      );
    })}
  </div>
);
