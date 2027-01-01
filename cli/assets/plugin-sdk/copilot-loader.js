// Node runs this before an extension for GitHub Copilot, which takes its SDK for granted as Copilot does.

import * as module from "node:module";

const at = new URL("./copilot.js", import.meta.url).href;
const resolve = `(name, context, next) =>
  ["@github/copilot-sdk", "@github/copilot-sdk/extension"].includes(name) ? { url: ${JSON.stringify(at)}, shortCircuit: true } : next(name, context)`;

// Older versions of Node have only the second.
if (module.registerHooks) module.registerHooks({ resolve: (0, eval)(resolve) });
else module.register(`data:text/javascript,${encodeURIComponent(`export const resolve = ${resolve}`)}`);
