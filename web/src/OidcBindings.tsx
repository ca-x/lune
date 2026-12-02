import { localizedOidcName } from "./messages";
import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { api, useApi } from "./api";
import { Button, Problem } from "./ui";
import IdentityDialog from "./IdentityDialog";
import { useText } from "./preferences";

type Binding = { id: string; issuer: string };
type Methods = { bindings: Binding[]; localSession: boolean };
const base = "/api/auth/oidc";
export default function OidcBindings({ accountKey }: { accountKey: string }) {
  const t = useText(),
    headers = { "X-Lune-Account": accountKey };
  const methods = useQuery({
    queryKey: [base, accountKey],
    queryFn: ({ signal }) =>
      api<Methods>(`${base}/bindings`, { headers, signal, cache: "no-store" }),
    staleTime: 0,
    gcTime: 0,
  });
  const providers = useApi<{ oidc: { id: string; name: string }[] }>(
    "/api/auth/providers",
  );
  const [pending, setPending] = useState(false),
    [remove, setRemove] = useState<Binding>();
  const [status, setStatus] = useState(
    () => new URLSearchParams(location.search).get("oidc") || "",
  );
  const heading = useRef<HTMLHeadingElement>(null);
  const returned = useRef(status === "linked" || status === "failed");
  useEffect(() => {
    if (!returned.current || !methods.data) return;
    returned.current = false;
    heading.current?.focus();
    const url = new URL(window.location.href);
    url.searchParams.delete("oidc");
    window.history.replaceState(window.history.state, "", url);
  }, [methods.data]);
  useEffect(() => {
    if (status === "removed" && !pending) heading.current?.focus();
  }, [status, pending]);
  async function act(path: string, data: unknown) {
    setPending(true);
    setStatus("");
    try {
      const result = await api<{ url?: string }>(`${base}/${path}`, {
        method: "POST",
        headers,
        body: JSON.stringify(data),
      });
      if (path === "bind") {
        if (result.url) location.assign(result.url);
        else setStatus("failed");
        return;
      }
      await methods.refetch();
      setRemove(undefined);
      setStatus("removed");
    } catch {
      setStatus("failed");
      setRemove(undefined);
    } finally {
      setPending(false);
    }
  }
  if (
    !methods.isError &&
    !methods.data?.bindings.length &&
    !providers.data?.oidc.length &&
    !status
  )
    return null;
  return (
    <section
      className="track-panel account-fields"
      aria-labelledby="oidc-heading"
    >
      <h2 id="oidc-heading" ref={heading} tabIndex={-1}>
        {t("外部账号", "Linked accounts")}
      </h2>
      {methods.isError ? (
        <Problem retry={methods.refetch}>
          {t("无法读取绑定信息。", "Could not load linked accounts.")}
        </Problem>
      ) : (
        methods.data && (
          <>
            {methods.data?.bindings.map((b) => (
              <div key={b.id}>
                <p dir="auto">
                  {b.issuer} · {b.id.slice(-8)}
                </p>
                <Button
                  className="secondary"
                  disabled={!methods.data.localSession || pending}
                  onPress={() => setRemove(b)}
                >
                  {t("解除绑定", "Unlink account")}
                </Button>
              </div>
            ))}
            {methods.data?.localSession ? (
              <>
                {providers.data?.oidc.map((p) => (
                  <Button
                    key={p.id}
                    className="secondary"
                    disabled={pending}
                    onPress={() => void act("bind", { provider: p.id })}
                  >
                    {t(`绑定 ${localizedOidcName(p.name)}`, `Link ${p.name}`)}
                  </Button>
                ))}
              </>
            ) : (
              <p>
                {t(
                  "请先设置本地密码，再使用密码登录以管理绑定。",
                  "Set a local password if needed, then sign in with it to manage linked accounts.",
                )}
              </p>
            )}
          </>
        )
      )}
      {status === "failed" && (
        <Problem>
          {t(
            "操作未完成。请确认使用原密码会话，且外部账号未绑定其他用户。",
            "Could not complete the request. Use the original password session and an external account that is available to link.",
          )}
        </Problem>
      )}
      {status === "linked" && (
        <p role="status">{t("账号已绑定。", "Account linked.")}</p>
      )}
      {status === "removed" && (
        <p role="status">{t("绑定已解除。", "Account unlinked.")}</p>
      )}
      {remove && (
        <IdentityDialog
          title={t("解除账号绑定？", "Unlink this account?")}
          busy={pending}
          onDismiss={() => setRemove(undefined)}
        >
          <p dir="auto">
            {remove.issuer} · {remove.id.slice(-8)}
          </p>
          <p>
            {t(
              "其他设备需要重新登录。当前设备可继续使用密码登录。",
              "Other sessions will be signed out. You can still sign in with your local password.",
            )}
          </p>
          <footer>
            <Button
              className="secondary"
              disabled={pending}
              onPress={() => setRemove(undefined)}
            >
              {t("取消", "Cancel")}
            </Button>
            <Button
              className="primary"
              disabled={pending}
              onPress={() => void act("unbind", { id: remove.id })}
            >
              {t("确认解除", "Confirm unlink")}
            </Button>
          </footer>
        </IdentityDialog>
      )}
    </section>
  );
}
