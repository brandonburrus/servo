import type * as Servo from "servo-protocol";
import type { OwnApp, OwnApps } from "../model/host";

const from = (file: string, all: Record<string, [command: string, does: string]>): Servo.Script[] =>
  Object.entries(all).map(([name, [command, does]]) => ({ name, command, does, file }));

const FOUND = [
  ...from("package.json", {
    dev: ["npm run dev", "astro dev"], build: ["npm run build", "astro build"], preview: ["npm run preview", "astro preview"],
  }),
  ...from("Taskfile.yml", {
    serve: ["task serve", "Run the API with the seeded database"], "test:load": ["task test:load", "k6 run load/keys.js"],
    lint: ["task lint", "cargo clippy --all-targets -- -D warnings"], migrate: ["task migrate", "sqlx migrate run"],
  }),
  ...from("Makefile", { clean: ["make clean", "rm -rf target dist"] }),
];
const shared: Servo.Script[] = from(".servo/scripts.json", { "Reset my database": ["dropdb api_dev; createdb api_dev", "dropdb api_dev; createdb api_dev"] });

/** The scripts of the project of the scenes. `&unscripted` has none. */
export function scripts(method: string, params: object) {
  switch (method) {
    case "scripts.list": return { scripts: new URLSearchParams(location.search).has("unscripted") ? [] : [...FOUND, ...shared] } satisfies Servo.Scripts;
    case "scripts.set": {
      const { was, script } = params as Servo.SetScript;
      const at = shared.findIndex((it) => it.name === was);
      const now = script ? from(".servo/scripts.json", { [script.name]: [script.command, script.command] }) : [];
      shared.splice(at < 0 ? shared.length : at, at < 0 ? 0 : 1, ...now);
      return {};
    }
    case "scripts.try": return { answers: true, page: true } satisfies Servo.AddressTried;
  }
}

const app = (name: string): OwnApp => ({ path: `/Applications/${name}.app`, name, icon: null });
/** The apps of the one who has the scenes. */
export const apps: OwnApps = {
  list: async (added) => ["Zed", "Xcode", "Android Studio", "Ghostty", "Terminal"].map(app).concat(added.map((path) => ({ path, name: path.split("/").at(-1)!.replace(".app", ""), icon: null }))),
  open: async (path, folder) => console.info("open", path, folder),
  choose: async () => app("Nova"),
};
