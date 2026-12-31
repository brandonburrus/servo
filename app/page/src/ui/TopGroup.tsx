import { useRef, useState } from "react";
import type { Conversation } from "../model/conversation";
import type { Desk } from "../model/desk";
import type { Place } from "../model/place";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { BranchButton, rightOf } from "./Branch";
import { Icon, Ui } from "./icons";
import { JobsButton } from "./JobList";
import { PullOptions, usePullHere } from "./PullEdit";
import { MenuItem, SessionItems, useMenuKeys } from "./RowMenu";

/** At the right over the conversation, in one group: its jobs, its branch, and everything else that can be done with it. */
export function TopGroup({ at, desk, place }: { at: Conversation; desk: Desk; place: Place }) {
  useStore(desk);
  const jobs = useStore(at.jobs);
  const pull = usePullHere(at);
  const [open, setOpen] = useState<"more" | "pull" | null>(null);
  const [right, setRight] = useState(0);
  const button = useRef<HTMLButtonElement>(null);
  const keys = useMenuKeys<HTMLDivElement>(open === "more");
  const { agent, inspector } = place;
  const item = at.isBlank || !at.session ? null : desk.item(at.session);
  const hasJobs = !inspector && !jobs.isEmpty;
  const branch = agent && (agent.branch ?? at.branch);
  // An agent has no pull request of its own.
  const own = agent ? null : pull;
  const close = () => setOpen(null);
  const pick = (does: () => void) => () => { close(); does(); };
  return (
    <>
      <span className="glass cap grp">
        {hasJobs && <JobsButton at={at} place={place} />}
        {!agent ? <BranchButton at={at} place={place} /> : branch && (
          <span className="ib still" role="img" title={`The branch it works on: ${spelled(branch)}`} aria-label={`Branch ${branch}`}><Ui of="git-branch" size={15} /></span>
        )}
        {own?.isMaking && <span className="ib still" role="status" aria-label="Creating the pull request" title="Creating the pull request"><Icon of="SPIN" /></span>}
        {item && (
          <button
            ref={button} type="button" className="ib" aria-label="More" title="More" aria-haspopup="menu" aria-expanded={open === "more"}
            onClick={() => {
              setRight(rightOf(button.current!));
              setOpen(open ? null : "more");
            }}
          ><Icon of="MORE" /></button>
        )}
      </span>
      {open === "more" && <button type="button" className="veil" aria-label="Close" tabIndex={-1} style={{ position: "fixed" }} onClick={close} />}
      {item && (
        <div
          {...keys} className={`glass pop tr ${open === "more" ? "on" : ""}`} role="menu" aria-label="More" inert={open !== "more"}
          style={{ position: "absolute", top: 54, right, width: 236, boxSizing: "border-box", borderRadius: 16, padding: 6, zIndex: 4, outline: "none" }}
        >
          {own && !own.isMaking && (
            <>
              <MenuItem name={own.name} icon={own.icon} pick={pick(own.go)} />
              <MenuItem name="Pull request options" icon="settings-2" pick={() => { void at.readMerge(); setOpen("pull"); }} />
              <div className="sepl" />
            </>
          )}
          <SessionItems
            {...{ desk, place, item, close }} isHere
            rename={() => {
              // Its name stands over the conversation, not over an agent or the inspector.
              if (agent || inspector) place.enter(null);
              desk.manage.rename(item.id, "title");
            }}
          />
        </div>
      )}
      {open === "pull" && own && <PullOptions at={at} pull={own.pull} close={close} style={{ top: 54, right }} />}
    </>
  );
}
