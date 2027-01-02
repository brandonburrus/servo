import { type KeyboardEvent, useEffect, useState } from "react";
import { isBare } from "../model/keys";
import type { Control } from "../model/pages";
import type { PanelHost } from "../model/quick";
import { drawnKey, keyOf, menuKeyOf } from "../model/shortcut";
import { Ui } from "./icons";

/** The shortcut of something in the menus, which the next one that is pressed takes the place of. */
export function ShortcutSetting({ label, panel, at, usual, takenBy, set }: { label: string; panel: PanelHost | null } & Omit<Extract<Control, { is: "shortcut" }>, "is">) {
  const [isOn, setOn] = useState(false);
  const [why, setWhy] = useState<string | null>(null);
  const [asks, setAsks] = useState<{ key: string; name: string } | null>(null);
  const turn = (is: boolean) => {
    setOn(is);
    setWhy(null);
    if (is) setAsks(null);
    panel?.records(is);
  };
  // The menus of the app would do nothing any more.
  useEffect(() => () => panel?.records(false), []);
  const take = (key: string | null) => {
    turn(false);
    setAsks(null);
    if (key !== at) set(key);
  };
  const press = (event: KeyboardEvent) => {
    if (!isOn) return;
    event.preventDefault();
    event.stopPropagation();
    const held = event.metaKey || event.ctrlKey || event.altKey || event.shiftKey;
    if (!held && (event.key === "Escape" || event.key === "Tab")) return turn(false);
    if (!held && (event.key === "Backspace" || event.key === "Delete")) return take(null);
    if (!keyOf(event.nativeEvent)) return;
    const key = menuKeyOf(event.nativeEvent);
    if (!key) return setWhy("The menus of macOS can’t have this key. Try another.");
    if (isBare(key)) return setWhy("Add ⌘ or ⌃ to it.");
    const holder = takenBy(key);
    if (!holder) return take(key);
    if (holder.id === null) return setWhy(`${drawnKey(key)} is for ${holder.name} in every app. Try another.`);
    turn(false);
    setAsks({ key, name: holder.name });
  };
  const isOwn = at !== usual;
  return (
    <div className="srow" role="group" aria-label={label}>
      <span style={{ flex: 1, minWidth: 0 }}>
        <span className="lb">{label}</span>
        {isOn && !why && <span className="hp">{at ? "⌫ takes it away, esc leaves it" : "esc leaves it"}</span>}
        {why && <span className="hp bd" role="alert">{why}</span>}
        {asks && <span className="hp" role="alert">{drawnKey(asks.key)} is “{asks.name}” now</span>}
      </span>
      {asks ? (
        <>
          <button type="button" className="ch lt" onClick={() => setAsks(null)}>Cancel</button>
          <button type="button" className="ch lt" autoFocus onClick={() => take(asks.key)}>Move {drawnKey(asks.key)} here</button>
        </>
      ) : (
        <>
          {isOwn && !isOn && (
            <button
              type="button" className="ib" aria-label={`Reset ${label}`} title={usual ? `Back to ${drawnKey(usual)}` : "Back to none"}
              onClick={() => {
                const holder = usual === null ? null : takenBy(usual);
                if (holder?.id) setAsks({ key: usual!, name: holder.name });
                else take(usual);
              }}
            ><Ui of="undo-2" size={16} /></button>
          )}
          <button
            type="button" className={`keyrec sk ${isOn ? "on" : ""} ${at ? "" : "no"}`} aria-pressed={isOn} aria-label={`${label}: ${isOn ? "press the keys" : at ? drawnKey(at) : "none"}`}
            onClick={(event) => {
              // WebKit gives a button no focus for a click, and the keys go to what has it.
              event.currentTarget.focus();
              turn(!isOn);
            }}
            onBlur={() => isOn && turn(false)} onKeyDown={press}
          >{isOn ? "Press the keys" : at ? drawnKey(at) : "None"}</button>
        </>
      )}
    </div>
  );
}
