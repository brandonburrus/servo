import type * as Servo from "servo-protocol";
import { Problem } from "../model/server";

export const CODE = `/// How many requests a key has left.
pub struct Bucket {
    left: f64,
    filled: Instant,
}

impl Bucket {
    /// Take one, or say how long to wait for it.
    pub fn take(&mut self, now: Instant) -> Result<(), Duration> {
        self.refill(now);
        if self.left >= 1.0 {
            self.left -= 1.0;
            return Ok(());
        }
        Err(Duration::from_secs_f64((1.0 - self.left) / RATE))
    }
}
`;

export const CHART = `<svg xmlns="http://www.w3.org/2000/svg" width="960" height="528" viewBox="0 0 240 132"><rect width="240" height="132" fill="#f4f7fa"/>
<rect x="14" y="13" width="82" height="6" rx="3" fill="#8fa1b1"/><path d="M14 114H226" stroke="#c4d0da" stroke-width="1.5"/>
<g fill="#9db4c8"><rect x="20" y="102" width="22" height="12" rx="2"/><rect x="56" y="97" width="22" height="17" rx="2"/><rect x="92" y="105" width="22" height="9" rx="2"/>
<rect x="164" y="100" width="22" height="14" rx="2"/><rect x="200" y="106" width="22" height="8" rx="2"/></g><rect x="128" y="30" width="22" height="84" rx="2" fill="#c2452d"/></svg>`;

const PATHS = [
  "src/ratelimit.rs", "src/limit.rs", "src/main.rs", "src/api.rs", "src/requests.rs", "src/", "tests/ratelimit.rs", "docs/limits.md", "requests.png", "Cargo.toml",
  "web/routes.ts", "web/README.md", ".github/workflows/release.yml", "docs/",
];
/** What an older Servo offers too: the resources of an MCP server, some of them by one name. */
const RESOURCES = ["Repository", "Branch", "Commit"].map((label) => ({ value: "github:repo://", label, detail: "github" }));
const AGENTS = [["review", "Reviews a change and says what is wrong"], ["research", "Reads the code and reports back"]] as const;
const NUMBERS = [
  ["214", "Limit requests for each API key", "PR", "open"], ["209", "Retry failed webhooks for longer", "merged PR", "merged"],
  ["211", "Read the config again without a restart", "draft PR", "draft"], ["398", "One client can take all the workers", "issue", "open"],
  ["377", "Webhooks give up too early", "closed issue", "completed"],
] as const;

/** The sessions of `scene-data.ts` that another one can name. */
const SESSIONS = [
  ["Rate limiter", "working", "api", "rate"], ["Nightly import", "saved", "api", "night"], ["Fix flaky login test", "saved", "api", "login"],
  ["Export invoices as CSV", "needs the user", "billing", "bill"], ["Dependency update", "working", "web", "deps"], ["Docs cleanup", "saved", "docs", "docs"],
] as const;

/** What a stand-in for Servo says of the files, agents, and issues that a message can name. */
const LIMITS = `# Limits

Each key can make **100 requests** a minute.

## Over the limit

The answer is \`429\`, with \`Retry-After\` in seconds.

- Wait that long, then try again.
- A new key doesn't help.

## More

Ask for a higher limit in Settings.
`;
export function files(method: string, params: Record<string, unknown>): object | null {
  const typed = String(params.typed ?? params.text ?? "").toLowerCase();
  switch (method) {
    case "files.attach": {
      const path = String(params.path);
      if (PATHS.includes(path) && path.endsWith("/")) throw new Problem(`${path} is a folder`, undefined, "invalid");
      if (!PATHS.includes(path)) throw new Error(`there is no ${path}`);
      const picture = { bytes: 48_213, kind: "picture", media_type: "image/svg+xml", data_b64: btoa(CHART) } as const;
      const content: Servo.FileContent = path.endsWith(".png") ? picture : path.endsWith(".md") ? { bytes: LIMITS.length, kind: "text", text: LIMITS } : { bytes: CODE.length, kind: "text", text: CODE };
      return { name: path.split("/").at(-1)!, path, content } satisfies Servo.FileToAttach;
    }
    case "sessions.blob": {
      // The one after is another color, so that a line between the two can be seen.
      const svg = params.blob === "shown-after" ? CHART.replace('fill="#f4f7fa"', 'fill="#dbeefb"') : CHART;
      return { data_b64: btoa(svg), bytes: svg.length } satisfies Servo.BlobPart;
    }
    case "files.find": return { paths: PATHS.filter((it) => it.toLowerCase().includes(typed)) } satisfies Servo.FoundFiles;
    case "workspaces.references":
    case "session.complete":
      if (params.kind === "file") {
        const agents = AGENTS.filter(([name]) => name.startsWith(typed)).map(([value, detail]) => ({ value, detail, kind: "agent" }) as const);
        return { rows: [...agents, ...RESOURCES.filter((it) => it.value.includes(typed)), ...PATHS.filter((it) => it.toLowerCase().includes(typed)).map((value) => ({ value }))] } satisfies Servo.Completions;
      }
      if (params.kind === "session") {
        const all = SESSIONS.filter(([title]) => title.toLowerCase().includes(typed.replace(/"/g, "")));
        const rows = all.filter((it) => params.all || it[2] === "api")
          .map(([title, state, project, short]) => ({ value: `"${title}"`, label: `"${title}"`, detail: [...(params.all ? [project] : []), state, short].join(" · ") }));
        return { rows: [...rows, ...(params.all || rows.length === all.length ? [] : [{ value: "", detail: `${all.length - rows.length} more`, kind: "elsewhere" } as const])] } satisfies Servo.Completions;
      }
      if (params.kind === "arguments") return null;
      return { rows: NUMBERS.map(([value, title, detail, state]) => ({ value, label: `#${value}: ${title}`, detail, state })) } satisfies Servo.Completions;
    default: return null;
  }
}

export const LIMIT = `//! Limits how often one key can call.

use std::time::{Duration, Instant};

use dashmap::DashMap;

use crate::auth::ApiKey;
use crate::rate::{Bucket, Rate};

/// One bucket for each key. A bucket
/// refills steadily, so a burst ends early.
pub struct Limits {
    buckets: DashMap<ApiKey, Bucket>,
    rate: Rate,
}

impl Limits {
    /// Takes one request, or says how long to wait.
    pub fn take(&self, key: &ApiKey, now: Instant)
        -> Result<(), Duration>
    {
        let mut b = self.buckets
            .entry(key.clone())
            .or_insert_with(|| self.rate.full(now));
        b.refill(self.rate, now);
        b.take_one()
    }
}`;
