// What Servo puts in front of a page that a plugin's own server has: the way from the page to the app around it.
// The page itself was written for a browser and knows nothing of this. See `gate.rs`.
(() => {
  document.currentScript?.remove();
  // A site in the owner's browser can't show it as a part of itself. The app has an address of its own kind.
  const around = [...(location.ancestorOrigins ?? [])];
  if (around.some((it) => /^https?:/.test(it) && !/^http:\/\/(127\.0\.0\.1|localhost|\[::1\])(:\d+)?$/.test(it))) {
    stop();
    return;
  }
  // No policy closes these.
  for (const name of ["RTCPeerConnection", "webkitRTCPeerConnection", "RTCDataChannel", "RTCIceTransport", "WebTransport"])
    try { Object.defineProperty(window, name, { value: undefined }); } catch {}

  const errors = [], log = [];
  let port = null;
  const cut = (text, most) => (text.length > most ? `${text.slice(0, most)}…` : text);
  const written = (it) => {
    if (it instanceof Error) {
      // The stack in WebKit has no message.
      const stack = (it.stack ?? "").replaceAll(`${location.origin}/`, "/");
      return stack.includes(it.message) ? stack : `${it}\n${stack}`.trim();
    }
    if (typeof it === "string") return it;
    try { return JSON.stringify(it) ?? String(it); } catch { return String(it); }
  };
  const fails = (text) => {
    if (errors.length < 50) errors.push(cut(text, 4000));
    port?.postMessage({ failed: cut(text, 4000) });
  };
  const logs = (...all) => {
    log.push(cut(all.map(written).join(" "), 1000));
    if (log.length > 100) log.shift();
  };
  for (const name of ["log", "info", "warn", "debug", "error"]) {
    const says = console[name].bind(console);
    console[name] = (...all) => {
      says(...all);
      logs(...all);
      if (name === "error") fails(all.map(written).join(" "));
    };
  }
  addEventListener("error", (it) => {
    if (it.target !== window) return fails(`${it.target.localName} could not be loaded: ${it.target.src ?? it.target.href ?? ""}`);
    fails(it.error ? written(it.error) : `${it.message}, line ${it.lineno}`);
  }, true);
  addEventListener("unhandledrejection", (it) => fails(written(it.reason)));
  addEventListener("securitypolicyviolation", (it) => {
    if (it.disposition === "enforce") fails(`The page reaches only the server of its plugin: ${it.blockedURI} (${it.effectiveDirective})`);
  });

  // What leads out of it is the owner's to open, in their browser.
  const opens = (address) => {
    const url = new URL(address, document.baseURI);
    if (/^https?:$/.test(url.protocol)) port?.postMessage({ opens: url.href });
  };
  window.open = (address) => {
    if (address) opens(address);
    return null;
  };
  addEventListener("click", (it) => {
    const link = it.composedPath().find((one) => one.localName === "a" && one.href);
    if (!link || it.defaultPrevented) return;
    const url = new URL(String(link.href.baseVal ?? link.href), document.baseURI);
    const isHere = url.origin === location.origin && !/^_(blank|top|parent)$/.test(link.target);
    if (isHere || !/^https?:$/.test(url.protocol)) return;
    it.preventDefault();
    opens(url.href);
  });

  addEventListener("message", (event) => {
    if (event.source !== parent || parent === window || !event.ports[0]) return;
    // Nothing of this is for the page.
    event.stopImmediatePropagation();
    port?.close();
    [port] = event.ports;
    let finder = null;
    port.onmessage = ({ data: it }) => {
      if (it.asks) {
        // What finds the things that the owner points at. The rules of the plugin's server can keep it out.
        const { id, what, args, source } = it.asks;
        if (source) finder = import(URL.createObjectURL(new Blob([source], { type: "text/javascript" })));
        finder.then((it) => it.default[what](...args)).then((value) => port.postMessage({ said: { id, value } }), (error) => port.postMessage({ said: { id, problem: String(error) } }));
      } else if (it.look) port.postMessage({ seen: { text: document.body?.innerText ?? "", errors, log } });
    };
    port.postMessage({ drawn: errors });
  });
})();
