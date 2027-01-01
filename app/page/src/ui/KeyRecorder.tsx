import { type KeyboardEvent, useEffect, useState } from "react";
import type { PanelHost } from "../model/quick";
import { KEY_HINT, drawnKey, keyOf, whyNot } from "../model/shortcut";

/** The state of a button that takes the next shortcut that is pressed. `said` is what to say beside it. */
export function useRecorder(panel: PanelHost, taken: () => void = () => {}) {
  const [isOn, setOn] = useState(false);
  const [why, setWhy] = useState<string | null>(null);
  const turn = (is: boolean) => {
    setOn(is);
    panel.records(is);
  };
  // The menus of the app would do nothing any more.
  useEffect(() => () => panel.records(false), []);
  const press = async (event: KeyboardEvent) => {
    if (!isOn) return;
    event.preventDefault();
    event.stopPropagation();
    const isBare = !event.metaKey && !event.ctrlKey && !event.altKey;
    if (event.key === "Escape" && isBare) return turn(false);
    if (event.key === "Tab" && isBare) return turn(false);
    const key = keyOf(event.nativeEvent);
    if (!key) return;
    const refusal = await panel.takeKey(key).catch(() => "other" as const);
    setWhy(refusal && whyNot(refusal, key));
    if (refusal) return;
    turn(false);
    taken();
  };
  return { isOn, why, turn, press };
}

export function KeyRecorder({ is: { isOn, turn, press }, name, at }: { is: ReturnType<typeof useRecorder>; name: string; at?: string | undefined }) {
  return (
    <button
      type="button" className={`keyrec ${isOn ? "on" : ""}`} aria-label={`${name}: ${isOn ? "press the keys" : at ? drawnKey(at) : "none"}`} aria-pressed={isOn}
      onClick={(event) => {
        // WebKit gives a button no focus for a click, and the keys go to what has it.
        event.currentTarget.focus();
        turn(!isOn);
      }}
      onBlur={() => isOn && turn(false)} onKeyDown={(event) => void press(event)}
    >{isOn ? "Press the keys" : at ? drawnKey(at) : "Record a shortcut"}</button>
  );
}

/** Asks for the shortcut where there is none, in the quick window itself. */
export function AskForKey({ panel, taken }: { panel: PanelHost; taken: () => void }) {
  const recorder = useRecorder(panel, taken);
  return (
    <div className="say">
      <span style={{ flex: 1 }}>
        <span style={{ display: "block", fontWeight: 600 }}>Open this from any app</span>
        <span role={recorder.why ? "alert" : undefined} style={{ color: "var(--dim)" }}>{recorder.why ?? KEY_HINT}</span>
      </span>
      <KeyRecorder is={recorder} name="Shortcut" />
    </div>
  );
}
