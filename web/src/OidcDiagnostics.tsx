import { localizedOidcName } from "./messages";
import { useEffect, useRef, useState } from "react";
import { api, useApi } from "./api";
import { useText } from "./preferences";
import { Button, Problem } from "./ui";

const path = "/api/auth/oidc/diagnostics";
type Option = {
  key: string;
  label: string;
  request: {
    draft?: Record<string, unknown>;
    legacy?: boolean;
    deployment?: string;
  };
};
function options(draft: string, deployments: string[]): Option[] {
  const rows: Option[] = deployments.map((id) => ({
    key: `env-${id}`,
    label: id,
    request: { deployment: id },
  }));
  try {
    const cfg = JSON.parse(draft);
    const legacy = !("OIDCProviders" in cfg);
    const source = legacy ? [cfg.OIDCAuthConfig] : cfg.OIDCProviders;
    if (Array.isArray(source))
      source.forEach((p, i) => {
        if (p && typeof p === "object" && !Array.isArray(p) && p.protocol !== "github")
          rows.push({
            key: `draft-${i}`,
            label: String(p.name || p.id || "OIDC"),
            request: { draft: p, legacy: legacy || p.legacyCallback === true },
          });
      });
  } catch {
    /* The JSON editor reports invalid drafts. */
  }
  return rows;
}
export default function OidcDiagnostics({ draft }: { draft: string }) {
  const t = useText(),
    deployment = useApi<{ deployment: string[] }>(path);
  const available = options(draft, deployment.data?.deployment || []);
  const [key, setKey] = useState(""),
    [busy, setBusy] = useState(false),
    [feedback, setFeedback] = useState(""),
    [url, setUrl] = useState("");
  const selected = available.find((p) => p.key === key) ?? available[0];
  const controller = useRef<AbortController | null>(null);
  useEffect(() => {
    setFeedback("");
    setUrl("");
    setBusy(false);
    return () => controller.current?.abort();
  }, [draft, key]);
  async function test(authorize: boolean) {
    if (!selected) return;
    const request = new AbortController();
    controller.current = request;
    setBusy(true);
    setFeedback("");
    setUrl("");
    try {
      const result = await api<{ url?: string }>(path, {
        method: "POST",
        signal: request.signal,
        body: JSON.stringify({ ...selected.request, authorize }),
      });
      if (request.signal.aborted) return;
      if (result.url) setUrl(result.url);
      else setFeedback("ok");
    } catch {
      if (!request.signal.aborted) setFeedback("failed");
    } finally {
      if (!request.signal.aborted) setBusy(false);
    }
  }
  if (!available.length && !deployment.isError) return null;
  return (
    <details>
      <summary>{t("OIDC 登录检查", "OIDC sign-in checks")}</summary>
      {deployment.isError && (
        <Problem retry={deployment.refetch}>
          {t("无法读取部署提供方。", "Could not load deployment providers.")}
        </Problem>
      )}
      {!!available.length && (
        <>
          <label>
            {t("身份提供方", "Identity provider")}{" "}
            <select
              value={selected.key}
              onChange={(e) => setKey(e.target.value)}
            >
              {available.map((p) => (
                <option key={p.key} value={p.key}>
                  {p.request.deployment
                    ? t(
                        `${localizedOidcName(p.label)}（环境变量）`,
                        `${p.label} (env)`,
                      )
                    : localizedOidcName(p.label)}
                </option>
              ))}
            </select>
          </label>
          <p>
            {t(
              "发现检查核对 issuer、密钥与授权端点。账号测试会让你在新标签页授权并验证身份令牌。两项测试均不保存草稿或绑定账号。",
              "Discovery checks the issuer, keys and endpoints. The account test opens the provider in a new tab and verifies its ID token. Both checks leave your draft and accounts untouched.",
            )}
          </p>
          <div className="inline-actions">
            <Button
              className="secondary"
              disabled={busy}
              onPress={() => void test(false)}
            >
              {t("测试发现配置", "Test discovery")}
            </Button>
            <Button
              className="secondary"
              disabled={busy}
              onPress={() => void test(true)}
            >
              {t("测试账号授权", "Test account authorization")}
            </Button>
          </div>
          {busy && (
            <p role="status">{t("正在联系提供方…", "Contacting provider…")}</p>
          )}
          {url && (
            <a
              className="text-action"
              href={url}
              target="_blank"
              rel="noopener noreferrer"
            >
              {t(
                "前往提供方授权（新标签页）",
                "Authorize at provider (new tab)",
              )}
            </a>
          )}
          {feedback === "ok" && (
            <p role="status">
              {t(
                "发现文档、签名密钥与端点检查通过。",
                "Discovery document, signing keys and endpoints verified.",
              )}
            </p>
          )}
          {feedback === "failed" && (
            <Problem>
              {t(
                "无法验证提供方。请检查 SITE_BASE、issuer、客户端配置和服务端网络。",
                "Could not verify the provider. Check SITE_BASE, issuer, client settings and server connectivity.",
              )}
            </Problem>
          )}
        </>
      )}
    </details>
  );
}
