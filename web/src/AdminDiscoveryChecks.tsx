import { useEffect, useRef, useState } from "react";
import { api, ApiError } from "./api";
import { useText } from "./preferences";
import { Button } from "./ui";

type Config = Record<string, unknown>;
type Provider = "youtube" | "tmdb" | "ai" | "pansou" | "douban";
type Result =
  "verified" | "modelReadable" | "searchReadable" | "catalogReadable";

function checkBody(draft: Config, provider: Provider) {
  const config = draft as Record<string, Config | undefined>;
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
    return JSON.stringify({ provider, ...fields });
}

export default function AdminDiscoveryChecks({ config, provider, disabled }: {
  config: Config;
  provider: Provider;
  disabled: boolean;
}) {
  const t = useText();
  const body = checkBody(config, provider);
  const [result, setResult] = useState<Result>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const controller = useRef<AbortController | null>(null);
  useEffect(() => {
    setResult(undefined);
    setError("");
    setBusy(false);
    return () => {
      controller.current?.abort();
      controller.current = null;
    };
  }, [body]);
  async function test() {
    if (disabled || controller.current) return;
    setResult(undefined);
    setError("");
    if (!body) {
      setError(
        t(
          "请填写该服务的地址或凭据后再测试。",
          "Enter the address or credentials for this service before testing.",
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
        body,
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
      if (controller.current === request) {
        controller.current = null;
        setBusy(false);
      }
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
      "豆瓣目录可读。此接口无法验证登录状态。",
      "Douban catalog readable. This public endpoint cannot verify sign-in.",
    ),
  };
  return (
    <div className="admin-service-check">
      <Button className="secondary" type="button" disabled={disabled || busy} onPress={test}>
        {t("测试连接", "Test connection")}
      </Button>
      {provider === "ai" && (
        <small>
          {t(
            "仅查询指定模型，不生成内容。",
            "Reads the selected model without generating content.",
          )}
        </small>
      )}
      <p role="status" data-error={!!error || undefined}>
        {busy ? t("正在测试…", "Testing…") : error || (result && messages[result])}
      </p>
    </div>
  );
}
