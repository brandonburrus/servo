/** What a run came to. */
export interface RunResult<T = string> {
  /** What the model answered: its text, or what fits the `output` that was asked for. */
  readonly output: T;
  /** What the run used, with the agents below. */
  readonly usage: Usage;
  /** The id of the session it ran in, for `resume` where sessions are kept. */
  readonly session: string;
}

/** What was used of the model. */
export interface Usage {
  /** How many requests were sent. */
  readonly requests: number;
  /** The tokens that the model read, those from a cache included. */
  readonly inputTokens: number;
  /** Those of them that came from the provider's cache. */
  readonly cachedTokens: number;
  /** The tokens that it wrote, with what it thought. */
  readonly outputTokens: number;
  /** The cost in millionths of a US dollar. Absent when the price of a model is not known. */
  readonly costMicros?: number | undefined;
}

/** Trillionths of a US dollar in a millionth of one. */
const UNITS_PER_MICRO = 1_000_000;

interface Report {
  entries: {
    requests: number;
    usage: { input_tokens: number; cached_tokens?: number | null; output_tokens: number };
    cost?: Record<"input" | "cache_reads" | "cache_writes" | "output", number> & {
      charged?: number;
    } | null;
  }[];
}

/** All that a session used so far. */
export class Spent {
  #requests = 0;
  #input = 0;
  #cached = 0;
  #output = 0;
  /** In trillionths of a US dollar, of what has a price. */
  #cost = 0;
  /** The requests without one. */
  #unpriced = 0;

  static of(report: Report): Spent {
    const spent = new Spent();
    for (const { requests, usage, cost } of report.entries) {
      spent.#requests += requests;
      spent.#input += usage.input_tokens;
      spent.#cached += usage.cached_tokens ?? 0;
      spent.#output += usage.output_tokens;
      if (cost) {
        const { input, cache_reads, cache_writes, output, charged = 0 } = cost;
        spent.#cost += input + cache_reads + cache_writes + output + charged;
      } else {
        spent.#unpriced += requests;
      }
    }
    return spent;
  }

  /** What of this came after `before`. */
  since(before: Spent): Usage {
    const isPriced = this.#unpriced <= before.#unpriced;
    const cost = Math.max(0, this.#cost - before.#cost);
    return {
      requests: Math.max(0, this.#requests - before.#requests),
      inputTokens: Math.max(0, this.#input - before.#input),
      cachedTokens: Math.max(0, this.#cached - before.#cached),
      outputTokens: Math.max(0, this.#output - before.#output),
      costMicros: isPriced ? Math.ceil(cost / UNITS_PER_MICRO) : undefined,
    };
  }
}
