// How an agent is told of as one that another can start.
//
// It works in the session of the one above it, so some things can only be that one's. What would not
// hold below is an error, because whoever wrote it relies on it.

import { isDeepStrictEqual } from "node:util";

import { type AgentOptions, type DescribedAgent, listOf, SKILL } from "./agent.ts";
import { JOB, Jobs, Mcp, Memory, Web } from "./built-in.ts";
import { InvalidAgentError } from "./errors.ts";
import { describeHooks } from "./hooks.ts";
import { checkLimits, spendOf } from "./options.ts";
import { Shell } from "./shell.ts";
import { Tool } from "./tool.ts";

/** @internal Tell `told`, which is what Servo is told of `above`, of the agent `below`. */
export function describeBelow(below: AgentOptions, above: AgentOptions, told: DescribedAgent): void {
  const onlyAbove = (what: string) =>
    new InvalidAgentError(
      `the agent ${below.name} has ${what} of its own, which only the agent above it can have`,
    );
  checkLimits(below.name, below.limits);
  const own = ownThing(below, above);
  if (own) throw onlyAbove(own);

  const commands: string[] = [];
  /** It has `name`, which the agent above it does not. */
  const adds = (name: string) => {
    commands.push(name);
    told.only_below.push(name);
  };
  const aboves = listOf(above.tools);
  const others = listOf(above.agents).flatMap((agent) => listOf(agent.options.tools));
  for (const one of listOf(below.tools)) {
    if (one instanceof Tool) {
      const { name } = one.told;
      const there = [...aboves, ...others].find((it) => it instanceof Tool && it.told.name === name);
      if (there !== one) throw onlyAbove(`another tool ${name}`);
      // One that two of them have is told once.
      if (told.tools.some((it) => it.name === name)) commands.push(name);
      else {
        told.tools.push(one.told);
        adds(name);
      }
    } else if (one instanceof Memory) {
      const isThere = aboves.some(
        (it) => it instanceof Memory && it.user === one.user && it.remind === one.remind,
      );
      if (!isThere) throw onlyAbove("a memory");
      commands.push("memory");
    } else if (one instanceof Jobs) {
      if (told.commands.includes(JOB)) commands.push(JOB);
      else {
        told.commands.push(JOB);
        adds(JOB);
      }
    } else if (one instanceof Web) {
      const names = one.told.search ? ["fetch", "search"] : ["fetch"];
      if (!told.web) {
        told.web = one.told;
        names.forEach(adds);
      } else if (isDeepStrictEqual(told.web, one.told)) commands.push(...names);
      else throw onlyAbove("another Web");
    } else if (one instanceof Mcp) {
      const { name } = one.told;
      if (!/^[a-z0-9]+(-[a-z0-9]+)*$/.test(name)) {
        // Servo makes a command from any other name, which is not known here.
        throw new InvalidAgentError(
          `the MCP server ${JSON.stringify(name)} of the agent ${below.name} needs a name of ` +
            "lower-case letters, digits, and hyphens",
        );
      }
      const there = told.mcp_servers.find((it) => it.name === name);
      if (!there) {
        told.mcp_servers.push(one.told);
        adds(`mcp-${name}`);
      } else if (isDeepStrictEqual(there, one.told)) commands.push(`mcp-${name}`);
      else throw onlyAbove(`another MCP server ${name}`);
    } else throw onlyAbove("context files");
  }
  if (listOf(below.skills).length > 0) commands.push(SKILL);
  told.subagents.push({
    name: below.name,
    about: below.about ?? "",
    instructions: below.instructions ?? "",
    model: below.model || undefined,
    commands,
    limits: below.limits && spendOf(below.limits),
    read_only: below.shell?.readOnly ?? false,
  });
}

/** What `below` has that holds for a whole session, where that is not what `above` has. */
function ownThing(below: AgentOptions, above: AgentOptions): string | undefined {
  const isSame = (name: keyof AgentOptions) =>
    below[name] === undefined || isDeepStrictEqual(below[name], above[name]);
  const settings = Object.entries(below.settings ?? {});
  const hasSettings = settings.every(([key, value]) => isDeepStrictEqual(above.settings?.[key], value));
  const rules: [boolean, string][] = [
    [listOf(below.agents).length === 0, "agents"],
    [describeHooks(below.hooks ?? {}).length === 0 && !below.hooks?.runEnd, "hooks"],
    [!below.onPermission, "onPermission"],
    [!below.onQuestion, "onQuestion"],
    [below.limits?.timeMs === undefined, "a limit of time"],
    [isSame("apiKey") && isSame("apiKeyEnv"), "a key"],
    [hasSettings && isSame("permissions"), "settings or permissions"],
    [!below.shell || below.shell.isWithin(above.shell ?? Shell.scratch()), "a shell"],
    [isSame("home"), "a home"],
    [isSame("servo"), "a servo"],
    [listOf(below.skills).length === 0 || isSame("skills"), "skills"],
  ];
  return rules.find(([holds]) => !holds)?.[1];
}
