/** Replies with data and formulas in them, for the scene `data`. */
const KEY = JSON.stringify({
  id: "k_81",
  owner: { name: "Mara", team: { id: 4, name: "Billing", members: ["mara", "lin", "sam"] } },
  limits: { requests: 100, per: "minute", burst: { size: 20, refill: { every_ms: 600, tokens: 1 } } },
  scopes: ["invoices:read", "invoices:write"],
  active: true,
}, null, 2);
const YAML = `apiVersion: apps/v1
kind: Deployment
metadata:
  name: gateway
  labels:
    app: gateway
spec:
  replicas: 2
  template:
    metadata:
      labels:
        app: gateway
    spec:
      containers:
        - name: gateway
          image: acme/gateway:1.4.0
          ports:
            - containerPort: 8080`;
const fence = (info: string, text: string) => `\`\`\`${info}\n${text}\n\`\`\``;
export const DATA = `This is what \`GET /keys/k_81\` answers:\n\n${fence("json", KEY)}\n\nThe deployment asks for two copies:\n\n${fence("yaml deploy/gateway.yaml", YAML)}`;
export const MATH = String.raw`A key has $b$ tokens left. Each call takes one, and they come back at a rate of $r = \frac{100}{60}$ a second. After $t$ seconds there are

$$
b(t) = \min\left(B,\; b_0 + \int_0^t r\,ds\right)
$$

With $n$ calls at once, each let through with the chance $p$, this is how likely it is that $k$ of them are:

$$
P(k) = \binom{n}{k}\, p^k (1-p)^{n-k}, \qquad p = \frac{B}{\sum_{i=1}^{n} c_i}
$$

The plan for this costs $5 or $10 a month.`;

const DIFF = `diff --git a/src/limit.rs b/src/limit.rs
--- a/src/limit.rs
+++ b/src/limit.rs
@@ -21,7 +21,9 @@ impl Limits {
         let mut b = self.buckets
             .entry(key.clone())
             .or_insert_with(|| self.rate.full(now));
-        b.take_one()
+        b.refill(self.rate, now);
+        b.take_one()
+            .ok_or_else(|| b.wait(now))
     }
 }
diff --git a/src/router.rs b/src/router.rs
--- a/src/router.rs
+++ b/src/router.rs
@@ -18,4 +18,4 @@ pub fn routes(limits: Limits) -> Router {
     Router::new()
-        .route("/invoices", get(list))
+        .route("/invoices", get(list).layer(limits))
         .route("/keys", get(keys))`;
export const PATCH = `This would close the gap. I have not changed the files yet:\n\n${fence("diff", DIFF)}\n\nTo try it against the server on your Mac:\n\n${fence("console", "$ cargo run --bin gateway -- --port 8080\n$ curl -i localhost:8080/invoices -H 'x-api-key: k_81'\nHTTP/1.1 429 Too Many Requests\nretry-after: 12")}\n\nAnd to start with an empty database:\n\n${fence("bash", "docker compose down --volumes\ndocker compose up --detach postgres")}`;
const TRACE = `Traceback (most recent call last):
  File "scripts/seed.py", line 41, in <module>
    main(load("seed.csv"))
  File "scripts/seed.py", line 27, in main
    db.execute(INSERT, rows)
  File "/usr/lib/python3.12/site-packages/psycopg/cursor.py", line 97, in execute
    raise ex.with_traceback(None)
  File "/usr/lib/python3.12/site-packages/psycopg/connection.py", line 1003, in wait
    return waiting.wait(gen, self.pgconn.socket)
  File "/usr/lib/python3.12/site-packages/psycopg/waiting.py", line 228, in wait_select
    s = gen.send(ready)
psycopg.errors.UniqueViolation: duplicate key value violates unique constraint "keys_pkey"`;
const LOG = `2026-12-29T10:02:11Z  INFO gateway: listening on 0.0.0.0:8080
2026-12-29T10:02:14Z DEBUG gateway::limits: key k_81 has 20 tokens
2026-12-29T10:02:31Z  WARN gateway::limits: key k_81 is over its limit, 12 s to wait
2026-12-29T10:02:40Z ERROR gateway::db: connection refused (localhost:5432)
2026-12-29T10:02:41Z  INFO gateway::db: trying again in 2 s`;
export const TROUBLE = `The seed script stops at a key that is there already:\n\n${fence("", TRACE)}\n\nThe server itself only misses its database:\n\n${fence("log", LOG)}`;
const CSV = `route,requests,slowest_ms,caller
/invoices,41200,840,Billing
/keys,12045,110,The website
/customers,9310,1200,"The website, the app"
/webhooks,870,96,The worker`;
const SVG = `<svg xmlns="http://www.w3.org/2000/svg" width="420" height="150" viewBox="0 0 420 150" font-family="sans-serif" font-size="13">
  <g fill="#46a3e3"><rect x="40" y="96" width="34" height="24" rx="4"/><rect x="94" y="70" width="34" height="50" rx="4"/><rect x="148" y="82" width="34" height="38" rx="4"/><rect x="202" y="42" width="34" height="78" rx="4"/><rect x="256" y="20" width="34" height="100" rx="4"/></g>
  <rect x="310" y="56" width="34" height="64" rx="4" fill="#e36764"/>
  <g fill="#8a8e93" text-anchor="middle"><text x="57" y="140">Mon</text><text x="111" y="140">Tue</text><text x="165" y="140">Wed</text><text x="219" y="140">Thu</text><text x="273" y="140">Fri</text><text x="327" y="140">Sat</text></g>
</svg>`;
const HTML = `<!doctype html>
<style>
  body { margin: 0; padding: 22px; font: 15px system-ui; background: #fff; color: #222 }
  .card { width: 320px; margin: auto; padding: 18px 20px; border: 1px solid #ddd; border-radius: 12px }
  button { margin-top: 12px; padding: 7px 14px; border: 0; border-radius: 8px; background: #0a7; color: #fff; font: inherit }
</style>
<div class="card">
  <b>Too many requests</b><br>
  Your key may call again in 12 seconds.
  <br><button>Try again</button>
</div>`;
export const PAGES = `The calls of one day:\n\n${fence("csv", CSV)}\n\nAs a drawing for the readme:\n\n${fence("svg", SVG)}\n\nAnd the page that a person sees at the limit:\n\n${fence("html", HTML)}`;

const HTTP = `POST /invoices HTTP/1.1
Host: localhost:8080
Content-Type: application/json
X-Api-Key: k_81

{"customer":"c_204","lines":[{"what":"Hosting","price":{"amount":4200,"currency":"EUR"}},{"what":"Support","price":{"amount":900,"currency":"EUR"}}],"due":"2027-01-31"}

HTTP/1.1 201 Created
Content-Type: application/json
RateLimit-Remaining: 19

{"id":"in_5512","state":"open","total":5100}

GET /invoices/in_5512 HTTP/1.1
X-Api-Key: k_81

HTTP/1.1 429 Too Many Requests
Retry-After: 12`;
const TREE = `api/
├── migrations/
│   └── 0007_limits.sql    # new, one row for each key
├── scripts/
│   └── seed.py
├── src/
│   ├── auth.rs
│   ├── limit.rs           # the buckets
│   ├── main.rs
│   └── store/
│       ├── mod.rs
│       └── postgres/
│           ├── keys.rs
│           └── limits.rs
├── Cargo.toml
└── README.md`;
export const CALLS = `The third call was one too many:\n\n${fence("http", HTTP)}\n\nThis is where everything would go:\n\n${fence("", TREE)}`;
