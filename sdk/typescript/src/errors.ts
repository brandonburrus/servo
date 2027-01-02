/** Why an agent could not be run, or did not answer. Each reason is a class of its own. */
export class AgentError extends Error {
  override name = "AgentError";
}

/** The agent cannot be built as it is described. */
export class InvalidAgentError extends AgentError {
  override name = "InvalidAgentError";

  constructor(why: string) {
    super(`the agent cannot be built: ${why}`);
  }
}

/** There is no `servo` to run it, or it could not be started. */
export class NoServoError extends AgentError {
  override name = "NoServoError";

  constructor(why: string) {
    super(`servo could not be started: ${why}`);
  }
}

/** The `servo` that was found is not of this package's version. */
export class WrongServoError extends AgentError {
  override name = "WrongServoError";
  /** The version of the program. */
  readonly found: string;
  /** The version it has to be, up to its last number. */
  readonly wanted: string;

  constructor(found: string, wanted: string) {
    super(`this program needs servo ${wanted}, and the one that was found is ${found}`);
    this.found = found;
    this.wanted = wanted;
  }
}

/** Servo refused what it was asked for. */
export class RefusedError extends AgentError {
  override name = "RefusedError";
  /** What kind of refusal it is, such as `too_many` when as many sessions are open as can be. */
  readonly code: string;
  /** What to do about it. */
  readonly hint: string;

  constructor(code: string, problem: string, hint: string) {
    super(hint ? `${problem} (${hint})` : problem);
    this.code = code;
    this.hint = hint;
  }
}

/** A limit ended the run. The message names it. */
export class LimitError extends AgentError {
  override name = "LimitError";

  constructor(which: string) {
    super(`the run was stopped: ${which}`);
  }
}

/** The run ended with an error, such as one of the provider's. */
export class RunFailedError extends AgentError {
  override name = "RunFailedError";

  constructor(why: string) {
    super(`the run failed: ${why}`);
  }
}

/** The run was interrupted. */
export class InterruptedError extends AgentError {
  override name = "InterruptedError";

  constructor() {
    super("the run was interrupted");
  }
}

/** The answer does not have the shape that was asked for. */
export class MisfitError extends AgentError {
  override name = "MisfitError";
  /** What the model answered instead. */
  readonly answer: string;
  /** Why that does not fit. */
  readonly errors: readonly { path: string; message: string }[];

  constructor(answer: string, errors: readonly { path: string; message: string }[]) {
    const all = errors.map(({ path, message }) => (path ? `; ${path}: ${message}` : `; ${message}`));
    super(`the answer does not have the shape that was asked for${all.join("")}`);
    this.answer = answer;
    this.errors = errors;
  }
}

/** The session, or the `servo` it runs in, is gone. */
export class SessionGoneError extends AgentError {
  override name = "SessionGoneError";

  constructor(why: string) {
    super(`the session is over: ${why}`);
  }
}

/** What a tool throws to have the model read its message. Of any other error it learns nothing. */
export class ToolError extends Error {
  override name = "ToolError";
}
