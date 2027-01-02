/** Replies with formats that have a look of their own, for the scene `formats`. Nothing in them is real. */
const fence = (info: string, text: string) => `\`\`\`${info}\n${text}\n\`\`\``;
const told = (...of: [string, string, string][]) => of.map(([says, info, text]) => `${says}\n\n${fence(info, text)}`).join("\n\n");

const DOT = `digraph gateway {
  rankdir=LR
  node [shape=box, style=rounded]
  client -> gateway [label="HTTPS"]
  gateway -> limiter -> redis
  gateway -> invoices
  invoices -> postgres
}`;
const PLANT = `@startuml
actor Client
Client -> Gateway: GET /invoices
Gateway -> Limiter: take(key)
alt tokens left
  Limiter --> Gateway: ok
  Gateway --> Client: 200
else none
  Gateway --> Client: 429
end
@enduml`;
const STYLED = `digraph { a [label="Draft", style=filled, fillcolor="#fde68a"]; b [label="Sent", style=filled, fillcolor="#bbf7d0"]; a -> b }`;
const WRONG = "digraph { a -> }";
export const GRAPHS = told(["A call goes through the gateway to the invoices:", "dot", DOT], ["One call, step by step:", "plantuml", PLANT], ["An invoice has two states:", "graphviz", STYLED], ["This one is not finished:", "dot", WRONG]);

const part = (it: object) => btoa(JSON.stringify(it)).replace(/=+$/, "");
const TOKEN = [part({ alg: "HS256", typ: "JWT" }), part({ sub: "user_81", name: "Mara", role: "admin", iat: 1798761600, exp: 1798765200 }), "not-a-signature"].join(".");
const PEM = `-----BEGIN PRIVATE KEY-----\n${Array.from({ length: 6 }, () => "NOT+A+KEY+".repeat(7).slice(0, 64)).join("\n")}\n-----END PRIVATE KEY-----`;
const ENV = `# The gateway reads these at its start
PORT=8080
DATABASE_URL=postgres://gateway:example@localhost/gateway
STRIPE_KEY="not-a-key"
SIGNING_KEY="first line
second line"
LOG_LEVEL=\${LEVEL}`;
export const KEYS = told(["The gateway needs these values:", "dotenv .env", ENV], ["It signs with this key:", "pem", PEM], ["A token of it:", "jwt", TOKEN]);

const JSONL = [
  { at: "2026-12-31T02:00:01Z", event: "invoice.created", id: "in_1", customer: { id: "cus_4", name: "Acme" }, lines: [{ sku: "api", amount: 1200 }, { sku: "seats", amount: 400 }] },
  { at: "2026-12-31T02:00:04Z", event: "invoice.paid", id: "in_1", customer: { id: "cus_4", name: "Acme" }, lines: [] },
  { at: "2026-12-31T02:01:00Z", event: "invoice.created", id: "in_2" },
].map((it) => JSON.stringify(it)).join("\n");
const HCL = `resource "aws_instance" "gateway" {
  ami           = "ami-0abc"
  instance_type = var.size # small
  count         = 2

  tags = {
    Name = "gateway-\${count.index}"
    Team = "billing"
  }
}`;
const NGINX = `server {
  listen 443 ssl;
  server_name api.example.com;
  location / {
    proxy_pass http://gateway:8080;
    proxy_set_header Host $host;
  }
}`;
const CRON = `# The jobs of the gateway
30 2 * * 1-5 /usr/local/bin/backup --full
*/15 * * * * /usr/local/bin/sync-invoices
0 9 1 * * /usr/local/bin/report > /var/log/report.log 2>&1
@reboot /usr/local/bin/warm-cache`;
const SYSLOG = `Dec 31 02:00:01 web-1 CRON[812]: (root) CMD (/usr/local/bin/backup)
Dec 31 02:00:04 web-1 sshd[901]: Failed password for root from 10.0.0.8 port 52144 ssh2
Dec 31 02:00:09 web-1 systemd[1]: Started Gateway.
Dec 31 02:01:12 web-1 kernel: [1204.1] warning: memory is low`;
const MAIL = `From: Mara <mara@example.com>
Subject: Your invoice
Content-Type: multipart/alternative; boundary="b1"

--b1
Content-Type: text/plain; charset=utf-8

Your invoice is ready.
--b1
Content-Type: text/html; charset=utf-8

<p>Your <b>invoice</b> is ready.</p>
--b1--`;
const CSS = `.button {
  color: #fffcf4;
  background: linear-gradient(#3b82f6, rgb(29 78 216));
  border: 1px solid navy;
}`;
export const FORMATS = told(["The events of last night:", "jsonl", JSONL], ["The machines:", "terraform main.tf", HCL], ["What stands before them:", "nginx", NGINX], ["The jobs:", "crontab", CRON], ["What the system said:", "syslog", SYSLOG], ["The mail:", "mime", MAIL], ["Its button:", "css", CSS], ["What git leaves out:", "gitignore", "# Built\n/target\n*.log\n!keep.log"]);

