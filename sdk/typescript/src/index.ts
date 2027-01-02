/**
 * Build agents on the Servo harness. Each runs in a `servo` that this package starts.
 *
 * @packageDocumentation
 */

export {
  Agent,
  AgentLoop,
  type AgentOptions,
  keyVariables,
  type LoopOptions,
  type SessionOptions,
} from "./agent.ts";
export {
  type BuiltIn,
  ContextFiles,
  Jobs,
  Mcp,
  Memory,
  SearchService,
  Web,
  type WebOptions,
} from "./built-in.ts";
export {
  AgentError,
  InterruptedError,
  InvalidAgentError,
  LimitError,
  MisfitError,
  NoServoError,
  RefusedError,
  RunFailedError,
  SessionGoneError,
  ToolError,
  WrongServoError,
} from "./errors.ts";
export type { Hooks, ModelBefore, RunEnd, ToolAfter, ToolBefore } from "./hooks.ts";
export type { Decision, Limits, Permission, Question, Reply } from "./options.ts";
export type { RunResult, Usage } from "./result.ts";
export type { AnySchema, JsonSchema, OutputOf, StandardSchema } from "./schema.ts";
export {
  type OutputOptions,
  type RunEvent,
  type RunOptions,
  type RunStream,
  type Session,
} from "./session.ts";
export { Shell, type ShellOptions, type WorkspaceOptions } from "./shell.ts";
export {
  type Call,
  type Group,
  type Runs,
  type RunsChecked,
  type Subtool,
  subtool,
  type Tool,
  tool,
} from "./tool.ts";
