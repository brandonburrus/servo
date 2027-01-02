import { useRef, useState } from "react";
import type { Conversation } from "../model/conversation";
import type { Desk } from "../model/desk";
import type { Place } from "../model/place";
import { spelled } from "../model/seen";
import { soonOr } from "../model/soon";
import { useStore } from "../model/store";
import { useBelow } from "./below";
import { BranchButton } from "./Branch";
import { Bar, Coming } from "./Coming";
import { Icon, Ui } from "./icons";
import { LaunchButtons, OpenInItem, OpenInMenu } from "./Launch";
import { JobsButton } from "./JobList";
import { PullOptions, usePullHere } from "./PullEdit";
import { MenuItem, SessionItems, useMenuKeys } from "./RowMenu";

/** At the right over the conversation, in one group: its jobs, its branch, and everything else that can be done with it. */
export function TopGroup({ at, desk, place }: { at: Conversation; desk: Desk; place: Place }) {
  useStore(desk);
  const jobs = useStore(at.jobs);
  const { launch } = at;
  const { open: other } = useStore(launch);
  const pull = usePullHere(at);
  const [open, setOpen] = useState<"more" | "pull" | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  const group = useRef<HTMLSpanElement>(null);
  const keys = useMenuKeys<HTMLDivElement>(open === "more");
  useBelow(open === "more", () => button.current, keys.ref);
  const { agent, inspector } = place;
  const item = at.isBlank || !at.session ? null : desk.item(at.session);
  const canOpen = !inspector && !at.isChat && desk.launcher.canOpen;
  const isApps = canOpen && other === "apps";
  const hasJobs = !inspector && !jobs.isEmpty;
  const branch = agent && (agent.branch ?? at.branch);
  // An agent has no pull request of its own.
  const own = agent ? null : pull;
  const close = () => setOpen(null);
  const [isSeeking, setSeeking] = useState(false);
  // The menu keeps its rows while it is open, but for the one that it still looks for.
  const listed = useRef<typeof own | undefined>(own);
  const wasOpen = useRef(false);
  if (open !== "more" || !wasOpen.current || listed.current === undefined) listed.current = isSeeking ? undefined : own;
  wasOpen.current = open === "more";
  const offer = listed.current;
  const opens = async () => {
    // Whether there is something to create a pull request for is mostly known. Otherwise the menu looks for it.
    if (!agent && at.canPull && at.merging.hasWork === null) {
      setSeeking(true);
      await soonOr(at.merging.seeksWork().finally(() => setSeeking(false)));
    }
    setOpen("more");
  };
  const pick = (does: () => void) => () => { close(); does(); };
  return (
    <>
      {!inspector && launch.isThere && <LaunchButtons at={at} />}
      <span ref={group} className="glass cap grp">
        {hasJobs && <JobsButton at={at} place={place} />}
        {!agent ? <BranchButton at={at} place={place} /> : branch && (
          <span className="ib still" role="img" title={`The branch it works on: ${spelled(branch)}`} aria-label={`Branch ${branch}`}><Ui of="git-branch" size={15} /></span>
        )}
        {own?.isMaking && <span className="ib still" role="status" aria-label="Creating the pull request" title="Creating the pull request"><Icon of="SPIN" /></span>}
        {item && (
          <button
            ref={button} type="button" className="ib" aria-label="More" title="More" aria-haspopup="menu" aria-expanded={open === "more"}
            onClick={() => (open ? close() : void opens())}
          ><Icon of="MORE" /></button>
        )}
      </span>
      {(open === "more" || isApps) && <button type="button" className="veil" aria-label="Close" tabIndex={-1} style={{ position: "fixed" }} onClick={() => { close(); if (isApps) launch.shows(null); }} />}
      {item && (
        <div
          {...keys} className={`glass pop tr ${open === "more" ? "on" : ""}`} role="menu" aria-label="More" inert={open !== "more"}
          style={{ position: "absolute", top: 0, left: 0, width: 236, boxSizing: "border-box", borderRadius: 16, padding: 6, zIndex: 4, outline: "none" }}
        >
          {offer === undefined && (
            <>
              <Coming label="Looking for changes"><div className="opt"><Bar w={15} h={15} r={5} /><Bar w={128} /></div></Coming>
              <div className="sepl" />
            </>
          )}
          {offer && !offer.isMaking && (
            <>
              <MenuItem name={offer.name} icon={offer.icon} pick={pick(offer.go)} />
              <MenuItem name="Pull request options" icon="settings-2" pick={() => { void at.readMerge(); setOpen("pull"); }} />
              <div className="sepl" />
            </>
          )}
          {canOpen && <><OpenInItem at={at} close={close} others={() => { close(); launch.shows("apps"); }} /><div className="sepl" /></>}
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
      {canOpen && <OpenInMenu at={at} isOn={isApps} button={() => button.current ?? group.current} {...(item ? { back: () => { launch.shows(null); setOpen("more"); } } : {})} />}
      {open === "pull" && own && <PullOptions at={at} pull={own.pull} close={close} under={() => button.current} />}
    </>
  );
}
