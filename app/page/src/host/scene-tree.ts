import { Problem } from "../model/server";
import type * as Servo from "servo-protocol";
import { CHART, CODE, LIMIT } from "./scene-files";
import { TESTS } from "./scene-changes";
import { USAGE_TEXT, VIEWS } from "../mock/data";
import logo from "../../public/mock/logo.svg?raw";

const banner = (ground: string, ink: string) =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 180"><rect width="800" height="180" rx="16" fill="${ground}"/><text x="400" y="112" text-anchor="middle" font-family="sans-serif" font-size="68" font-weight="700" fill="${ink}">api</text></svg>`;

const README = `# api

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/banner-dark.svg" />
    <img src="docs/banner-light.svg" alt="The api of the shop" width="100%" />
  </picture>
  <br>
  <a href="https://example.com/build"><img src="https://example.com/build.svg" alt="Build"></a>
  <img src="https://example.com/version.svg" alt="Version 1.4.0">
</p>

The service that takes payments for the shop. Each request carries a key, and each key can make **100 requests a minute**.

## Run it

\`\`\`sh
cargo run -- --port 8080
\`\`\`

It reads its settings from \`config.toml\`:

| Setting | What it does |
| --- | --- |
| \`rate\` | How many requests a key can make each minute |
| \`burst\` | How many of them can come at once |

## When a key has none left

- The answer is \`429\`, and \`Retry-After\` says how long to wait.
- The key is not locked, and the next request that has room goes through.

> Webhooks are not counted.

<details>
<summary>How many requests come in</summary>

![Requests in a day](requests.png)

</details>

Press <kbd>Ctrl</kbd> <kbd>C</kbd> to stop it.
`;

/** The project of the scenes. A folder is what ends with a slash. */
const TEXTS: Record<string, string> = {
  ...Object.fromEntries(Object.keys(VIEWS).map((it) => [it, ""])), "data/usage.csv": USAGE_TEXT, "assets/logo.svg": logo,
  "data/latency.ipynb": '{\n "cells": [\n  {\n   "cell_type": "markdown",\n   "source": ["# How slow are the slowest requests?"]\n  }\n ],\n "nbformat": 4\n}\n',
  "docs/banner-dark.svg": banner("#16324a", "#7fd6ff"), "docs/banner-light.svg": banner("#d8efff", "#0b4a73"),
  "docs/README.md": "# Guides\n",
  "docs/guides/limits.md": "# Limits\n\nEach key can make 100 requests a minute.\n",
  "scripts/seed.py": CODE, "src/auth.rs": CODE, "src/limit.rs": LIMIT, "src/main.rs": CODE, "src/rate.rs": CODE,
  "src/router.rs": `use crate::auth::ApiKey;
use crate::limit::Limits;
use crate::reject::Reject;

pub struct Guard<S> {
    limits: Limits,
    inner: S,
}

impl<S> Guard<S> {
    pub fn new(inner: S, limits: Limits) -> Self {
        Self { limits, inner }
    }
}

impl<S: Service> Service for Guard<S> {
    type Error = Reject;

    async fn call(&self, req: Request) -> Reply {
        let key = ApiKey::of(&req)?;
        match self.limits.take(&key, now()) {
            Ok(()) => self.inner.call(req).await,
            Err(wait) => Err(Reject::too_many(wait)),
        }
    }
}
`,
  "target/debug/api": "", "tests/limits.rs": TESTS, ".env": "", ".gitignore": "/target\n",
  "Cargo.toml": '[package]\nname = "api"\nversion = "1.4.0"\nedition = "2024"\n', "README.md": README, "requests.png": "",
};

const COMMITS = [
  { id: "1c9c4a40ce9fa069b997f55db98b44e06572169e", title: "Read the key once", author: "Sam", at: hours(2), changed: { files: 1, added: 4, removed: 9 } },
  { id: "e07b31d5a92f4c8eb6d3107f5a9c2e84d1b6f730", title: "Limit each key to 100 requests a minute", author: "Sam", at: hours(0.2), changed: { files: 4, added: 86, removed: 3 } },
];
function hours(ago: number) {
  return new Date(Date.now() - ago * 3_600_000).toISOString();
}

