import type * as Servo from "servo-protocol";
import features from "../design/features.json";
import { effortName } from "../model/words";
import { Line } from "./icons";

/** `262k` or `1M`, as a provider writes how much a model holds. */
export function room(tokens: number): string {
  if (tokens < 1000) return String(tokens);
  const [n, unit] = tokens >= 1e6 ? [tokens / 1e6, "M"] : [tokens / 1000, "k"];
  return `${n >= 10 ? Math.round(n) : Number(n.toFixed(1))}${unit}`;
}

/** A price with the cents it needs: `$4`, `$0.20`, `$0.042`. */
export function price(micros: number): string {
  if (micros % 1e6 === 0) return `$${micros / 1e6}`;
  return `$${(micros / 1e6).toFixed(micros % 1e4 === 0 ? 2 : 3)}`;
}

/** What Servo knows of a model, beside the menu that lists it. */
export function ModelCard({ model, isSwitch, isBelow }: { model: Servo.OfferedModel; isSwitch: boolean; isBelow: boolean }) {
  const { context_window: window, efforts, inputs, price: cost } = model;
  const isFree = cost != null && !cost.input_micros && !cost.output_micros;
  const rows: [string, string][] = [];
  if (window) rows.push(["Context", `${room(window)} tokens`]);
  if (efforts?.length) rows.push(["Effort", efforts.map(effortName).join(", ")]);
  if (isFree) rows.push(["Price", "Free"]);
  const can: (keyof typeof features)[] = [];
  if (efforts?.length) can.push("Thinking");
  if (inputs?.includes("image")) can.push("Images");
  if (inputs?.includes("pdf")) can.push("PDFs");
  if (!rows.length && !can.length && !cost) return null;
  return (
    <span className={`mcard up ${isBelow ? "down" : ""}`} role="tooltip">
      <span className="mct"><b>{model.display_name ?? model.id}</b></span>
      {rows.length > 0 && (
        <span className="mcr">{rows.map(([name, it]) => <span key={name}><i>{name}</i><span>{it}</span></span>)}</span>
      )}
      {can.length > 0 && (
        <span className="mcf">
          {can.map((it) => <span key={it}><Line d={features[it]} size={14} stroke={1.4} />{it}</span>)}
        </span>
      )}
      {cost && !isFree && (
        <span className="mcc">
          <span className="mcg">
            <span><i>Input</i><b>{price(cost.input_micros)}</b></span>
            <span><i>Output</i><b>{price(cost.output_micros)}</b></span>
          </span>
          <i>For a million tokens</i>
        </span>
      )}
      {cost && isSwitch && cost.conversation_micros > 0 && (
        <span className="mcn">
          <span>About ${Math.max(0.01, cost.conversation_micros / 1e6).toFixed(2)} to switch now</span>
          <i>This conversation is read again, once</i>
        </span>
      )}
    </span>
  );
}
