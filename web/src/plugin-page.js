(() => {
  const { lang, nonce } = document.currentScript.dataset;
  document.documentElement.lang = lang;
  const { port1, port2 } = new MessageChannel();
  const pending = new Map();
  let sequence = 0;
  port1.onmessage = ({ data }) => {
    if (Object.hasOwn(data, "state")) {
      if (data.state !== undefined) window.dispatchEvent(new CustomEvent("lune:state", { detail: data.state }));
      return;
    }
    if (data.theme) {
      const style = document.documentElement.style;
      for (const [name, value] of Object.entries(data.theme)) style.setProperty(`--${name}`, value);
      style.colorScheme = data.scheme;
      return;
    }
    const call = pending.get(data.request);
    if (!call) return;
    pending.delete(data.request);
    clearTimeout(call.timeout);
    if (data.error !== undefined) call.reject(new Error(data.error));
    else call.resolve(data.result);
  };
  window.lune = Object.freeze({
    lang,
    call(method, params) {
      return new Promise((resolve, reject) => {
        const request = ++sequence;
        port1.postMessage({ request, method, params });
        const timeout = setTimeout(() => {
          pending.delete(request);
          reject(new Error("Plugin call timed out"));
        }, 180000);
        pending.set(request, { resolve, reject, timeout });
      });
    },
  });
  document.addEventListener("DOMContentLoaded", () => {
    parent.postMessage(nonce, "*", [port2]);
    new ResizeObserver(() => port1.postMessage({ height: document.body.getBoundingClientRect().height })).observe(document.body);
  });
})();
