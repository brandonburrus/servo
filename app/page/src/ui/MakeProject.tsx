import { useEffect, useRef } from "react";
import type { Conversation } from "../model/conversation";
import type { Place } from "../model/place";
import type { NewProject } from "../model/project";
import { short } from "../model/seen";
import { useStore } from "../model/store";
import { useBelow } from "./below";
import { Ui } from "./icons";
import { Wrong } from "./ProviderForm";

/** Beside the name of a chat: it becomes a project, and what is asked about that. */
export function MakeProject({ at, place }: { at: Conversation; place: Place }) {
  useStore(place);
  useStore(at.jobs);
  const button = useRef<HTMLButtonElement>(null);
  const project = place.chatProject;
  const can = place.canMakeProject;
  return (
    <>
      <button
        ref={button} type="button" className="glass br" aria-haspopup="dialog" aria-expanded={!!project} disabled={!can && !project}
        title={can ? "Make this chat a project" : "It can become a project once nothing runs in it"} onClick={() => place.makesProject(!project)}
      >
        <Ui of="folder" size={15} />Make a project
      </button>
      {project && (
        <>
          <button type="button" className="veil" aria-label="Close" style={{ position: "fixed" }} onClick={() => place.makesProject(false)} />
          <Asked project={project} under={() => button.current} />
        </>
      )}
    </>
  );
}

const TITLE = "Make this chat a project";

function Asked({ project, under }: { project: NewProject; under: () => Element | null }) {
  useStore(project);
  const { path, problem } = project;
  const own = useRef<HTMLFormElement>(null);
  const name = useRef<HTMLInputElement>(null);
  useBelow(true, under, own, "left");
  // Return is enough, and another name is typed over this one.
  useEffect(() => name.current?.select(), []);
  const said = path ? short(path) : "…";
  return (
    <form
      ref={own} className="glass pop tl2 on mkp" role="dialog" aria-label={TITLE} style={{ position: "absolute", top: 0, left: 0 }}
      onSubmit={(event) => { event.preventDefault(); void project.make(); }}
    >
      <h3>{TITLE}</h3>
      <label>
        Name
        <input ref={name} type="text" className="well" maxLength={80} spellCheck={false} value={project.name} onChange={(event) => project.set({ name: event.target.value })} />
      </label>
      <div>
        <span style={{ flex: 1, minWidth: 0 }}>
          <span className="mkl">Folder</span>
          <span className="cut" title={said} style={{ display: "block", lineHeight: "19px" }}>{said}</span>
        </span>
        <button type="button" className="ch lt" onClick={() => void project.choose()}>Change</button>
      </div>
      <div>
        <span style={{ flex: 1 }}>Set up git</span>
        <button type="button" role="switch" className={`sw2 ${project.git ? "on" : ""}`} aria-checked={project.git} aria-label="Set up git" onClick={() => project.set({ git: !project.git })}><i /></button>
      </div>
      <p>The conversation and the files it made move with it.</p>
      {problem && <Wrong problem={problem} />}
      <button type="submit" className="ch go" disabled={!project.canMake}>{project.isBusy ? "Creating…" : "Create project"}</button>
    </form>
  );
}
