import { hasCommand } from "./system";
import type { Conversation } from "./conversation";
import type { Place } from "./place";

/** What a terminal shows of itself, which the app has no use for. */
const TERMINALS: Record<string, string> = {
  theme: "/theme changes the colors of a terminal. The app’s are in Settings, under Appearance.",
  keybinds: `/keybinds lists the keys of a terminal. The app’s are in ${hasCommand ? "Settings, under Shortcuts" : "the search, Ctrl+K"}.`,
  detach: "Close the window, and the session goes on",
};

/** Do what `/name` does in the app itself. It answers whether there was anything. */
export function runsHere(place: Place, at: Conversation, name: string, args: string): boolean {
  if (name === "inspect" && args.trim() === "cost") {
    place.inspect(true);
    return true;
  }
  if (args) return false;
  const said = TERMINALS[name];
  if (said) {
    at.slash.sayOf(name, said);
    return true;
  }
  switch (name) {
    case "new":
      place.newHere();
      return true;
    case "copy": {
      const reply = at.transcript.lastBlock((it) => (it.kind === "reply" && it.markdown ? it.markdown : undefined));
      if (reply) void navigator.clipboard.writeText(reply);
      at.slash.sayOf(name, reply ? "Copied the last reply" : "There is no reply to copy yet");
      return true;
    }
    case "model":
      place.toMenu("Model");
      return true;
    case "effort":
      place.toMenu("Effort");
      return true;
    case "diff":
      if (at.isChat) {
        at.slash.sayOf(name, "A chat has no files to show. Make it a project first.");
        return true;
      }
      place.toTab("Changes");
      return true;
    case "agents":
      if (!at.hasTab("Agents")) {
        at.slash.sayOf(name, "No agents in this chat");
        return true;
      }
      place.toTab("Agents");
      return true;
    case "jobs":
      // A session that is not open has not said what it has.
      void (at.jobs.isEmpty ? at.jobs.read() : Promise.resolve()).then(() => {
        if (at.jobs.isEmpty) at.slash.sayOf(name, "No background jobs in this session");
        else if (place.conversation === at) place.toJobs();
      });
      return true;
    case "branch":
    case "worktree":
      // Without a repository Servo says why there is neither.
      if (at.branchLabel === null) return false;
      place.toBranches();
      return true;
    case "undo":
      at.openUndo();
      return true;
    case "btw":
      if (at.isBlank) at.slash.sayOf(name, "There is no conversation to ask about yet");
      else at.slash.showSide();
      return true;
    case "voice":
      if (place.desk.dictation.isThere) at.dictates?.();
      else at.slash.sayOf(name, "Dictation is turned off, or there is no speech program for this computer");
      return true;
    case "usage":
      place.toPage({ is: "usage" });
      return true;
    case "memory":
      place.toPage({ is: "memory" });
      return true;
    case "reflect":
      place.toPage({ is: "reflection" });
      return true;
    case "cost":
      place.inspect(true);
      return true;
    case "inspect":
      place.inspect();
      return true;
    case "help":
      at.slash.sayOf(name, "Type / to see every command. A line that begins with ! runs in a shell.");
      return true;
    case "config":
      place.desk.host.openSettings();
      return true;
    case "widgets":
      place.desk.host.openSettings("widgets");
      return true;
    case "quit":
      place.quits();
      return true;
    default: return false;
  }
}
