import { localizedOidcName } from "./messages";
import { useEffect, useRef, useState, type FormEvent } from "react";
import { ApiError, message, post, useApi } from "./api";
import { useText } from "./preferences";
import { ArrowRight, ArrowUpRight, KeyRound, Send } from "lucide-react";
import { Button, Problem, TextInput, Waiting } from "./ui";
import IdentityDialog from "./IdentityDialog";

type Providers = {
  oidc: { id: string; name: string }[];
  telegram: boolean;
  autoLogin?: string;
  setupUsername?: string;
};
type Failure = "denied" | "failed" | "magic" | null;

function loginUrl(id: string) {
  return `/api/auth/oidc/login?provider=${encodeURIComponent(id)}`;
}

export function OwnerSetup() {
  const t = useText();
  const providers = useApi<Providers>("/api/auth/providers");
  const params = new URLSearchParams(window.location.search);
  const returned = params.has("federation") || params.has("setup") || params.has("method");
  const started = useRef(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const data = providers.data;
  const provider = data?.oidc[0];
  useEffect(() => {
    if (returned || started.current || !data?.autoLogin || data.setupUsername) return;
    started.current = true;
    window.location.replace(loginUrl(data.autoLogin));
  }, [data, returned]);

  async function finish(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const form = new FormData(event.currentTarget);
    const secret = String(form.get("password") ?? "");
    setError("");
    if (Array.from(secret.trim()).length < 12 || new TextEncoder().encode(secret).length > 1024) {
      setError(t("密码至少需要 12 个字符，且不能超过 1024 字节。", "Use at least 12 characters and at most 1,024 bytes."));
      return;
    }
    if (secret !== form.get("confirmPassword")) {
      setError(t("两次输入的密码不一致。", "Passwords do not match."));
      return;
    }
    await complete({ password: secret, confirmPassword: secret });
  }

  async function complete(body: Record<string, unknown>) {
    if (busy) return;
    setError("");
    setBusy(true);
    try {
      await post("/api/auth/oidc/setup", body);
      window.location.replace("/");
    } catch (cause) {
      const expired = cause instanceof ApiError && [401, 403].includes(cause.status);
      setError(expired ? t("建站验证已失效，请重新验证外部账号。", "Setup verification expired. Verify your external account again.") : message(cause));
      if (expired) void providers.refetch();
    } finally {
      setBusy(false);
    }
  }

  return <>
    <h1>{data?.setupUsername ? t("设置站长密码", "Set the site owner password") : t("初始化站点", "Set up your site")}</h1>
    {providers.isPending && <Waiting />}
    {providers.isError && <Problem retry={providers.refetch}>{t("无法读取登录方式。", "Could not load sign-in options.")}</Problem>}
    {data?.setupUsername ? <>
      <p>{t("已验证站长身份。此密码也可用于外部登录服务不可用时恢复访问。", "Your identity is verified. Keep this password for access if the external sign-in provider is unavailable.")}</p>
      <form onSubmit={finish}>
        <label>{t("本地登录用户名", "Local username")}<TextInput name="username" value={data.setupUsername} autoComplete="username" readOnly /></label>
        <label>{t("新密码", "New password")}
          <TextInput type="password" name="password" required minLength={12} autoComplete="new-password" aria-describedby="owner-setup-secret-hint" />
          <small id="owner-setup-secret-hint">{t("至少 12 个字符", "At least 12 characters")}</small>
        </label>
        <label>{t("确认密码", "Confirm password")}
          <TextInput type="password" name="confirmPassword" required autoComplete="new-password" />
        </label>
        {error && <Problem>{error}</Problem>}
        <div className="owner-setup-actions">
          <Button className="primary" type="submit" disabled={busy}>
            {busy ? t("正在处理…", "Please wait…") : t("保存并进入站点", "Save and open site")}<ArrowRight size={17} aria-hidden />
          </Button>
          <Button className="secondary" type="button" disabled={busy} onPress={() => void complete({ defer: true })}>
            {t("稍后设置", "Set later")}
          </Button>
        </div>
      </form>
    </> : data && <>
      {params.get("federation") === "denied" ? <Problem>{t("当前外部账号没有建站权限。请换用部署方指定的账号。", "This external account is not authorized to set up the site. Sign in with an approved account.")}</Problem>
        : (returned || error) && <Problem>{error || t("验证未完成，请重新验证外部账号。", "Verification did not finish. Verify your external account again.")}</Problem>}
      {provider ? <>
        <p>{t("先验证身份。你可以现在或稍后设置用于恢复访问的本地密码。", "Verify your identity first. You can set a local recovery password now or later.")}</p>
        <a className="federated-option" href={loginUrl(provider.id)}><KeyRound size={17} aria-hidden />
          <span>{t(`使用 ${localizedOidcName(provider.name)} 验证`, `Verify with ${provider.name}`)}</span><ArrowUpRight size={16} aria-hidden />
        </a>
      </> : <Problem retry={providers.refetch}>{t("建站所需的登录提供商不可用，请检查部署配置。", "The setup provider is unavailable. Check the deployment configuration.")}</Problem>}
    </>}
  </>;
}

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
      loginUrl(id),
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
          href={loginUrl(provider.id)}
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
