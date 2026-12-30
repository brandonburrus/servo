import { Problem } from "./server";

/** A browser that is signed in to the web interface. */
export interface SeenBrowser {
  id: string;
  name: string;
  address: string;
  /** The name of the one that let it in. */
  by?: string;
  since: number;
  seen: number;
  is_here: boolean;
  is_own: boolean;
}
export interface SignedIn {
  browsers: SeenBrowser[];
  password: boolean;
}

/** What the web interface says of the browsers that can use it. The Mac app has none. */
export interface BrowsersHost {
  list(): Promise<SignedIn>;
  /** A link that lets one more in, once. */
  link(): Promise<string>;
  /** It answers who is left. */
  forget(id: string): Promise<SignedIn>;
}

/** The page of the settings about them. */
export class Browsers {
  now: SignedIn | null = null;
  link: string | null = null;
  problem: Problem | null = null;

  constructor(private readonly host: BrowsersHost, private readonly changed: () => void) {}

  read = () => this.does(async () => (this.now = await this.host.list()));
  forget = (id: string) => this.does(async () => (this.now = await this.host.forget(id)));
  /** Show a link, or put it away. */
  async asksLink() {
    if (this.link) {
      this.link = null;
      return this.changed();
    }
    await this.does(async () => (this.link = await this.host.link()));
  }

  private async does(what: () => Promise<unknown>) {
    try {
      await what();
      this.problem = null;
    } catch (error) {
      const problem = Problem.of(error);
      // It comes back by itself, and then this is read again.
      if (problem.code !== "gone") this.problem = problem;
    }
    this.changed();
  }
}
