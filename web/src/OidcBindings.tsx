import { localizedOidcName } from "./messages";
import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { api, clearAuthenticatedSession, message, post, query } from "./api";
import { Button, Problem, TextInput } from "./ui";
import IdentityDialog from "./IdentityDialog";
import { ListSkeleton } from "./ListSkeleton";
import { useText } from "./preferences";

type Binding = { id: string; issuer: string };
type Methods = {
  bindings: Binding[];
  providers: { id: string; name: string }[];
  siteReady: boolean;
  localSession: boolean;
  allowed?: boolean;
};
const base = "/api/auth/oidc";
export default function OidcBindings({ accountKey, owner, needsPassword, goToPassword }: {
  accountKey: string;
  owner: boolean;
  needsPassword: boolean;
  goToPassword: () => void;
}) {
  const t = useText(),
    headers = { "X-Lune-Account": accountKey };
  const methods = useQuery({
    queryKey: [base, accountKey],
    queryFn: ({ signal }) =>
      api<Methods>(`${base}/bindings`, { headers, signal, cache: "no-store" }),
    staleTime: 0,
    gcTime: 0,
  });
  const [pending, setPending] = useState(false),
    [remove, setRemove] = useState<Binding>();
  const [link, setLink] = useState<Methods["providers"][number]>();
  const [error, setError] = useState("");
  const inFlight = useRef(false);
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
    if (inFlight.current) return;
    inFlight.current = true;
    setPending(true);
    setStatus("");
    setError("");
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
    } catch (cause) {
      if (owner || path === "unbind") setError(message(cause));
      else setStatus("failed");
    } finally {
      inFlight.current = false;
      setPending(false);
    }
  }
  async function signInLocally() {
    if (inFlight.current) return;
    inFlight.current = true;
    setPending(true);
    setStatus("");
    try {
      await post("/api/logout", {});
      clearAuthenticatedSession();
      window.location.assign(query("/login", {
        method: "local",
        redirect: "/play-stats?section=account&account=sign-in",
      }));
    } catch {
      setStatus("signout-failed");
      inFlight.current = false;
      setPending(false);
    }
  }
  return (
    <section
      className="track-panel account-fields oidc-accounts"
      aria-labelledby="oidc-heading"
    >
      <h2 id="oidc-heading" ref={heading} tabIndex={-1}>
        {t("外部登录账号", "Linked sign-in accounts")}
      </h2>
      {methods.isPending ? (
        <ListSkeleton count={2} label={t("正在读取外部登录账号…", "Loading linked sign-in accounts…")} />
      ) : methods.isError ? (
        <Problem retry={methods.refetch}>
          {t("无法读取绑定信息。", "Could not load linked accounts.")}
        </Problem>
      ) : owner && methods.data?.allowed !== true ? (
        <p>{t(
          "站长的外部登录绑定尚未开启。部署时可设置 LUNE_OIDC_ALLOW_OWNER_BINDING。",
          "External sign-in for the site owner can be enabled with LUNE_OIDC_ALLOW_OWNER_BINDING.",
        )}</p>
      ) : (
        methods.data && (
          <>
            {!methods.data.bindings.length && methods.data.providers.length > 0 && (
              <p>{t("尚未关联外部登录账号。", "No external sign-in accounts are linked.")}</p>
            )}
            {methods.data.bindings.map((b) => (
              <div key={b.id} className="oidc-account-row">
                <p dir="auto">
                  {b.issuer} · {b.id.slice(-8)}
                </p>
                <Button
                  className="secondary"
                  disabled={!methods.data.siteReady || !methods.data.localSession || pending}
                  onPress={() => { setError(""); setRemove(b); }}
                  aria-label={t(`解除 ${b.issuer} 的绑定`, `Unlink ${b.issuer}`)}
                >
                  {t("解除绑定", "Unlink account")}
                </Button>
              </div>
            ))}
            {!methods.data.siteReady ? (
              <p>{t(
                "站点需要先配置公开的 HTTPS 地址才能管理关联。",
                "This site needs a public HTTPS address before you can manage linked accounts.",
              )}</p>
            ) : !methods.data.providers.length && !methods.data.bindings.length ? (
              <p>{t("站点尚未启用外部登录。", "External sign-in is not enabled for this site.")}</p>
            ) : methods.data.localSession ? (
              <div className="oidc-account-actions">
                {methods.data.providers.map((p) => (
                  <Button
                    key={p.id}
                    className="secondary"
                    disabled={pending}
                    onPress={() => {
                      if (!owner) void act("bind", { provider: p.id });
                      else { setError(""); setLink(p); }
                    }}
                  >
                    {t(`关联 ${localizedOidcName(p.name)}`, `Link ${p.name}`)}
                  </Button>
                ))}
              </div>
            ) : (
              <>
                <p>{needsPassword ? t(
                  "先设置本地密码，再用密码登录，即可关联或解绑。",
                  "Set a local password first, then sign in with it to link or unlink an account.",
                ) : t(
                  "请用本地密码重新登录以管理关联。",
                  "Sign in again with your local password to manage linked accounts.",
                )}</p>
                {needsPassword ? (
                  <Button className="secondary" onPress={goToPassword}>{t("前往密码设置", "Go to password settings")}</Button>
                ) : (
                  <Button className="secondary" disabled={pending} onPress={() => void signInLocally()}>
                    {t("退出并使用密码登录", "Sign out and sign in with a password")}
                  </Button>
                )}
              </>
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
      {status === "signout-failed" && (
        <Problem>{t("无法退出登录，请重试。", "Could not sign out. Try again.")}</Problem>
      )}
      {status === "linked" && (
        <p role="status">{t("账号已绑定。", "Account linked.")}</p>
      )}
      {status === "removed" && (
        <p role="status">{t("绑定已解除。", "Account unlinked.")}</p>
      )}
      {link && <IdentityDialog title={t(`绑定 ${localizedOidcName(link.name)}`, `Link ${link.name}`)} busy={pending} onDismiss={() => setLink(undefined)}>
        <form onSubmit={(event) => {
          event.preventDefault();
          void act("bind", { provider: link.id, currentPassword: new FormData(event.currentTarget).get("currentPassword") });
        }}>
          <p>{t("确认当前站长密码后，将前往提供商选择要绑定的账号。", "Confirm your current password, then choose the account to link at the provider.")}</p>
          <label>{t("当前密码", "Current password")}
            <TextInput type="password" name="currentPassword" autoComplete="current-password" required />
          </label>
          {error && <Problem>{error}</Problem>}
          <footer>
            <Button type="button" className="secondary" disabled={pending} onPress={() => setLink(undefined)}>{t("取消", "Cancel")}</Button>
            <Button type="submit" className="primary" disabled={pending}>{t("继续绑定", "Continue to provider")}</Button>
          </footer>
        </form>
      </IdentityDialog>}
      {remove && (
        <IdentityDialog
          title={t("解除账号绑定？", "Unlink this account?")}
          busy={pending}
          onDismiss={() => setRemove(undefined)}
        >
          <form onSubmit={(event) => {
            event.preventDefault();
            const currentPassword = new FormData(event.currentTarget).get("currentPassword");
            void act("unbind", { id: remove.id, ...(owner ? { currentPassword } : {}) });
          }}>
          <p dir="auto">
            {remove.issuer} · {remove.id.slice(-8)}
          </p>
          <p>
            {t(
              "其他设备需要重新登录。当前设备可继续使用密码登录。",
              "Other sessions will be signed out. You can still sign in with your local password.",
            )}
          </p>
          {owner && <label>{t("当前密码", "Current password")}
            <TextInput type="password" name="currentPassword" autoComplete="current-password" required />
          </label>}
          {error && <Problem>{error}</Problem>}
          <footer>
            <Button
              type="button"
              className="secondary"
              disabled={pending}
              onPress={() => setRemove(undefined)}
            >
              {t("取消", "Cancel")}
            </Button>
            <Button
              type="submit"
              className="primary"
              disabled={pending}
            >
              {t("确认解除", "Confirm unlink")}
            </Button>
          </footer>
          </form>
        </IdentityDialog>
      )}
    </section>
  );
}
