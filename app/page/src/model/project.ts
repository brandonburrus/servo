import type { Conversation } from "./conversation";
import type { Place } from "./place";
import { homeFolder, short } from "./seen";
import { Problem } from "./server";
import { Store } from "./store";

/** The folder of a project called `name`. */
export const folderOf = (name: string) =>
  name.trim().toLowerCase().replace(/[^\p{L}\p{N}]+/gu, "-").replace(/^-|-$/g, "") || "project";

const parentOf = (path: string) => path.slice(0, path.lastIndexOf("/")) || "/";

/** A project that the owner is about to make: a new folder, which Servo makes. It is empty, or it takes the files of `chat`, which goes on there. */
export class NewProject extends Store {
  name = "";
  git = true;
  isBusy = false;
  problem: Problem | null = null;
  /** The folder that it goes into, once it is known. */
  parent: string | null = null;

  constructor(private readonly place: Place, readonly chat: Conversation | null = null) {
    super();
    this.name = chat?.title?.replace(/[^\p{L}\p{N}]+$/u, "") ?? "";
    void this.begin();
  }

  /** The folder used last for a project, or else `~/Projects`, or without that one the folder around the workspace in view. */
  private async begin() {
    const { desk, folder: root } = this.place;
    // The first start can be on screen before Servo answers.
    await desk.server.ready().catch(() => {});
    const home = homeFolder();
    const around = root ? parentOf(root) : home;
    let found = around;
    for (const path of [desk.own.projects, home && `${home}/Projects`]) {
      if (!path) continue;
      try {
        await desk.server.ask("folders.list", { path });
        found = path;
        break;
      } catch {
        // It is gone, or was never there.
      }
    }
    if (this.parent) return;
    this.parent = found;
    this.changed();
  }

  get path(): string | null {
    return this.parent && `${this.parent === "/" ? "" : this.parent}/${folderOf(this.name)}`;
  }
  get canMake() {
    return this.name.trim() !== "" && this.parent !== null && !this.isBusy;
  }

  set(change: Partial<Pick<NewProject, "name" | "git">>) {
    Object.assign(this, change);
    this.problem = null;
    this.changed();
  }

  async choose() {
    try {
      const folder = await this.place.desk.host.chooseFolder();
      if (!folder) return;
      this.parent = folder;
      this.problem = null;
    } catch (error) {
      this.problem = Problem.of(error);
    }
    this.changed();
  }

  async make() {
    const { path, parent, name, git, place } = this;
    if (!this.canMake || !path) return;
    this.isBusy = true;
    this.problem = null;
    this.changed();
    try {
      if (this.chat) await this.moves(this.chat, path);
      else {
        const { root } = await place.desk.server.ask("workspaces.create", { path, name: name.trim(), git });
        place.desk.keepsProjectsIn(parent!);
        const { first } = place.desk;
        if (first) void first.choose(root);
        else await place.starts(root);
        if (place.project === this) place.projects(false);
      }
    } catch (error) {
      this.problem = Problem.of(error);
    }
    this.isBusy = false;
    this.changed();
  }

  /** The chat goes on in the folder, with its conversation and the files that it made. */
  private async moves(chat: Conversation, path: string) {
    const { desk } = this.place;
    await desk.server.ask("sessions.make_project", { id: chat.session!, path, name: this.name.trim(), git: this.git });
    desk.keepsProjectsIn(this.parent!);
    await desk.madeProject(chat.session!, path);
    chat.showPanel(true, "Files");
    chat.say(new Problem(`Moved to ${short(path)}${this.git ? ", with git" : ""}`, undefined, "done"));
    if (this.place.chatProject === this) this.place.makesProject(false);
  }
}