/** What `name` is in the project of the scenes. */
function named(name: string, current: string, branches: string[]): Servo.Named[] {
  const thing = ((): Servo.NamedThing | null => {
    const own = name.replace(/^\/Users\/sam\/api\//, "");
    const found = Object.keys(TEXTS).filter((it) => it === own || it.endsWith(`/${own}`));
    if (found.length === 1) return { is: "file", path: found[0]! };
    const path = own.replace(/\/$/, "");
    if (Object.keys(TEXTS).some((it) => it.startsWith(`${path}/`))) return { is: "folder", path };
    const commit = COMMITS.find((it) => name.length >= 7 && it.id.startsWith(name));
    if (commit) return { is: "commit", ...commit };
    const isHere = name === current;
    if (!isHere && !branches.includes(name)) return null;
    return { is: "branch", title: isHere ? COMMITS[1]!.title : "Retry a webhook that failed", at: hours(isHere ? 0.2 : 70), current: isHere, local: name !== "webhook-retries", pushed: name !== "csv-export" };
  })();
  return thing ? [{ name, thing }] : [];
}

/** Answers for the calls about a project's files and branches. */
export function tree(branch: string | null, isLinked: boolean, isMeanwhile = false) {
  let current = branch ?? "main";
  const branches = new Map([["main", "2 hours ago"], ["rate-limiter", "8 minutes ago"], ["csv-export", "yesterday"], ["webhook-retries", "3 days ago"]]);
  const now = (): Servo.Branches => ({
    root: "/Users/sam/api", repository: true, linked: isLinked, current, changed: 3,
    branches: [...branches].filter(([name]) => name !== current).map(([name, age]) => ({ name, age, remote: name === "webhook-retries" })),
    worktrees: [{ path: "/Users/sam/.servo/worktrees/rate-limit", branch: "rate-limit" }, { path: "/Users/sam/.servo/worktrees/api-7", branch: null }],
  });
  return (method: string, params: { path?: string; branch?: string; text?: string; ignored?: boolean; sha256?: string; names?: string[] }): object | null => {
    switch (method) {
      case "workspaces.branches": return now();
      case "workspaces.switch":
        current = params.branch!;
        if (!branches.has(current)) branches.set(current, "now");
        return now();
      case "sessions.move_to_worktree":
        return { root: "/Users/sam/.servo/worktrees/api-1", cwd: "/Users/sam/.servo/worktrees/api-1", branch: "servo/rate-limiter", notes: [] } satisfies Servo.MovedToWorktree;
      case "workspaces.named": return { root: "/Users/sam/api", found: (params.names ?? []).flatMap((name) => named(name, current, [...branches.keys()])) } satisfies Servo.FoundNamed;
      case "files.watch": return {};
      case "files.list": {
        const top = params.path ? `${params.path}/` : "";
        const names = Object.keys(TEXTS).filter((it) => it.startsWith(top)).map((it) => it.slice(top.length).split("/"));
        const entries = new Map<string, Servo.FileEntry>();
        for (const [name, ...rest] of names)
          entries.set(name!, { name: name!, kind: rest.length ? "folder" : "file", ignored: name === "target", denied: name === ".env" });
        return { entries: [...entries.values()] } satisfies Servo.FileList;
      }
      case "files.find": {
        const { text = "", ignored = false } = params;
        const nameOf = (path: string) => path.slice(path.lastIndexOf("/") + 1);
        const found = Object.keys(TEXTS).filter((it) => it !== ".env" && it.toLowerCase().includes(text.toLowerCase()));
        const rank = (path: string) => [0, 1][nameOf(path).toLowerCase().indexOf(text.toLowerCase())] ?? 2;
        const paths = found.filter((it) => ignored || !it.startsWith("target/")).sort((a, b) => rank(a) - rank(b));
        return { paths, ignored: paths.filter((it) => it.startsWith("target/")) } satisfies Servo.FoundFiles;
      }
      case "files.read": {
        const path = params.path!;
        if (path.endsWith(".png")) return { bytes: CHART.length, kind: "picture", media_type: "image/svg+xml", data_b64: btoa(CHART), sha256: path } satisfies Servo.FileContent;
        const text = TEXTS[path];
        if (text === undefined) throw new Error(`there is no ${path}`);
        return { bytes: text.length, kind: "text", text, sha256: text } satisfies Servo.FileContent;
      }
      case "files.write": {
        const { path = "", text = "", sha256 } = params;
        // With `meanwhile`, Servo changed the file that the owner saves first.
        if (isMeanwhile) {
          isMeanwhile = false;
          TEXTS[path] = `${TEXTS[path]!.replace("{ limits, inner }", "{ inner, limits }")}\n// The limits come from the plan.\npub mod plan;\n`;
        }
        if (sha256 !== TEXTS[path]) throw new Problem(`${path} changed since it was read`, undefined, "changed");
        TEXTS[path] = text;
        return { sha256: text } satisfies Servo.WrittenFile;
      }
      default: return null;
    }
  };
}
