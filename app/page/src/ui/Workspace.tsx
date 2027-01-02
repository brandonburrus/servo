import { useEffect, useRef, useState } from "react";
import { agentRows, serverRows } from "../model/own-pages";
import { projectGroups, skillRows } from "../model/work-pages";
import type { Settings } from "../model/settings";
import { short, spelled } from "../model/seen";
import { IconPicker } from "./IconPicker";
import { Groups } from "./SettingRows";
import { COLORS, SpaceIcon, isSpaceIcon } from "./icons";
import { SHOW_FILE } from "../model/system";

/** What a workspace is called and how it looks, in the settings. */
export function Workspace({ settings, root, go }: { settings: Settings; root: string; go: (page: string) => void }) {
  const space = settings.spaces.find((it) => it.root === root);
  const [isOpen, setOpen] = useState(false);
  const [name, setName] = useState<string | null>(null);
  const kept = useRef<string | null>(null);
  kept.current = name;
  const keep = () => {
    if (kept.current !== null && kept.current.trim() !== space?.name) settings.dress(root, { name: kept.current.trim() });
    setName(null);
  };
  const keeps = useRef(keep);
  keeps.current = keep;
  // The page can go while the field still has the keyboard.
  useEffect(() => () => {
    if (kept.current !== null) keeps.current();
  }, []);
  const isUsed = settings.server.state.is === "ready" && space?.trusted === true;
  useEffect(() => {
    if (!isUsed) return;
    void settings.agents.read(root);
    void settings.servers.read(root);
    void settings.skills.read(root);
    void settings.projects.read(root);
  }, [settings, root, isUsed]);
  if (!space) return settings.isRead ? <p className="none">This project is not in the app any more.</p> : null;

  const color = space.color && Object.hasOwn(COLORS, space.color) ? space.color : "gray";
  const icon = space.icon && isSpaceIcon(space.icon) ? space.icon : "folder";
  const bad = settings.refusal(`workspace/${root}`)?.message;
  return (
    <>
      <div className="card2">
        <label className="srow">
          <span style={{ flex: 1 }}>Name</span>
          <input
            className="well fld" type="text" maxLength={80} spellCheck={false} value={name ?? space.name}
            onChange={(event) => setName(event.target.value)} onBlur={keep}
            onKeyDown={(event) => {
              if (event.key === "Enter" && !event.nativeEvent.isComposing) keep();
              else if (event.key === "Escape") setName(null);
              else return;
              event.preventDefault();
            }}
          />
        </label>
        <div className="srow">
          <span style={{ flex: 1 }}>Color</span>
          <div role="group" aria-label="Color" style={{ display: "grid", gridTemplateColumns: "repeat(7,24px)", gap: "10px 14px", padding: "4px 0" }}>
            {Object.entries(COLORS).map(([it, value]) => (
              <button
                key={it} type="button" className={`sw ${it === color ? "on" : ""}`} aria-label={it} title={it} aria-pressed={it === color}
                style={{ background: `var(${value})` }} onClick={() => settings.dress(root, { color: it })}
              />
            ))}
          </div>
        </div>
        <div className="srow">
          <span style={{ flex: 1 }}>Icon</span>
          <SpaceIcon icon={icon} color={color} size={18} />
          <button type="button" className="ch lt" aria-expanded={isOpen} onClick={() => setOpen(!isOpen)}>{isOpen ? "Done" : "Change…"}</button>
        </div>
        {isOpen && <IconPicker icon={icon} color={color} pick={(it) => settings.dress(root, { icon: it })} />}
        {bad && <div className="srow"><span className="hp bd" role="alert">{bad}</span></div>}
      </div>
      <div className="card2">
        <div className="srow">
          <span style={{ flex: 1, minWidth: 0 }}><span className="lb">Folder</span><span className="hp" style={{ overflowWrap: "anywhere" }}>{spelled(short(root))}</span></span>
          {!settings.host.isAway && <button type="button" className="ch lt" onClick={() => settings.host.reveal(root)}>{SHOW_FILE}</button>}
        </div>
      </div>
      {isUsed ? <Groups groups={[...projectGroups(settings, root), { name: "Agents", rows: agentRows(settings, root) }, { name: "Skills", rows: skillRows(settings, root) }, { name: "MCP servers", rows: serverRows(settings, root) }]} go={go} />
      : <p className="p2" style={{ margin: "0 14px" }}>Its settings, agents, skills and MCP servers are here once you trust it, which Servo asks in its first session.</p>}
    </>
  );
}
