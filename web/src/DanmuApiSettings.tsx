import { useEffect, useId, useRef, useState } from "react";
import { api, query } from "./api";
import { useText } from "./preferences";
import { Button, TextInput } from "./ui";

type Config = Record<string, unknown>;
// Mirrors the built-in default in src/player_tools/danmu.rs (DEFAULT_API).
const BUILTIN = { url: "https://smonedanmu.vercel.app", token: "smonetv" };

export default function DanmuApiSettings({ danmu, change, disabled }: {
  danmu: Config | undefined;
  change: (patch: Config) => void;
  disabled: boolean;
}) {
  const t = useText();
  const pathHelp = useId();
  const resultId = useId();
  const custom = danmu?.useCustomApi === true;
  const url = typeof danmu?.customApiUrl === "string" ? danmu.customApiUrl : "";
  const token = typeof danmu?.customToken === "string" ? danmu.customToken : "";
  const timeout = typeof danmu?.timeout === "number" ? danmu.timeout : 15;
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; message: string } | null>(null);
  const controller = useRef<AbortController | null>(null);
  useEffect(() => {
    setResult(null);
    return () => controller.current?.abort();
  }, [custom, url, token]);

  // The built-in service is a clickable label that fills the custom fields.
  function applyBuiltin() {
    change({ useCustomApi: true, customApiUrl: BUILTIN.url, customToken: BUILTIN.token });
    setResult({ ok: true, message: t("已填入内置服务，保存后生效。", "Built-in service filled in. Save to apply.") });
  }
  async function test() {
    if (busy) return;
    if (custom && !url.trim()) {
      setResult({ ok: false, message: t("请先填写服务器地址。", "Enter the server address first.") });
      return;
    }
    const probe = new AbortController();
    controller.current = probe;
    setBusy(true);
    setResult(null);
    try {
      const data = await api<{ ok: boolean; count: number; episodesOk: boolean; error: string | null }>(
        query("/api/admin/danmu-api/test", {
          url: custom ? url.trim() : BUILTIN.url,
          token: custom ? token.trim() : BUILTIN.token,
        }),
        { signal: probe.signal },
      );
      if (probe.signal.aborted) return;
      setResult(data.ok
        ? {
            ok: true,
            message: t(
              `连接成功，搜索到 ${data.count} 个条目${data.episodesOk ? "，剧集接口正常" : ""}。`,
              `Connected: ${data.count} search results${data.episodesOk ? ", episodes endpoint works" : ""}.`,
            ),
          }
        : {
            ok: false,
            message: data.error === "danmu_busy"
              ? t("弹幕请求正忙，请稍后再试。", "Danmu requests are busy; retry shortly.")
              : t("连接失败，请检查地址、token 与服务兼容性。", "Connection failed. Check the address, token, and API compatibility."),
          });
    } catch {
      if (!probe.signal.aborted)
        setResult({ ok: false, message: t("测试请求失败。", "The test request failed.") });
    } finally {
      if (controller.current === probe) {
        controller.current = null;
        setBusy(false);
      }
    }
  }

  return (
    <div className="danmu-api-settings">
      <label className="check-label">
        <input type="checkbox" checked={custom}
          onChange={(event) => change({ useCustomApi: event.target.checked })} />
        {t("使用自建弹幕 API", "Use a custom danmu API")}
      </label>
      <small>
        {t("需兼容弹弹play v2 接口。", "Must be dandanplay v2 compatible.")}{" "}
        <button type="button" className="danmu-api-builtin" disabled={disabled} onClick={applyBuiltin}
          title={t("点击将内置服务填入下方配置", "Click to fill the fields with the built-in service")}>
          {t("填入内置服务", "Use built-in service")}
        </button>
      </small>
      {custom && (
        <>
          <label>
            {t("服务器地址", "Server address")}
            <TextInput value={url} placeholder="https://danmu.example.com" inputMode="url" autoCapitalize="none"
              autoComplete="off" spellCheck={false}
              onChange={(event) => change({ customApiUrl: event.target.value })} />
          </label>
          <label>
            {t("Token（可选）", "Token (optional)")}
            <TextInput value={token} autoCapitalize="none" autoComplete="off" spellCheck={false}
              aria-describedby={pathHelp}
              onChange={(event) => change({ customToken: event.target.value })} />
          </label>
          <small id={pathHelp}>{t("请求路径为 地址/[token/]api/v2。不填 token 时直接访问 地址/api/v2。",
            "Requests go to address/[token/]api/v2. Leave the token empty to use address/api/v2.")}</small>
        </>
      )}
      <label>
        {t("请求超时（秒）", "Request timeout (seconds)")}
        <TextInput type="number" min="1" max="30" value={String(timeout)}
          onChange={(event) => {
            const value = event.target.valueAsNumber;
            if (Number.isFinite(value)) change({ timeout: Math.min(30, Math.max(1, Math.round(value))) });
          }} />
      </label>
      <div className="admin-service-check">
        <Button className="secondary" type="button" disabled={disabled || busy}
          aria-describedby={result ? resultId : undefined} onPress={() => void test()}>
          {busy ? t("正在测试…", "Testing…") : t("测试连接", "Test connection")}
        </Button>
        <p id={resultId} role="status" data-tone={result ? (result.ok ? "ok" : "error") : undefined}>
          {result?.message ?? ""}
        </p>
      </div>
    </div>
  );
}
