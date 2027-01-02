/** What the files of the mock hold. It is not in the app. */
export const PEAKS: { after: number[]; before: number[] } = {"after": [0.444, 0.435, 0.397, 0.364, 0.331, 0.305, 0.483, 0.507, 0.465, 0.424, 0.39, 0.358, 0.484, 0.601, 0.546, 0.521, 0.465, 0.432, 0.506, 0.726, 0.692, 0.654, 0.625, 0.597, 0.566, 0.536, 0.51, 0.488, 0.467, 0.445, 0.423, 0.402, 0.384, 0.369, 0.353, 0.336, 0.321, 0.305, 0.294, 0.282, 0.268, 0.257, 0.245, 0.236, 0.226, 0.216, 0.206, 0.198, 0.19, 0.182, 0.174, 0.364, 0.369, 0.335, 0.305, 0.373, 0.469, 0.429, 0.402, 0.354, 0.615, 0.609, 0.578, 0.557, 0.528, 0.502, 0.486, 0.462, 0.439, 0.423, 0.401, 0.389, 0.373, 0.354, 0.343, 0.33, 0.314, 0.302, 0.291, 0.28, 0.27, 0.258, 0.248, 0.24, 0.23, 0.221, 0.212, 0.205, 0.198, 0.189, 0.182, 0.176, 0.169, 0.559, 0.737, 0.7, 0.664, 0.641, 0.618, 0.597, 0.565, 0.542, 0.524, 0.501, 0.488, 0.46, 0.439, 0.427, 0.409, 0.395, 0.378, 0.359, 0.353, 0.332, 0.323, 0.309, 0.296, 0.288, 0.271, 0.268, 0.254, 0.244, 0.234, 0.225, 0.219, 0.209, 0.201, 0.194, 0.187, 0.18, 0.174, 0.166, 0.161, 0.155, 0.149, 0.143, 0.139, 0.133, 0.129, 0.122, 0.119, 0.115, 0.111, 0.107, 0.102, 0.1, 0.096, 0.092, 0.089, 0.086, 0.084, 0.08, 0.077, 0.075, 0.072, 0.069, 0.067, 0.065, 0.063, 0.06], "before": [1.068, 1.266, 1.208, 1.138, 1.059, 0.994, 0.948, 0.875, 0.841, 0.795, 0.743, 0.69, 0.662, 0.616, 0.581, 0.555, 0.522, 0.483, 0.458, 0.433, 0.405, 0.386, 0.364, 0.34, 0.317, 0.303, 0.281, 0.269, 0.254, 0.238, 0.222, 0.211, 0.197, 0.668, 1.198, 1.116, 1.073, 1.011, 0.944, 0.884, 0.842, 0.775, 0.744, 0.706, 0.663, 0.614, 0.587, 0.548, 0.513, 0.493, 0.463, 0.432, 0.405, 0.385, 0.358, 0.343, 0.324, 0.303, 0.282, 0.269, 0.249, 0.238, 0.226, 0.212, 0.197, 0.187, 0.249, 1.148, 1.154, 1.066, 1.027, 0.97, 0.907, 0.846, 0.806, 0.747, 0.708, 0.677, 0.636, 0.589, 0.56, 0.528, 0.491, 0.471, 0.444, 0.416, 0.386, 0.37, 0.343, 0.327, 0.31, 0.291, 0.271, 0.257, 0.239, 0.227, 0.217, 0.204, 0.189, 0.179, 0.169, 0.156, 0.151, 0.142, 0.133, 0.124, 0.119, 0.11, 0.104, 0.099, 0.093, 0.086, 0.082, 0.077, 0.073, 0.069, 0.065, 0.061, 0.057, 0.054, 0.05, 0.048, 0.046, 0.043, 0.04, 0.038, 0.035, 0.033, 0.032, 0.03, 0.028, 0.026, 0.025, 0.023, 0.022, 0.021, 0.019, 0.018, 0.017, 0.016, 0.015, 0.015, 0.014, 0.013, 0.012, 0.011, 0.011, 0.01, 0.01, 0.009, 0.008, 0.008, 0.007, 0.007, 0.007, 0.006, 0.006, 0.006, 0.005, 0.005]};

export type View =
  | { is: "pdf"; size: string; title: string; pages: string[] }
  | { is: "picture"; url: string; width: number; height: number; kind: string; size: string; isClear?: boolean; code?: string }
  | { is: "audio"; url: string; peaks: number[]; facts: string[] }
  | { is: "video"; facts: string[] }
  | { is: "table"; size: string; head: string[]; rows: string[][] }
  | { is: "notebook"; size: string }
  | { is: "database"; size: string; tables: { name: string; head: string[]; rows: string[][] }[] }
  | { is: "font"; facts: string[] }
  | { is: "archive"; size: string; files: [path: string, size: string][] }
  | { is: "other"; kind: string; size: string };

