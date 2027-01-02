#!/usr/bin/env bash
# Install the packed SDK as somebody else would, and have it start the `servo` that came with it.
#
# Usage: install-npm-package.sh VERSION DIR PLATFORM

set -euo pipefail

version="$1"
packages="$(cd "$2" && pwd)"
platform="$3"

project="$(mktemp -d)"
trap 'rm -rf "$project"' EXIT
cd "$project"

# npm does not have this version yet, so the program is named here as the SDK names it.
cat >package.json <<JSON
{
  "type": "module",
  "dependencies": {
    "servo-agent-sdk": "file:$packages/servo-agent-sdk-$version.tgz",
    "servo-agent-sdk-$platform": "file:$packages/servo-agent-sdk-$version-$platform.tgz"
  }
}
JSON
npm install --no-audit --no-fund --omit=optional

test "$(node_modules/servo-agent-sdk-"$platform"/bin/servo --version)" != ""

# The types too, as a project reads them that checks those of its packages.
cat >agent.ts <<'TS'
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { Agent, type RunResult, RunFailedError, Shell, tool } from "servo-agent-sdk";

// A provider that refuses. That the refusal comes back shows that a session ran.
const provider = createServer((_, response) => response.writeHead(400).end("not today"));
await new Promise<void>((resolve) => provider.listen(0, "127.0.0.1", resolve));
const { port } = provider.address() as AddressInfo;
const agent = new Agent({
  name: "support",
  model: "local/none",
  apiKey: "none",
  settings: { "providers.local.base_url": `http://127.0.0.1:${port}` },
  shell: Shell.scratch({ unsandboxed: true }),
  tools: [tool({ name: "hours", about: "Say when it is open.", run: () => "9 to 6" })],
});
const came: RunResult | Error = await agent.run("hi").catch((error: Error) => error);
provider.close();
if (!(came instanceof RunFailedError)) throw came;
console.log(`servo ran: ${came.message}`);
TS
npm install --no-audit --no-fund --no-save --omit=optional typescript@6.0.3 @types/node@22
node_modules/.bin/tsc --strict --target es2023 --module nodenext --types node agent.ts
PATH="$(dirname "$(command -v node)"):/usr/bin:/bin" node agent.js
