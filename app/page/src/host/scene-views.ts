import type * as Servo from "servo-protocol";
import { SCENES, type Scene, block, command, reply, row, user } from "./scene-data";

/** The views of MCP servers of the design, for the scenes. Their pages speak to the app as the standard says. */
const page = (title: string, rows: string, script = "") => `<!doctype html><html><head><meta charset="utf-8"><title>${title}</title><style>
:root{color-scheme:light dark}body{margin:0;padding:16px 18px 6px;font:14px/20px var(--font-sans,system-ui);color:var(--color-text-primary)}h1{margin:0 0 10px;font-size:17px;line-height:24px}
article{position:relative;padding:11px 0;border-top:1px solid var(--color-border-primary)}b{display:block;font-weight:600}small{font-size:13px;color:var(--color-text-secondary)}em{position:absolute;right:0;top:11px;font:600 13px/20px var(--font-sans);color:var(--color-text-warning)}
em.Done{color:var(--color-text-success)}footer{display:flex;gap:8px;margin-top:10px}button{height:32px;padding:0 14px;border:0;border-radius:7px;font:600 13px var(--font-sans);background:var(--color-background-tertiary);color:var(--color-text-primary)}button.go{background:#4f6bed;color:#fff}
</style></head><body><h1></h1>${rows}<script>
let last=0;const waits=new Map(),says=(it)=>parent.postMessage({jsonrpc:"2.0",...it},"*"),asks=(method,params)=>new Promise((done)=>{waits.set(++last,done);says({id:last,method,params})});
const looks=(it)=>{for(const[name,value]of Object.entries(it.styles?.variables??{}))document.documentElement.style.setProperty(name,value);if(it.theme)document.documentElement.style.colorScheme=it.theme};
addEventListener("message",({source,data})=>{if(source!==parent)return;if(data.id!==undefined&&!data.method){waits.get(data.id)?.(data);waits.delete(data.id)}
else if(data.method==="ui/notifications/host-context-changed")looks(data.params);else if(data.method==="ui/notifications/tool-result")document.querySelector("h1").textContent=data.params.structuredContent?.title??""});
asks("ui/initialize",{protocolVersion:"2026-01-26",appInfo:{name:"view",version:"1"},appCapabilities:{availableDisplayModes:["inline","fullscreen"]}}).then(({result})=>{looks(result.hostContext);says({method:"ui/notifications/initialized"});
new ResizeObserver(()=>says({method:"ui/notifications/size-changed",params:{height:Math.ceil(document.documentElement.getBoundingClientRect().height)}})).observe(document.documentElement)});
${script}</script></body></html>`;
const one = (name: string, about: string, more = "", mark = "") => `<article>${mark && `<em class="${mark}">${mark}</em>`}<b>${name}</b><small>${about}</small>${more}</article>`;
const ERRORS = page("Errors", one("Export fails for invoices without a due date", "ERR-214, 38 times since yesterday", '<footer><button class="go" id="fix">Mark as fixed</button><button id="look">Look into it</button></footer>', "New")
  + one("Timeout while loading exchange rates", "ERR-187, 6 times, was 21 last week") + one("Card declined, but shown as a server error", "ERR-165, 4 times, was 9 last week"),
'document.getElementById("look").onclick=()=>asks("ui/message",{role:"user",content:[{type:"text",text:"Look into ERR-214: the export fails for invoices without a due date."}]});document.getElementById("fix").onclick=()=>asks("ui/open-link",{url:"https://errors.northwind.example/ERR-214?by=sam"});');
const RELEASE = page("Release", one("Build", "1m 12s", "", "Done") + one("Tests", "3m 40s", "", "Done") + one("5% of customers", "No new errors so far", "", "4 min left") + one("Everyone", "Starts by itself after that"));

const errors: Servo.McpViewFacts = { id: "v1", server: "errors", tool: "list_errors", title: "Errors" };
const release: Servo.McpViewFacts = { id: "v2", server: "deploy", tool: "release", title: "Release" };
const shown = (it: Servo.McpViewFacts) => block("note", { about: "other", mcp_view: it }, { text: `View: ${it.title} (mcp-${it.server})` });
const START = [user("What is new in the errors since the release?"), command("List the open errors", "mcp-errors list_errors", { took_ms: 900 }), shown(errors)];
const SAYS = reply("One is new: the export fails for invoices without a due date. The other two are old, and rarer than last week.");
const scene = (blocks: Servo.Block[], more: Partial<Scene> = {}): Scene => ({
  session: "errs", blocks, cost: 1.7e11, full: 11, own: row("errs", "billing", "Look at the new errors", 0.1, "main"), ...more,
});
Object.assign(SCENES, {
  views: scene([...START, SAYS]),
  viewstwo: scene([...START, SAYS, user("Release the fix, and show me how it goes."), command("Release", "mcp-deploy release", { took_ms: 2100 }), shown(release), reply("The fix is on its way out. 5% of customers have it, and nothing new has failed there.")]),
  viewsagain: scene([...START, SAYS, user("I fixed that one. Look again?"), command("List the open errors", "mcp-errors list_errors", { took_ms: 800 }), shown({ ...errors, id: "v3" }), reply("It stopped 20 minutes ago.")]),
  viewsask: scene([...START, block("permission", {
    permission_id: "p", call_id: "c", line: `mcp-errors resolve --json '{"id":"ERR-214"}'`, view: { title: "Errors", server: "errors" },
    items: [{ kind: "command", verdict: "ask", suggested: "mcp-errors resolve *", cause: { type: "mode", mode: "manual" } }],
  }, { state: "live" })]),
} satisfies Record<string, Scene>);

/** `?pinned=` names the views above the message field, `?sites` has the first ask for a site, and `?broken` has it fail. */
export function mcpViews(at: URLSearchParams, tell: (method: string, params: unknown) => void) {
  let pinned = (at.get("pinned")?.split(",") ?? []).map((it) => (it === "release" ? release : errors));
  let isAllowed: boolean | null = null;
  return {
    answer(method: string, { id, is_pinned, is_allowed }: { id?: string; is_pinned?: boolean; is_allowed?: boolean }): object | null {
      switch (method) {
        case "session.mcp_view.list": return { pinned } satisfies Servo.McpViews;
        case "session.mcp_view.get": {
          if (at.has("broken")) throw new Error("This view is not there any more");
          return {
            html: id === "v2" ? RELEASE : ERRORS, arguments: {}, result: { content: [], structuredContent: { title: id === "v2" ? "Release 2.41.1" : "3 open errors" } },
            ...(at.has("sites") ? { sites: { connect: ["https://errors.northwind.example"], resources: [], is_allowed: isAllowed } } : {}),
          } satisfies Servo.McpViewPage;
        }
        case "session.mcp_view.sites": isAllowed = is_allowed ?? null; return {};
        case "session.mcp_view.pin": {
          const it = id === "v2" ? release : { ...errors, id: id! };
          pinned = [...pinned.filter((one) => one.tool !== it.tool), ...(is_pinned ? [it] : [])];
          queueMicrotask(() => tell("mcp_view.changed", { pinned } satisfies Servo.McpViews));
          return {};
        }
        default: return null;
      }
    },
  };
}