let seed = 7;
const next = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
const pick = <T,>(all: readonly T[]) => all[Math.floor(next() * all.length)]!;
const two = (n: number) => String(n).padStart(2, "0");
const TEAMS = ["Harbor Books", "Northwind, Oslo", "Lumen Labs", "Pine & Co", "Atlas Freight", "Mirador", "Quill Press", "Teal Dental", "Orchard Market", "Kestrel Air", "Bluebird Tours", "Granite Gym"];
const PLANS = ["Free", "Team", "Team", "Business"] as const;
export const HEAD = ["key", "customer", "plan", "requests", "turned_away", "p95_ms", "last_seen"];
export const USAGE: string[][] = Array.from({ length: 240 }, (_, n) => {
  const plan = pick(PLANS);
  const requests = Math.round((plan === "Business" ? 90_000 : plan === "Team" ? 22_000 : 1_800) * (0.3 + next() * 1.6));
  const away = next() < 0.55 ? 0 : Math.round(requests * next() * 0.04);
  return [`key_${(0x4a10 + n * 7919).toString(16)}`, TEAMS[(n * 5) % TEAMS.length]!, plan, String(requests), String(away), String(Math.round(38 + next() * 90)), `2026-12-${two(18 + Math.floor(next() * 13))}`];
});
const csv = (it: string[]) => it.map((one) => (/[",]/.test(one) ? `"${one.replaceAll('"', '""')}"` : one)).join(",");
export const USAGE_TEXT = `${[HEAD, ...USAGE].map(csv).join("\n")}\n`;

const PAGES = [
  `<h1>Rate limits for the public API</h1><p class="by">Proposal, 14 December 2026</p>
<h2>What changes</h2><p>Each key gets 100 requests a minute. A request over the limit is answered with <code>429</code>, and <code>Retry-After</code> says how long to wait. Nobody loses their key, and the next request that has room goes through.</p>
<h2>Why now</h2><p>On 3 December one customer's import took every worker for 41 minutes. The other 239 keys saw answers that took more than four seconds, and 12 of them wrote to support.</p>
<figure><svg viewBox="0 0 420 130"><g fill="#4f86b5">${[18, 24, 21, 30, 26, 34, 120, 126, 118, 96, 36, 28, 24, 30].map((y, n) => `<rect x="${n * 30 + 4}" y="${128 - y}" width="20" height="${y}" rx="3"${y > 90 ? ' fill="#c2452d"' : ""}/>`).join("")}</g></svg><figcaption>Requests each ten minutes on 3 December</figcaption></figure>
<p>A limit for each key keeps one import from taking the room of everybody else.</p>`,
  `<h2>How it counts</h2><p>A key has a bucket that holds 100 requests and refills steadily, by 1.67 each second. A short burst passes, and a long one slows to the rate of the refill.</p>
<table><tr><th>Plan<th>Each minute<th>Burst<tr><td>Free<td>20<td>20<tr><td>Team<td>100<td>100<tr><td>Business<td>600<td>1,000</table>
<h2>What a caller sees</h2><pre>HTTP/1.1 429 Too Many Requests\nRetry-After: 3\nX-RateLimit-Limit: 100\nX-RateLimit-Remaining: 0</pre>
<p>The body names the limit and links to the page that explains it, so that a person who reads a log knows what happened.</p>
<h2>What is not counted</h2><p>Webhooks that we send, requests to <code>/health</code>, and answers that failed on our side.</p>`,
  `<h2>Rolling it out</h2><ol><li>Count for a week without turning anybody away, and write down who would have been.</li><li>Write to each of those customers with their numbers.</li><li>Turn the limit on for new keys.</li><li>Turn it on for everybody two weeks later.</li></ol>
<h2>What can go wrong</h2><p>Each server counts for itself, so a key that talks to three servers can get up to three times its limit. That is fine for now: the limit protects the workers, and each server has its own.</p>
<p>A clock that jumps could fill a bucket at once. The counter reads a clock that only goes forward.</p>`,
  `<h2>Open questions</h2><p>Should a customer see how close they are to the limit in the dashboard? It costs a day, and would have saved most of the 12 messages to support.</p>
<h2>Decision</h2><p>Approved on 16 December. Free keys start with 20 requests a minute, and we look at the numbers again in February.</p>`,
];

const KEYS = USAGE.slice(0, 60).map((it, n) => [String(n + 1), it[0]!, it[1]!, it[2]!, `2026-${two(1 + (n % 11))}-${two(1 + ((n * 7) % 27))}`, n % 17 === 4 ? "1" : "0"]);
const PATHS = ["/v1/invoices", "/v1/keys", "/v1/webhooks", "/v1/members", "/v1/usage"];
const LOG = Array.from({ length: 200 }, (_, n) => [String(88_410 + n), String(1 + Math.floor(next() * 60)), pick(["GET", "GET", "POST", "DELETE"]), pick(PATHS), pick(["200", "200", "200", "201", "429", "404"]), String(Math.round(9 + next() * 80)), `2026-12-30 09:${two(Math.floor(n / 4) % 60)}:${two((n * 15) % 60)}`]);

export const VIEWS: Record<string, View> = {
  "docs/rate-limits.pdf": { is: "pdf", size: "184 KB", title: "Rate limits for the public API", pages: PAGES },
  "assets/dashboard.png": { is: "picture", url: "mock/dash-1.png", width: 1280, height: 800, kind: "PNG", size: "57 KB" },
  "assets/logo.svg": { is: "picture", url: "mock/logo.svg", width: 512, height: 512, kind: "SVG", size: "8 KB", isClear: true },
  "assets/ready.mp3": { is: "audio", url: "mock/after.mp3", peaks: PEAKS.after, facts: ["MP3", "96 kbps", "44.1 kHz, mono", "87 KB"] },
  "assets/demo.mp4": { is: "video", facts: ["960 × 600", "10 frames a second", "No sound", "MP4", "31 KB"] },
  "assets/Geist.ttf": { is: "font", facts: ["Geist, Regular", "TrueType", "126 KB"] },
  "data/usage.csv": { is: "table", size: "14 KB", head: HEAD, rows: USAGE },
  "data/latency.ipynb": { is: "notebook", size: "41 KB" },
  "data/dev.db": {
    is: "database", size: "1.2 MB", tables: [
      { name: "keys", head: ["id", "key", "customer", "plan", "created", "blocked"], rows: KEYS },
      { name: "requests", head: ["id", "key_id", "method", "path", "status", "ms", "at"], rows: LOG },
      { name: "plans", head: ["name", "each_minute", "burst"], rows: [["Free", "20", "20"], ["Team", "100", "100"], ["Business", "600", "1000"]] },
    ],
  },
  "data/export.zip": { is: "archive", size: "2.1 MB", files: [["invoices/2026-10.csv", "610 KB"], ["invoices/2026-11.csv", "702 KB"], ["invoices/2026-12.csv", "655 KB"], ["invoices/summary.pdf", "96 KB"], ["logo.png", "48 KB"], ["README.md", "2 KB"]] },
  "data/spam.onnx": { is: "other", kind: "ONNX model", size: "48.2 MB" },
};

/** What the session changed among them. */
export const BEFORE: Record<string, View> = {
  "assets/dashboard.png": { is: "picture", url: "mock/dash-0.png", width: 1280, height: 800, kind: "PNG", size: "52 KB" },
  "assets/ready.mp3": { is: "audio", url: "mock/before.mp3", peaks: PEAKS.before, facts: ["MP3", "96 kbps", "44.1 kHz, mono", "29 KB"] },
};
export type RowChange = { is: "same" | "new" | "gone" | "other"; n: number; cells: (string | [before: string, after: string])[] } | { is: "gap"; rows: number };
const row = (n: number): string[] => USAGE[n - 2]!;
export const CHANGED_ROWS: RowChange[] = [
  { is: "same", n: 2, cells: row(2) },
  { is: "other", n: 3, cells: row(3).map((it, at) => (at === 2 ? ["Free", "Team"] : at === 3 ? ["1904", it] : it)) },
  { is: "same", n: 4, cells: row(4) },
  { is: "gap", rows: 86 },
  { is: "same", n: 91, cells: row(91) },
  { is: "gone", n: 92, cells: ["key_0000", "Test account", "Free", "12", "0", "51", "2026-11-02"] },
  { is: "other", n: 92, cells: row(92).map((it, at) => (at === 4 ? ["0", it === "0" ? "318" : it] : at === 6 ? ["2026-12-02", it] : it)) },
  { is: "gap", rows: 147 },
  { is: "new", n: 240, cells: row(240) },
  { is: "new", n: 241, cells: row(241) },
];

export const CELLS: ({ md: string } | { n: number; code: string; out?: "text" | "table" | "chart" })[] = [
  { md: "# How slow are the slowest requests?\n\nReads `usage.csv` and compares the plans. **Business** keys send the most, so they should not be slower than the others." },
  { n: 1, code: 'import pandas as pd\n\nusage = pd.read_csv("usage.csv")\nlen(usage), usage.requests.sum()', out: "text" },
  { n: 2, code: 'by_plan = usage.groupby("plan").agg(keys=("key", "count"), p95=("p95_ms", "median"))\nby_plan', out: "table" },
  { n: 3, code: 'ax = by_plan.p95.plot.barh(title="Median p95 in milliseconds")', out: "chart" },
  { md: "The plans are within a few milliseconds of each other, so the limit does not need to differ for speed." },
];