const PAPER = String.raw`\documentclass{article}
\usepackage{amsmath}
\title{A Short Sample}
\author{Mara}
\date{December 2026}
\begin{document}
\maketitle
\section{Introduction}
Inline math such as $E = mc^2$ works, and so do displays:
\begin{equation}
  \sum_{i=1}^{n} i = \frac{n(n+1)}{2}
\end{equation}
\begin{itemize}
  \item A first point with \textbf{bold} text
  \item A second one with \emph{stress}
\end{itemize}
\end{document}`;
const BIB = `@article{knuth1984,
  author  = {Donald E. Knuth},
  title   = {Literate Programming},
  journal = {The Computer Journal},
  year    = 1984
}`;
export const PAPERS = told(["The paper:", "latex", PAPER], ["What it names:", "bibtex", BIB]);

const MORE: [string, string][] = [
  ["rst", "Title\n=====\n\n.. note:: Read *this* first.\n\n``code`` and :ref:`more`"], ["asciidoc", "= Title\n\n== Part\n\nSome *bold* and `code`.\n\n* One\n* Two"],
  ["matlab", "function y = f(x)\n  % Doubles it\n  y = 2 * x + sin(pi);\nend"], ["wat", "(module\n  (func $add (param $a i32) (result i32)\n    local.get $a\n    i32.const 1\n    i32.add))"],
  ["solidity", "contract Box {\n  uint256 private value; // kept\n  function store(uint256 v) public { value = v; }\n}"], ["zig", "const std = @import(\"std\");\npub fn main() !void {\n    std.debug.print(\"hi\\n\", .{});\n}"],
  ["gdscript", "extends Node\n@export var speed := 4.0\nfunc _ready() -> void:\n\tprint(\"go\")"], ["ada", "procedure Hello is\nbegin\n   Put_Line (\"Hello\"); -- says it\nend Hello;"],
  ["sas", "data work.a;\n  set raw.a;\n  if x > 3 then y = 1;\nrun;"], ["plsql", "DECLARE\n  n NUMBER := 1;\nBEGIN\n  DBMS_OUTPUT.PUT_LINE('n' || n);\nEND;"],
  ["apex", "public with sharing class A {\n  List<Account> all = [SELECT Id FROM Account LIMIT 5];\n}"], ["abap", "DATA lv_n TYPE i.\nlv_n = 1. \" one\nWRITE: / 'N', lv_n."],
  ["forth", ": square ( n -- n ) dup * ;\n5 square . \\ 25"], ["smalltalk", "| a |\na := 3 + 4.\nTranscript show: a printString; cr."], ["apl", "avg ← {(+/⍵)÷≢⍵}\navg 1 2 3 ⍝ 2"],
  ["haxe", "class Main {\n  static function main() {\n    trace(\"hi\");\n  }\n}"],
];
export const LANGUAGES = MORE.map(([info, text]) => fence(info, text)).join("\n\n");
