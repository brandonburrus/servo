import type * as Servo from "servo-protocol";

export type Remedy = "compact" | "fixKey" | "tryAgain";
export const remedyName = (it: Remedy) =>
  it === "compact" ? "Compact and try again" : it === "fixKey" ? "Fix key…" : "Try again";

/** A turn that failed, and what the owner can do about it. */
export interface Failed {
  order: number;
  remedies: Remedy[];
  /** Whose key was refused. */
  provider: string | null;
}

/** The owner can do something about each of these first. */
const FIXABLE = ["invalid_key", "quota", "no_model", "rate_limit", "overloaded", "connect"];

export const failedBy = (failure: Servo.FailureBlock, order: number): Failed => ({
  order,
  provider: failure.provider ?? null,
  remedies:
    failure.cause === "context_length" ? ["compact"]
    : failure.cause === "invalid_key" && failure.provider ? ["fixKey", "tryAgain"]
    : failure.retryable || FIXABLE.includes(failure.cause ?? "") ? ["tryAgain"]
    : [],
});
