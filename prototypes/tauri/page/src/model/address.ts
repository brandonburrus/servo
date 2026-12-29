/** What was typed in the bar as an address, or null when it is none. There is no search. */
export function addressOf(typed: string): string | null {
  const text = typed.trim();
  if (!text || /\s/.test(text)) return null;
  const isOwn = /^(localhost|127\.0\.0\.1|\[::1\])(:\d+)?([/?#]|$)/i.test(text);
  // `localhost:5173` reads as a scheme, so what stands before a port is no scheme.
  const hasScheme = /^[a-z][a-z\d+.-]*:/i.test(text) && !/^[^/?#]+:\d+([/?#]|$)/.test(text);
  if (hasScheme && !/^https?:\/\//i.test(text)) return null;
  try {
    const url = new URL(hasScheme ? text : `${isOwn ? "http" : "https"}://${text}`);
    return isOwn || hasScheme || url.port || url.hostname.includes(".") ? url.href : null;
  } catch {
    return null;
  }
}

/** An address as the bar shows it while nobody types: without what is the same for every page. */
export const shortAddress = (address: string) =>
  address === "about:blank" ? "" : address.replace(/^https?:\/\//, "").replace(/^([^/?#]+)\/$/, "$1");
