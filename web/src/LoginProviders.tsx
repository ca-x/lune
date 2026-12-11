import { useId, useState, type FormEvent } from "react";
import { Copy, LockKeyhole, Plus } from "lucide-react";
import { ApiError, api, client, message, useApi } from "./api";
import IdentityDialog from "./IdentityDialog";
import { ListSkeleton } from "./ListSkeleton";
import { localizedOidcName } from "./messages";
import { useText } from "./preferences";
import { Button, Empty, Problem, TextInput } from "./ui";
import "./login-providers.css";

const resource = "/api/admin/login-providers";
type Protocol = "oidc" | "github";
type Preset = "google" | "github" | "custom";
type Provider = {
  id: string;
  name: string;
  protocol: Protocol;
  issuer: string;
  clientId: string;
  callback: string;
  enabled: boolean;
  enableRegistration: boolean;
  hasSecret: boolean;
  managed: boolean;
};
type Directory = { revision: string; site: string | null; providers: Provider[] };

function availableId(base: string, providers: Provider[]) {
  let id = base;
  let suffix = 2;
  while (providers.some((provider) => provider.id === id)) id = `${base}-${suffix++}`;
  return id;
}

function ProviderEditor({ directory, provider, dismiss, save, busy, error }: {
  directory: Directory;
  provider?: Provider;
  dismiss: () => void;
  save: (fields: Record<string, unknown>) => void;
  busy: boolean;
  error: string;
}) {
  const t = useText();
  const [preset, setPreset] = useState<Preset | "">("");
  const [id, setId] = useState(provider?.id ?? "");
  const [issuer, setIssuer] = useState(provider?.issuer ?? "");
  const [name, setName] = useState(provider?.name ?? "");
  const [copied, setCopied] = useState(false);
  const callbackId = useId();
  const github = provider ? provider.protocol === "github" : preset === "github";
  const callback = provider?.callback || `${directory.site ?? ""}/api/auth/oidc/callback/${id}`;

  function choose(value: Preset) {
    setPreset(value);
    setName(value === "google" ? "Google" : value === "github" ? "GitHub" : "");
    setIssuer(value === "google" ? "https://accounts.google.com" : value === "github" ? "https://github.com" : "");
    setId(availableId(value === "custom" ? "oidc" : value, directory.providers));
    setCopied(false);
  }

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const fields = new FormData(event.currentTarget);
    const secret = String(fields.get("clientSecret") ?? "");
    save({ action: "save", create: !provider, id, name, issuer, protocol: github ? "github" : "oidc", clientId: fields.get("clientId"),
      ...(secret ? { clientSecret: secret } : {}), enabled: fields.has("enabled"), enableRegistration: fields.has("enableRegistration") });
  }

  return <IdentityDialog title={provider ? t("编辑登录提供商", "Edit login provider") : t("添加登录提供商", "Add login provider")} onDismiss={dismiss} busy={busy} className="login-provider-dialog">
    <form onSubmit={submit}>
      {!provider && <label>{t("提供商类型", "Provider type")}
        <select value={preset} onChange={(event) => choose(event.target.value as Preset)}>
          <option value="" disabled>{t("选择类型", "Select a type")}</option>
          <option value="google">Google · OIDC</option>
          <option value="github">GitHub · OAuth</option>
          <option value="custom">{t("自定义 OIDC", "Custom OIDC")}</option>
        </select>
      </label>}
      {(provider || preset) && <>
        <div className="login-provider-fields">
          <label>{t("登录按钮名称", "Sign-in button name")}
            <TextInput value={name} required maxLength={128} onChange={(event) => setName(event.target.value)} />
          </label>
          <label>{t("配置标识", "Provider ID")}
            <TextInput value={id} required readOnly={Boolean(provider)} onChange={(event) => { setId(event.target.value); setCopied(false); }} pattern="[a-zA-Z0-9_\-]{1,64}" maxLength={64} />
          </label>
        </div>
        {!github && <label>{t("OIDC 发行者地址", "OIDC issuer URL")}
          <TextInput type="url" value={issuer} onChange={(event) => setIssuer(event.target.value)} required autoComplete="off" />
        </label>}
        <div className="login-provider-callback-field">
          <label htmlFor={callbackId}>{t("在提供商处填写的回调地址", "Callback URL to register with the provider")}</label>
          <div className="login-provider-callback">
            <TextInput id={callbackId} value={callback} readOnly onFocus={(event) => event.currentTarget.select()} />
            <Button className="secondary" type="button" disabled={!id || !directory.site} onPress={async () => {
              try { await navigator.clipboard.writeText(callback); setCopied(true); }
              catch { setCopied(false); }
            }}><Copy size={16} aria-hidden />{copied ? t("已复制", "Copied") : t("复制", "Copy")}</Button>
          </div>
        </div>
        <label>{t("客户端 ID", "Client ID")}
          <TextInput name="clientId" defaultValue={provider?.clientId} required maxLength={512} autoComplete="off" />
        </label>
        <label>{t("客户端密钥", "Client secret")}
          <TextInput name="clientSecret" type="password" autoComplete="new-password" maxLength={4096} required={github && !provider?.hasSecret} />
          <small>{provider?.hasSecret ? t("留空会继续使用已保存的密钥。", "Leave blank to keep the saved secret.") : github ? t("GitHub OAuth 应用必填。", "Required for a GitHub OAuth app.") : t("公开客户端可留空。", "Public clients can leave this blank.")}</small>
        </label>
        <div className="login-provider-switches">
          <label className="identity-check"><input type="checkbox" name="enabled" defaultChecked={provider?.enabled ?? true} />{t("在登录页显示", "Show on the sign-in page")}</label>
          <label className="identity-check"><input type="checkbox" name="enableRegistration" defaultChecked={provider?.enableRegistration ?? false} />{t("允许通过此提供商创建账号", "Allow account creation with this provider")}</label>
        </div>
      </>}
      {error && <Problem>{error}</Problem>}
      <footer>
        <Button className="secondary" type="button" onPress={dismiss} disabled={busy}>{t("取消", "Cancel")}</Button>
        <Button className="primary" type="submit" disabled={busy || (!provider && !preset)}>{busy ? t("正在保存…", "Saving…") : t("保存提供商", "Save provider")}</Button>
      </footer>
    </form>
  </IdentityDialog>;
}

