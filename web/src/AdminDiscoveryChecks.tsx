import { useEffect, useRef, useState } from "react";
import { api, ApiError } from "./api";
import { useText } from "./preferences";
import { Button } from "./ui";

const providers = {
  youtube: ["YouTube Data API", "YouTubeConfig.apiKey"],
  tmdb: ["TMDB", "SiteConfig.TMDBApiKey"],
  ai: ["OpenAI", "AIRecommendConfig.apiUrl · apiKey · model"],
  pansou: ["PanSou", "NetDiskConfig.pansouUrl"],
  douban: ["Douban", "DoubanConfig.cookies"],
} as const;
type Provider = keyof typeof providers;
type Result =
  "verified" | "modelReadable" | "searchReadable" | "catalogReadable";

function selectedDraft(raw: string, provider: Provider) {
  let config;
  try {
    config = JSON.parse(raw);
  } catch {
    return;
  }
  if (!config || typeof config !== "object") return;
  const fields = {
    youtube: { key: config.YouTubeConfig?.apiKey },
    tmdb: { key: config.SiteConfig?.TMDBApiKey },
    ai: {
      key: config.AIRecommendConfig?.apiKey,
      model: config.AIRecommendConfig?.model,
      url: config.AIRecommendConfig?.apiUrl,
    },
    pansou: { url: config.NetDiskConfig?.pansouUrl },
    douban: { cookie: config.DoubanConfig?.cookies },
  }[provider];
  if (Object.values(fields).every((v) => typeof v === "string" && v.trim()))
    return { provider, ...fields };
}

export default function AdminDiscoveryChecks({ draft }: { draft: string }) {
  const t = useText();
  const [provider, select] = useState<Provider>("youtube");
  const [result, setResult] = useState<Result>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const controller = useRef<AbortController | null>(null);
  useEffect(() => {
    setResult(undefined);
    setError("");
    setBusy(false);
    return () => controller.current?.abort();
  }, [draft, provider]);
  async function test() {
    const body = selectedDraft(draft, provider);
    setResult(undefined);
    setError("");
    if (!body) {
      setError(
        t(
          "请在高级配置文件中填写所列字段，再测试草稿。",
          "Enter the listed fields in Advanced configuration, then test the draft.",
        ),
      );
      return;
    }
    const request = new AbortController();
    controller.current = request;
    setBusy(true);
    try {
      const data = await api<{ result: Result }>("/api/admin/discovery/test", {
        method: "POST",
        signal: request.signal,
        body: JSON.stringify(body),
      });
      if (!request.signal.aborted) setResult(data.result);
    } catch (e) {
      if (request.signal.aborted) return;
      const detail = e instanceof ApiError ? e.message : "";
      const status = detail.match(/HTTP (\d{3})$/)?.[1];
      if (status === "401" || status === "403")
        setError(
          t(
            `提供方拒绝访问（HTTP ${status}）。请检查凭据和权限。`,
            `The provider denied access (HTTP ${status}). Check credentials and permissions.`,
          ),
        );
      else if (status === "404" && provider === "ai")
        setError(
          t(
            "无法读取该模型。请确认模型 ID 及服务是否支持按 ID 查询模型。",
            "Model unavailable. Check the model ID and whether the service supports model lookup by ID.",
          ),
        );
      else if (status)
        setError(
          t(
            `提供方返回 HTTP ${status}，测试未通过。`,
            `Provider returned HTTP ${status}. The check did not pass.`,
          ),
        );
      else if (e instanceof ApiError && e.status === 400)
        setError(
          t(
            "请检查草稿字段。更换模型服务地址时需要新密钥。",
            "Check the draft fields. A changed model endpoint needs a new key.",
          ),
        );
      else if (e instanceof ApiError && e.status === 403)
        setError(
          t(
            "当前账号或站点设置未授权此测试。",
            "Your account or site settings do not permit this check.",
          ),
        );
      else
        setError(
          t(
            "服务未返回预期数据，请检查地址和网络后重试。",
            "No usable response. Check the address and network, then retry.",
          ),
        );
    } finally {
      if (!request.signal.aborted) setBusy(false);
    }
  }
  const messages = {
    verified: t("密钥已通过验证。", "API key verified."),
    modelReadable: t(
      "模型可读，未能确认密钥是否有效。",
      "Model readable. Key validity could not be confirmed.",
    ),
    searchReadable: t(
      "搜索服务已返回有效结果。",
      "Search service returned a valid response.",
    ),
    catalogReadable: t(
      "豆瓣目录可读；此公开接口无法验证登录状态。",
      "Douban catalog readable. This public endpoint cannot verify sign-in.",
    ),
  };
  return (
    <details className="identity-advanced">
      <summary>{t("发现服务连接测试", "Discovery connection checks")}</summary>
      <label>
        {t("发现服务", "Discovery service")}{" "}
        <select
          value={provider}
          onChange={(e) => select(e.target.value as Provider)}
        >
          {(Object.keys(providers) as Provider[]).map((id) => (
            <option key={id} value={id}>
              {id === "ai"
                ? t("OpenAI 兼容服务", "OpenAI-compatible service")
                : id === "douban"
                  ? t("豆瓣", "Douban")
                  : providers[id][0]}
            </option>
          ))}
        </select>
      </label>
      <p>
        {t(
          "测试高级配置中的当前草稿。",
          "Test the current draft in Advanced configuration.",
        )}{" "}
        <code>{providers[provider][1]}</code>
      </p>
      {provider === "ai" && (
        <p>
          {t(
            "仅查询指定模型，不生成内容。",
            "Reads the selected model without generating content.",
          )}
        </p>
      )}
      <Button className="secondary" disabled={busy} onPress={test}>
        {t("测试连接", "Test connection")}
      </Button>
      <p role="status" aria-live="polite">
        {busy
          ? t("正在测试…", "Testing…")
          : error || (result && messages[result])}
      </p>
    </details>
  );
}
