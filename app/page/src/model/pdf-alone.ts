// A PDF is anybody's, so it is read apart from the page, with nothing at hand that could reach outside. This goes before
// the reader is loaded.
for (const it of ["fetch", "XMLHttpRequest", "WebSocket", "EventSource", "WebTransport", "importScripts", "indexedDB", "caches", "BroadcastChannel", "Worker"])
  Object.defineProperty(self, it, { value: undefined, configurable: false, writable: false });

export {};
