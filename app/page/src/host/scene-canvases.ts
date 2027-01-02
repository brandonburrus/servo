import type * as Servo from "servo-protocol";

/** The canvases of the design, for the scenes. `?canvas=` names what is there: `page`, `errors` for one that has some, `sites` for one that wants to load something, or `both`. */

const PAGE = `<!doctype html><html><head><meta charset="utf-8"><title>Slow requests</title><style>
:root{color-scheme:light dark}body{margin:0;padding:24px;font:14px/20px system-ui;color:light-dark(#1b1b1f,#ececf1)}h1{margin:0 0 4px;font-size:20px;line-height:26px}p{margin:0 0 18px;opacity:.7}
.b{display:grid;grid-template-columns:130px 1fr 60px;gap:12px;align-items:center;height:32px}.b i{height:10px;border-radius:5px;background:#5b8cff}.b span:last-child{text-align:right;font-variant-numeric:tabular-nums}
</style></head><body><h1>Slow requests</h1><p>The 95th percentile of this week</p><div id="all"></div><p><a href="https://example.com/dashboards/requests?week=52">The dashboard</a></p><script>
const rows=[["/refunds",1840],["/orders/:id",1220],["/search",910],["/invoices",640],["/login",210]];
document.getElementById("all").innerHTML=rows.map(([name,ms])=>'<div class="b"><span>'+name+'</span><i style="width:'+ms/18.4+'%"></i><span>'+ms+' ms</span></div>').join("");
</script></body></html>`;
const WRONG = PAGE.replace("</body>", `<script>console.error("No data for /webhooks");console.error("No data for /webhooks");rows.find(it=>it[0]==="/export")[1]</script></body>`);
const FAR = `<link rel="stylesheet" href="https://fonts.scene.example/a.css"><script src="https://cdn.scene.example/chart.js"></script><script>fetch("https://cdn.scene.example/rows.json").catch(() => {})</script></body>`;

const SLOW: Servo.CanvasFacts = { name: "slow-requests", title: "Slow requests", kind: "page", version: 2, is_open: true, icon: "chart-column" };
const OTHERS: Servo.CanvasFacts[] = [
  { name: "layouts", title: "Three layouts", kind: "page", version: 1, is_open: false },
  { name: "board", title: "Release board", kind: "plugin", version: 1, is_open: false, about: "What goes into the next release" },
];

export function canvases(at: URLSearchParams, tell: (method: string, params: unknown) => void) {
  const shown = at.get("canvas");
  let all = [SLOW, ...OTHERS];
  const change = (name: string | undefined, is_open: boolean) => {
    all = all.map((it) => (it.name === name ? { ...it, is_open } : it));
    queueMicrotask(() => tell("canvas.changed", { canvases: all } satisfies Servo.Canvases));
    return {};
  };
  return {
    /** The line that the conversation has for the one that the model showed. */
    note: (order: number): Servo.Block[] => (shown
      ? [{ id: "canvas", order, kind: "note", about: "other", text: "Canvas: Slow requests", canvas: { name: "slow-requests", title: "Slow requests", version: 2 } } as Servo.Block]
      : []),
    answer(method: string, { name, icon, site }: { name?: string; icon?: string; site?: string }) {
      if (!shown) return method === "session.canvas.list" ? { canvases: [] } satisfies Servo.Canvases : null;
      switch (method) {
        case "session.canvas.list": return { canvases: all } satisfies Servo.Canvases;
        case "session.canvas.get": return { version: 2, html: (shown === "errors" || shown === "both" ? WRONG : PAGE).replace("</body>", shown === "sites" || shown === "both" ? FAR : "</body>"), sites: all.find((it) => it.name === name)?.sites ?? [] } satisfies Servo.CanvasPage;
        case "session.canvas.open": return change(name, true);
        case "session.canvas.close": return change(name, false);
        case "session.canvas.allow": {
          all = all.map((it) => (it.name === name ? { ...it, sites: [...(it.sites ?? []), site!] } : it));
          queueMicrotask(() => tell("canvas.changed", { canvases: all } satisfies Servo.Canvases));
          return {};
        }
        case "session.canvas.set_icon": {
          all = all.map((it) => (it.name === name ? { ...it, icon: icon ?? null, has_own_icon: !!icon } : it));
          queueMicrotask(() => tell("canvas.changed", { canvases: all } satisfies Servo.Canvases));
          return {};
        }
        case "session.canvas.offer": case "session.canvas.keep": case "session.canvas.keep_drawing": return {};
        default: return null;
      }
    },
  };
}