export default function LoginProviders() {
  const t = useText();
  const list = useApi<Directory>(resource);
  const [edit, setEdit] = useState<Provider | "add">();
  const [remove, setRemove] = useState<Provider>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [status, setStatus] = useState("");
  const [formRevision, setFormRevision] = useState("");
  function open(mode: "edit" | "remove", provider: Provider | "add") {
    setFormRevision(list.data?.revision ?? "");
    if (mode === "remove" && provider !== "add") setRemove(provider);
    else setEdit(provider);
  }
  function dismiss() { setEdit(undefined); setRemove(undefined); setError(""); }
  async function save(change: Record<string, unknown>) {
    if (!list.data || busy) return;
    setBusy(true);
    setStatus("");
    setError("");
    try {
      const data = await api<Directory>(resource, { method: "PATCH", body: JSON.stringify({ revision: formRevision, ...change }) });
      client.setQueryData([resource], data);
      void client.invalidateQueries({ queryKey: ["/api/admin/config_file"] });
      void client.invalidateQueries({ queryKey: ["/api/auth/providers"] });
      dismiss();
      setStatus(change.action === "remove" ? t("提供商已移除。", "Provider removed.") : t("提供商已保存。", "Provider saved."));
    } catch (cause) {
      setError(cause instanceof ApiError && cause.status === 412 ? t("配置已在另一个页面更新。请关闭窗口并核对最新配置。", "Settings changed in another window. Close this dialog and review the current settings.") : message(cause));
      if (cause instanceof ApiError && cause.status === 412) void list.refetch();
    } finally { setBusy(false); }
  }
  return <section className="admin-section login-providers" aria-labelledby="login-providers-title">
    <header>
      <div><h2 id="login-providers-title">{t("登录提供商", "Login providers")}</h2>
        <p>{t("管理本站可用的外部登录方式。", "Manage external sign-in options for this site.")}</p></div>
      {list.data && <Button className="primary" onPress={() => open("edit", "add")}><Plus size={17} aria-hidden />{t("添加提供商", "Add provider")}</Button>}
    </header>
    {list.isPending && <ListSkeleton count={3} label={t("正在读取登录提供商…", "Loading login providers…")} />}
    {list.isError && <Problem retry={list.refetch}>{message(list.error)}</Problem>}
    {list.data && <>
      {!list.data.site && <Problem>{t("配置 HTTPS 站点地址（SITE_BASE）后，提供商才能接收登录回调。", "Set the HTTPS site address (SITE_BASE) to receive sign-in callbacks.")}</Problem>}
      {!list.data.providers.length ? <Empty figure="access" title={t("尚未配置登录提供商", "No login providers configured")} /> : <ul>
        {list.data.providers.map((provider) => <li key={provider.id}>
          <div>
            <h3>{localizedOidcName(provider.name)}</h3>
            <p>{provider.protocol === "github" ? "OAuth" : "OIDC"} · {provider.enabled ? t("已启用", "Enabled") : t("已停用", "Disabled")}</p>
            <small dir="auto">{provider.issuer}</small>
          </div>
          {provider.managed ? <span className="provider-managed"><LockKeyhole size={15} aria-hidden />{t("部署托管", "Deployment managed")}</span> : <div className="provider-actions">
            <Button className="secondary" onPress={() => open("edit", provider)} aria-label={t(`编辑 ${provider.name}`, `Edit ${provider.name}`)}>{t("编辑", "Edit")}</Button>
            <Button className="secondary" onPress={() => open("remove", provider)} aria-label={t(`移除 ${provider.name}`, `Remove ${provider.name}`)}>{t("移除", "Remove")}</Button>
          </div>}
        </li>)}
      </ul>}
      {edit && <ProviderEditor directory={list.data} provider={edit === "add" ? undefined : edit} dismiss={dismiss} save={save} busy={busy} error={error} />}
      {remove && <IdentityDialog title={t(`移除 ${remove.name}？`, `Remove ${remove.name}?`)} onDismiss={dismiss} busy={busy}>
        <p>{t("此入口将从登录页移除。已使用它创建的账号仍可通过本地密码或其他已绑定的提供商登录。", "This sign-in option will be removed. Existing accounts can still use a local password or another linked provider.")}</p>
        {error && <Problem>{error}</Problem>}
        <footer><Button className="secondary" disabled={busy} onPress={dismiss}>{t("取消", "Cancel")}</Button><Button className="identity-danger" disabled={busy} onPress={() => void save({ action: "remove", id: remove.id })}>{t("确认移除", "Remove provider")}</Button></footer>
      </IdentityDialog>}
    </>}
    <p role="status">{status}</p>
  </section>;
}
