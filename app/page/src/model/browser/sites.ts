import type * as Servo from "servo-protocol";
import { siteOf } from "./reading";

/** Servo's own web interface, which no page may reach. */
const SERVO_PORT = 5470;
const OWN = /^(localhost|[^.]+\.localhost|127\.0\.0\.1|\[::1\]|0\.0\.0\.0)$/;

const partsOf = (address: string): { host: string; port: number } | null => {
  if (!siteOf(address)) return null;
  const { hostname, port, protocol } = new URL(address);
  return { host: hostname.replace(/\.$/, ""), port: Number(port) || (protocol === "https:" ? 443 : 80) };
};

/** Whether `rule`, such as `example.com`, `*.example.com`, or `localhost:3000`, names the site of `address`. */
export function names(rule: string, address: string, isDenial = false): boolean {
  const at = partsOf(address);
  const [, host = "", port] = /^(\[[^\]]*\]|[^:]*)(?::(\d+))?$/.exec(rule.toLowerCase()) ?? [];
  if (!at || !host) return false;
  // Without a port it is what the name alone leads to, and a denial is for every port.
  if (port ? Number(port) !== at.port : !isDenial && at.port !== 80 && at.port !== 443) return false;
  return host.startsWith("*.") ? at.host.endsWith(host.slice(1)) : at.host === host;
}

/** What the session's host knows of the sites that its browser may open. */
export class Sites {
  private grants: Servo.SiteGrants = {};
  ports: Servo.ServedPort[] = [];

  knows({ permissions, ports }: Servo.State): boolean {
    const { sites } = permissions ?? {};
    if (permissions) this.grants = sites ?? {};
    if (ports) this.ports = ports;
    return !!permissions || !!ports;
  }

  /** The owner took back what they said of `site` for the project. */
  forgets(site: string) {
    this.grants = { ...this.grants, project: (this.grants.project ?? []).filter((it) => it !== site) };
  }

  /** The server of a job of the session that is at `address`, as `localhost:5173`. */
  own(address: string): string | null {
    const at = partsOf(address);
    if (!at || at.port === SERVO_PORT || !OWN.test(at.host)) return null;
    return this.ports.some((it) => it.port === at.port) ? `localhost:${at.port}` : null;
  }

  isDenied(address: string): boolean {
    return (this.grants.config ?? []).some((it) => !it.is_allowed && names(it.site, address, true));
  }
  isAllowed(address: string): boolean {
    return !this.isDenied(address) && this.allowed.some((it) => names(it, address));
  }

  get allowed(): string[] {
    const { config = [], project = [], session = [] } = this.grants;
    return [...config.filter((it) => it.is_allowed).map((it) => it.site), ...project, ...session];
  }
  get denied(): string[] {
    return (this.grants.config ?? []).filter((it) => !it.is_allowed).map((it) => it.site);
  }
  /** The ones that were allowed for the whole project, to go back to. */
  get known(): string[] {
    return [...(this.grants.project ?? []), ...(this.grants.config ?? []).filter((it) => it.is_allowed && !it.site.includes("*")).map((it) => it.site)];
  }
}

/** What the owner typed, as an address. Words that are none are not searched for, as that would tell somebody of them. */
export function addressOf(typed: string): string | null {
  const text = typed.trim();
  if (!text || /\s/.test(text)) return null;
  const isNear = /^(localhost|[^/:]+\.localhost|\d+\.\d+\.\d+\.\d+|\[[\da-f:.]+\])(:\d+)?(\/|\?|#|$)/i.test(text);
  const whole = /^https?:\/\//i.test(text) ? text : /^[a-z][a-z\d+.-]*:(?!\d)/i.test(text) ? "" : `${isNear ? "http" : "https"}://${text}`;
  const site = siteOf(whole);
  return site && (isNear || /[.:]/.test(site)) ? new URL(whole).href : null;
}
