import { useEffect, useEffectEvent, useRef } from "react";
import { api, client, type Session } from "./api";
import { useLang } from "./preferences";
import type { Plugin } from "./plugins";
import bootstrap from "./plugin-page.js?raw";

type Props = {
  plugin: Plugin;
  user: string;
  title: string;
  state?: unknown;
  onCall?: (method: string, params: unknown) => Promise<unknown>;
};

const policy = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'; frame-src 'none'";
const colors = ["bg", "panel", "soft", "text", "muted", "line", "accent", "accent-fill", "on-accent", "focus", "issue"];

export default function PluginPage({ plugin: { id, page }, user, title, onCall, state }: Props) {
  const frame = useRef<HTMLIFrameElement>(null);
  const channel = useRef<MessagePort | undefined>(undefined);
  const initialState = useEffectEvent(() => state);
  useEffect(() => { channel.current?.postMessage({ state }); }, [state]);
  const lang = useLang();
  const invoke = useEffectEvent(async (method: string, params: unknown, signal: AbortSignal) => {
    if (client.getQueryData<Session>(["/api/session"])?.username !== user) throw new Error("Active account changed");
    if (["host.info", "settings.read", "settings.write"].includes(method)) {
      const command = method === "settings.write" && params && typeof params === "object" ? { ...params, method } : { method };
      return api(`/api/plugins/${encodeURIComponent(id)}/host/v1`, {
        method: "POST", signal, body: JSON.stringify({ expectedUser: user, command }),
      });
    }
    if (!onCall) throw new Error("Unsupported plugin capability");
    return onCall(method, params);
  });
  useEffect(() => {
    const element = frame.current;
    if (!element || !page) return;
    const nonce = crypto.getRandomValues(new Uint32Array(4)).join("-");
    const controller = new AbortController();
    let port: MessagePort | undefined;
    const theme = () => {
      const style = getComputedStyle(document.documentElement);
      port?.postMessage({ theme: Object.fromEntries(colors.map(key => [key, style.getPropertyValue(`--${key}`)])), scheme: style.colorScheme });
    };
    const observer = new MutationObserver(theme);
    function connect(event: MessageEvent) {
      if (port || event.source !== element?.contentWindow || event.origin !== "null" || event.data !== nonce || !event.ports[0]) return;
      port = event.ports[0];
      channel.current = port;
      port.postMessage({ state: initialState() });
      theme();
      observer.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme", "data-palette"] });
      port.onmessage = async ({ data }) => {
        if (Number.isFinite(data?.height)) {
          element!.style.height = `${Math.max(1, Math.min(32000, Math.ceil(data.height)))}px`;
          return;
        }
        if (!Number.isSafeInteger(data?.request) || typeof data.method !== "string") return;
        try {
          const result = await invoke(data.method, data.params, controller.signal);
          port?.postMessage({ request: data.request, result });
        } catch (error) {
          port?.postMessage({ request: data.request, error: error instanceof Error ? error.message : "Plugin call failed" });
        }
      };
    }
    window.addEventListener("message", connect);
    element.srcdoc = `<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${policy}">
      <style>*{box-sizing:border-box}body{display:flow-root;margin:0;font:1rem/1.5 system-ui,sans-serif;color:var(--text);overflow-wrap:anywhere}:where(button,input,select,textarea){font:inherit;color:inherit}button{cursor:pointer}button:disabled{cursor:default}a{color:var(--accent)}:focus-visible{outline:2px solid var(--focus);outline-offset:2px}</style>
      <style>:where(.primary,.secondary,input:not([type=checkbox],[type=radio]),textarea,select){border:1px solid var(--line);background:var(--panel);border-radius:.65rem;padding:.55rem .8rem;max-width:100%;min-width:0}:where(.primary){color:var(--on-accent);background:var(--accent-fill);border-color:transparent}:where(button:disabled){opacity:.6}</style>
      <script data-lang="${lang}" data-nonce="${nonce}">${bootstrap}</script>${page}`;
    return () => {
      controller.abort();
      observer.disconnect();
      window.removeEventListener("message", connect);
      port?.close();
      channel.current = undefined;
    };
  }, [id, page, user, lang]);
  return <iframe ref={frame} sandbox="allow-scripts allow-forms" referrerPolicy="no-referrer" title={title}
    style={{ display: "block", width: "100%", border: 0 }} />;
}
