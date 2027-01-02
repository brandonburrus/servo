/** Files of other kinds than text, which the project of the scenes has with `?media`. */
import type * as Servo from "servo-protocol";
import { sizeIn } from "../model/picture-size";

const urls = import.meta.glob<string>("./samples/*", { query: "?url", import: "default", eager: true });
const at = (name: string) => urls[`./samples/${name}`]!;
const isOn = new URLSearchParams(location.search).has("media");
// Chromium without codecs of its own, as tests have it, plays only the other one.
const plays = isOn && !!document.createElement("video").canPlayType('video/mp4; codecs="avc1.42E01E"');

const ENV = "# The keys of the shop\nSTRIPE_KEY=sk_test_sample_value\nDATABASE_URL=\"postgres://shop:hunter2@db/shop\"\nDEBUG=true\n";
const CONFIG = `${JSON.stringify({ name: "api", limits: { free: { rate: 20, burst: 20 }, team: { rate: 100, burst: 100 }, business: { rate: 600, burst: 1000 } }, regions: ["eu-west", "us-east"], webhooks: { retries: 5, signed: true } }, null, 2)}\n`;
const texts: Record<string, string> = {
  "config/limits.json": CONFIG, "config/deploy.yaml": "name: api\nreplicas: 3\nregions:\n  - eu-west\n  - us-east\nhealth:\n  path: /health\n  every: 10s\n", "config/keys.env": ENV,
};
const SAMPLES: Record<string, string> = !isOn ? {} : {
  "docs/rate-limits.pdf": at("limits.pdf"), "assets/dashboard.png": at("dashboard.png"), "assets/logo.svg": at("logo.svg"), "assets/ready.mp3": at("ready.mp3"),
  "assets/demo.mp4": at(plays ? "demo.mp4" : "demo.webm"), "assets/Geist.ttf": new URL("fonts/Geist-Regular.ttf", document.baseURI).href,
  "data/usage.csv": at("usage.csv"), "data/latency.ipynb": at("latency.ipynb"), "data/dev.db": at("dev.db"), "data/export.zip": at("export.zip"), "data/spam.onnx": "",
};
const BEFORE: Record<string, string> = { "assets/dashboard.png": at("dashboard-before.png"), "assets/ready.mp3": at("ready-before.mp3"), "data/usage.csv": at("usage-before.csv") };
export const SAMPLE_PATHS = isOn ? [...Object.keys(SAMPLES), ...Object.keys(texts)] : [];

const read = new Map<string, Promise<Uint8Array>>();
function bytesAt(url: string): Promise<Uint8Array> {
  let it = read.get(url);
  if (!it) read.set(url, (it = url ? fetch(url).then(async (one) => new Uint8Array(await one.arrayBuffer())) : Promise.resolve(new Uint8Array(48_200))));
  return it;
}
const base64 = (it: Uint8Array) => {
  let text = "";
  for (let n = 0; n < it.length; n += 8192) text += String.fromCharCode(...it.subarray(n, n + 8192));
  return btoa(text);
};
/** As much as Servo hands out at once. */
const MOST = 2 * 1024 * 1024;

/** What Servo says of one of them. Nothing for any other file. */
export function sample(method: string, params: object): Promise<object> | object | null {
  if (!isOn) return null;
  const { path = "", offset = 0, limit, side, file, set } = params as { path?: string; offset?: number; limit?: number; side?: Servo.ChangeSide; file?: Servo.ChangedFile; set?: Servo.ChangeSet };
  switch (method) {
    case "files.read": {
      if (Object.hasOwn(texts, path)) return { bytes: texts[path]!.length, kind: "text", text: texts[path]!, sha256: path } satisfies Servo.FileContent;
      if (!Object.hasOwn(SAMPLES, path)) return null;
      return bytesAt(SAMPLES[path]!).then((it): Servo.FileContent => {
        if (/\.(?:csv|svg|ipynb)$/.test(path)) return { bytes: it.length, kind: "text", text: new TextDecoder().decode(it), sha256: path };
        return sizeIn(it) ? { bytes: it.length, kind: "picture", media_type: "image/png", data_b64: base64(it), sha256: path } : { bytes: it.length, kind: "other" };
      });
    }
    case "files.part":
      return bytesAt(SAMPLES[path]!).then((it): Servo.FilePart => ({ data_b64: base64(it.subarray(offset, offset + Math.min(limit ?? MOST, MOST))), bytes: it.length, version: "1" }));
    case "changes.content": case "session.changes.content": case "workspaces.file_content": {
      const own = (file ?? set!.files[0]!).path;
      return bytesAt((side === "before" ? BEFORE : SAMPLES)[own]!).then((it): Servo.BlobPart => ({ data_b64: base64(it.subarray(offset, offset + MOST)), bytes: it.length, ...(offset + MOST < it.length ? { next: offset + MOST } : {}) }));
    }
    default: return null;
  }
}

const minutes = (n: number) => Date.now() - n * 60_000;
/** Those that the session changed. */
export const SAMPLE_CHANGES: (Servo.ChangedFile & { hunks: Servo.Hunk[] })[] = !isOn ? [] : [
  { path: "assets/dashboard.png", status: "modified", content: ["a", "b"], sizes: [52_240, 56_814], causes: [{ at_ms: minutes(2), label: "Draw the dashboard again", call: "m1" }], hunks: [] },
  { path: "assets/ready.mp3", status: "modified", content: ["c", "d"], sizes: [29_511, 87_189], causes: [{ at_ms: minutes(3), label: "Make a longer sound", call: "m2" }], hunks: [] },
  {
    path: "config/keys.env", status: "modified", content: ["g", "h"], sizes: [120, 121], counts: { added: 1, removed: 1 }, causes: [{ at_ms: minutes(4), label: "Change the key of Stripe", call: "m4" }],
    hunks: [{ before: 1, after: 1, lines: [{ side: "both", text: "# The keys of the shop" }, { side: "before", text: "STRIPE_KEY=sk_test_older_value" }, { side: "after", text: "STRIPE_KEY=sk_test_sample_value" }, { side: "both", text: "DEBUG=true" }] }],
  },
  {
    path: "data/usage.csv", status: "modified", content: ["e", "f"], sizes: [12_417, 12_469], counts: { added: 4, removed: 3 }, causes: [{ at_ms: minutes(4), label: "Count this week’s requests", call: "m3" }],
    hunks: [{ before: 2, after: 2, lines: [{ side: "before", text: "key_68f9,Free,1904" }, { side: "after", text: "key_68f9,Team,22410" }] }],
  },
];
