import { localizedOidcName } from "./messages";
import { useEffect, useRef, useState } from "react";
import { ApiError, post, useApi } from "./api";
import { useText } from "./preferences";
import { ArrowUpRight, KeyRound, Send } from "lucide-react";
import { Button, Problem } from "./ui";
import IdentityDialog from "./IdentityDialog";

type Providers = {
  oidc: { id: string; name: string }[];
  telegram: boolean;
  autoLogin?: string;
};
type Failure = "denied" | "failed" | "magic" | null;

export default function FederatedLogin() {
  const t = useText(),
    lock = useRef(false);
  const manual = useRef(
    Boolean(window.location.hash) ||
      ["method", "federation"].some((k) =>
        new URLSearchParams(window.location.search).has(k),
      ),
  );
  const providers = useApi<Providers>("/api/auth/providers");
  const [token, setToken] = useState("");
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<Failure>(null);

  useEffect(() => {
    function readReturn() {
      const url = new URL(window.location.href);
      const error = url.searchParams.get("federation");
      if (error === "denied" || error === "failed") {
        setFailure(error);
        url.searchParams.delete("federation");
        url.searchParams.set("method", "local");
      }
      if (url.pathname === "/login" && url.hash.startsWith("#telegram=")) {
        const value = url.hash.slice("#telegram=".length);
        if (/^[A-Za-z0-9_-]{43}$/.test(value)) {
          setToken(value);
          setFailure(null);
        } else {
          setToken("");
          setFailure("magic");
        }
        url.hash = "";
      }
      if (url.href !== window.location.href)
        window.history.replaceState(window.history.state, "", url);
    }
    readReturn();
    window.addEventListener("hashchange", readReturn);
    return () => window.removeEventListener("hashchange", readReturn);
  }, []);

  useEffect(() => {
    const id = providers.data?.autoLogin;
    if (manual.current || !id || !providers.data?.oidc.some((p) => p.id === id))
      return;
    manual.current = true;
    window.location.replace(
      `/api/auth/oidc/login?provider=${encodeURIComponent(id)}`,
    );
  }, [providers.data]);

  async function confirm() {
    if (!token || lock.current) return;
    lock.current = true;
    setBusy(true);
    try {
      await post("/api/telegram/verify", { token });
      window.location.replace("/");
    } catch (error) {
      lock.current = false;
      setBusy(false);
      setToken("");
      setFailure(
        error instanceof ApiError && error.status === 403 ? "denied" : "magic",
      );
    }
  }

  const data = providers.data;
  if (
    !token &&
    !failure &&
    !data?.telegram &&
    !data?.oidc.length &&
    !providers.isError
  )
    return null;
  return (
    <section
      className="federated-login"
      aria-label={t("其他登录方式", "Other sign-in options")}
    >
      <h2>{t("其他登录方式", "Other sign-in options")}</h2>
      {failure && (
        <Problem>
          {failure === "denied"
            ? t(
                "此账号没有站点访问权限。",
                "This account does not have access to the site.",
              )
            : failure === "magic"
              ? t(
                  "请在发起登录的浏览器中打开 Telegram 链接。如果链接已失效，请重新登录。",
                  "Open the Telegram link in the browser where you started. If the link has expired, sign in again.",
                )
              : t(
                  "外部登录未完成，请重试。",
                  "Sign-in did not finish. Please try again.",
                )}
        </Problem>
      )}
      {data?.oidc.map((provider) => (
        <a
          key={provider.id}
          className="federated-option"
          href={`/api/auth/oidc/login?provider=${encodeURIComponent(provider.id)}`}
        >
          <KeyRound size={17} aria-hidden />
          <span>
            {t(
              `使用 ${localizedOidcName(provider.name)} 登录`,
              `Continue with ${provider.name}`,
            )}
          </span>
          <ArrowUpRight size={16} aria-hidden />
        </a>
      ))}
      {data?.telegram && (
        <a className="federated-option" href="/api/telegram/login">
          <Send size={17} aria-hidden />
          <span>{t("使用 Telegram 登录", "Continue with Telegram")}</span>
          <ArrowUpRight size={16} aria-hidden />
        </a>
      )}
      {providers.isError && (
        <Problem retry={() => void providers.refetch()}>
          {t("登录方式加载失败。", "Could not load sign-in options.")}
        </Problem>
      )}
      {token && (
        <IdentityDialog
          title={t("确认使用 Telegram 登录", "Confirm Telegram sign-in")}
          onDismiss={() => setToken("")}
          busy={busy}
        >
          <p>
            {t(
              "在此浏览器中登录与该 Telegram 链接关联的账号。",
              "Sign in to this browser with the account linked to this Telegram message.",
            )}
          </p>
          <footer>
            <Button
              className="secondary"
              disabled={busy}
              onPress={() => setToken("")}
            >
              {t("取消", "Cancel")}
            </Button>
            <Button className="primary" disabled={busy} onPress={confirm}>
              {busy
                ? t("正在登录…", "Signing in…")
                : t("确认登录", "Confirm sign-in")}
            </Button>
          </footer>
        </IdentityDialog>
      )}
    </section>
  );
}
