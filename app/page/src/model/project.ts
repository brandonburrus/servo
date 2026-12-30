import type { Place } from "./place";
import { homeFolder } from "./seen";
import { Problem } from "./server";
import { Store } from "./store";

/** The folder of a project called `name`. */
export const folderOf = (name: string) =>
  name.trim().toLowerCase().replace(/[^\p{L}\p{N}]+/gu, "-").replace(/^-|-$/g, "") || "project";

const parentOf = (path: string) => path.slice(0, path.lastIndexOf("/")) || "/";

/** A project that the owner is about to make: a new and empty folder, which Servo makes. */
export class NewProject extends Store {
  name = "";
  git = true;
  isBusy = false;
  problem: Problem | null = null;
  /** The folder that it goes into, once it is known. */
  parent: string | null = null;

  constructor(private readonly place: Place) {
    super();
    void this.begin();
  }

  /** The folder used last for a project, or else `~/Projects`, or without that one the folder around the workspace in view. */
  private async begin() {
    const { desk, root } = this.place;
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
      const { root } = await place.desk.server.ask("workspaces.create", { path, name: name.trim(), git });
      place.desk.keepsProjectsIn(parent!);
      await place.starts(root);
      if (place.project === this) place.projects(false);
    } catch (error) {
      this.problem = Problem.of(error);
    }
    this.isBusy = false;
    this.changed();
  }
}
