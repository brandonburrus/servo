import type { NewProject } from "../model/project";
import { short } from "../model/seen";
import { useStore } from "../model/store";
import { Dialog } from "./Dialog";

/** What the owner says about a new project. Return makes it. */
export function ProjectSheet({ project, close }: { project: NewProject; close: () => void }) {
  useStore(project);
  const { path, parent, problem } = project;
  const said = parent && path ? short(project.name.trim() ? path : parent) : "…";
  return (
    <Dialog title="New project" width={440} close={close}>
      <form style={{ display: "contents" }} onSubmit={(event) => { event.preventDefault(); void project.make(); }}>
        <label style={{ display: "flex", flexDirection: "column", gap: 5, fontSize: 12, color: "var(--dim)" }}>
          Name
          <input
            type="text" className="well" data-first="" maxLength={80} spellCheck={false} value={project.name}
            style={{ height: 34, boxSizing: "border-box", borderRadius: 9, fontSize: 14 }} onChange={(event) => project.set({ name: event.target.value })}
          />
        </label>
        <div className="card2">
          <div className="srow">
            <span style={{ flex: 1, minWidth: 0 }}>
              <span className="gl1">Folder</span>
              <span className="gl2 cut" title={said} style={{ display: "block" }}>{said}</span>
            </span>
            <button type="button" className="ch lt" onClick={() => void project.choose()}>Change…</button>
          </div>
          <div className="srow">
            <span style={{ flex: 1 }} className="gl1">Set up git</span>
            <button type="button" role="switch" className={`sw2 ${project.git ? "on" : ""}`} aria-checked={project.git} aria-label="Set up git" onClick={() => project.set({ git: !project.git })}><i /></button>
          </div>
        </div>
        {problem && <p className="serr" role="alert">{[problem.message, problem.hint].filter(Boolean).join(" ")}</p>}
        <div className="sbtns">
          <span className="snote">It starts empty, and a new session opens in it.</span>
          <button type="button" className="ch lt" onClick={close}>Cancel</button>
          <button type="submit" className="ch go" disabled={!project.canMake}>{project.isBusy ? "Creating…" : "Create project"}</button>
        </div>
      </form>
    </Dialog>
  );
}
