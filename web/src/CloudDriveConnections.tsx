import { useState, type FormEvent } from "react";
import { Plus } from "lucide-react";
import { ApiError, message, query } from "./api";
import { type PersonalLibraryKind } from "./CloudLibrarySettings";
import { downloadApi } from "./DownloadAction";
import { ListSkeleton } from "./ListSkeleton";
import { useText } from "./preferences";
import { Button, Problem, TextInput } from "./ui";

export type CloudInstance = { id: string; name: string };
type Attempt = { attempt: string; url: string };
type Change = (id: string, action: "save" | "remove") => Promise<void>;

function connectionError(error: unknown, t: ReturnType<typeof useText>) {
  if (error instanceof ApiError && error.status === 422) {
    return t("网盘拒绝了连接。请检查凭据和读取权限。", "The drive rejected the connection. Check the credentials and read permissions.");
  }
  return message(error);
}

function Connect({ kind, user, editing, finished, close }: {
  kind: PersonalLibraryKind;
  user: string;
  editing?: CloudInstance;
  finished: (id: string) => Promise<void>;
  close: () => void;
}) {
  const t = useText();
  const [attempt, setAttempt] = useState<Attempt>();
  const [name, setName] = useState(editing?.name ?? "");
  const [appKey, setAppKey] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const dropbox = kind === "dropbox";
  const prefix = `/api/file-library/${kind}`;
  const address = query(`${prefix}/instances${editing ? `/${encodeURIComponent(editing.id)}` : ""}`, { expectedUser: user });
  const authorization = query(`${prefix}/authorize`, { expectedUser: user });
  const ids = { help: "cloud-connect-help", heading: "cloud-connect-heading" };
  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const data = new FormData(event.currentTarget);
    const read = (key: string) => String(data.get(key) ?? "").trim();
    setBusy(true);
    setError("");
    try {
      if (dropbox && !attempt) {
        const result = await downloadApi<Attempt>(user, authorization, { method: "POST", body: JSON.stringify({
          name: name.trim(), appKey: appKey.trim(), instance: editing?.id,
        }) });
        setAttempt(result);
        return;
      }
      const settings = attempt ? { attempt: attempt.attempt, code: read("code") }
        : { name: name.trim(), clientId: read("clientId"), clientSecret: read("clientSecret") };
      const result = await downloadApi<CloudInstance>(user, address, { method: editing ? "PUT" : "POST", body: JSON.stringify(settings) });
      await finished(result.id);
    } catch (err) {
      if (attempt) setAttempt(undefined);
      setError(connectionError(err, t));
    } finally {
      setBusy(false);
    }
  }
  return (
    <form className="cloud-connect" method="post" action={dropbox && !attempt ? authorization : address} onSubmit={submit}
      aria-labelledby={ids.heading} aria-describedby={ids.help} aria-busy={busy}>
      <h3 id={ids.heading}>{editing ? t("更新连接", "Update connection") : t("添加账号", "Add account")}</h3>
      {attempt ? <>
        <p id={ids.help}>
          {t("在 Dropbox 授权页面允许读取，然后将显示的授权码粘贴回来。", "Allow read access in Dropbox, then paste the authorization code shown there.")}
        </p>
        <a className="text-action" href={attempt.url} target="_blank" rel="noreferrer">
          {t("前往 Dropbox 授权（新标签页）", "Authorize with Dropbox (new tab)")}
        </a>
        <label>{t("授权码", "Authorization code")}
          <TextInput name="code" type="password" autoComplete="one-time-code" autoFocus required maxLength={4096} />
        </label>
      </> : <>
        <p id={ids.help}>{dropbox
          ? t("在 Dropbox 创建 Scoped access 应用，启用 files.metadata.read 和 files.content.read，再填入应用的 App key。", "Create a Dropbox Scoped access app, enable files.metadata.read and files.content.read, then enter its App key.")
          : t("填写你的 123 云盘开放平台应用的 Client ID 和 Client Secret。应用须能读取目录和下载文件。", "Use the Client ID and Client Secret from your 123 Cloud Drive Open Platform application. The app needs directory and download access.")}{" "}
          <a className="text-action" href={dropbox ? "https://www.dropbox.com/developers/apps" : "https://123yunpan.yuque.com/org-wiki-123yunpan-muaork/cr6ced"}
            target="_blank" rel="noreferrer">{dropbox ? t("打开开发者平台（新标签页）", "Open the developer console (new tab)")
              : t("查看开放平台文档（新标签页）", "Open platform documentation (new tab)")}</a>
        </p>
        <label>{t("显示名称", "Display name")}
          <TextInput name="name" value={name} onChange={event => setName(event.target.value)} autoFocus required maxLength={128} />
        </label>
        {dropbox ? <label>App key
          <TextInput name="appKey" value={appKey} onChange={event => setAppKey(event.target.value)} required maxLength={256}
            pattern="[A-Za-z0-9_\-]+" autoComplete="off" autoCapitalize="none" spellCheck={false} />
        </label> : <>
          <label>Client ID
            <TextInput name="clientId" required maxLength={256} pattern="[A-Za-z0-9_\-]+" autoComplete="off" autoCapitalize="none" spellCheck={false} />
          </label>
          <label>Client Secret
            <TextInput name="clientSecret" type="password" autoComplete="new-password" required maxLength={4096} />
          </label>
        </>}
      </>}
      {error && <Problem>{error}</Problem>}
      <div className="cloud-connections-actions">
        <Button type="submit" className="primary" disabled={busy}>
          {busy ? t("正在验证…", "Checking…") : dropbox && !attempt ? t("生成授权链接", "Create authorization link")
            : editing ? t("验证并更新", "Verify and update") : t("验证并添加", "Verify and add")}
        </Button>
        <Button type="button" className="secondary" disabled={busy} onPress={close}>{t("取消", "Cancel")}</Button>
      </div>
    </form>
  );
}

export function CloudDriveConnections({ kind, user, instances, selected, choose, changed }: {
  kind: PersonalLibraryKind;
  user: string;
  instances: readonly CloudInstance[] | undefined;
  selected?: string;
  choose: (id: string) => void;
  changed: Change;
}) {
  const t = useText();
  const [editing, edit] = useState<string>();
  const [removing, setRemoving] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const editRow = instances?.find(({ id }) => id === editing);
  const openForm = editing === "" || !!editRow;
  async function remove(id: string) {
    setBusy(true);
    setError("");
    try {
      await downloadApi(user, query(`/api/file-library/${kind}/instances/${encodeURIComponent(id)}`, { expectedUser: user }), { method: "DELETE" });
      await changed(id, "remove");
      if (id === editing) edit(undefined);
      setRemoving(undefined);
    } catch (err) {
      setError(connectionError(err, t));
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="cloud-connections" aria-labelledby="cloud-connections-heading">
      <header>
        <h2 id="cloud-connections-heading">{t("我的账号", "My accounts")}</h2>
        {instances && <Button type="button" className="secondary" onPress={() => edit("")}>
          <Plus size={16} aria-hidden />{t("添加账号", "Add account")}
        </Button>}
      </header>
      {!instances ? <ListSkeleton count={2} label={t("正在加载网盘账号…", "Loading drive accounts…")} />
        : instances.length === 0 ? <p>{t("添加账号后，即可浏览其中的视频。", "Add an account to browse its videos.")}</p>
        : <ul role="list">
          {instances.map(({ id, name }) => <li key={id}>
            <Button type="button" className="text-action cloud-account-name" aria-current={id === selected ? "true" : undefined}
              onPress={() => choose(id)}><span dir="auto">{name}</span></Button>
            {removing === id ? <div className="cloud-connections-actions" role="group" aria-label={t(`移除 ${name}`, `Remove ${name}`)}>
              <Button type="button" className="secondary" disabled={busy} onPress={() => void remove(id)}>{t("确认移除", "Remove account")}</Button>
              <Button type="button" className="text-action" disabled={busy} onPress={() => setRemoving(undefined)}>{t("取消", "Cancel")}</Button>
            </div> : <div className="cloud-connections-actions">
              <Button type="button" className="text-action" onPress={() => edit(id)} aria-label={kind === "dropbox"
                ? t(`重新授权 ${name}`, `Reauthorize ${name}`) : t(`更新 ${name} 的凭据`, `Update credentials for ${name}`)}>
                {kind === "dropbox" ? t("重新授权", "Reauthorize") : t("更新凭据", "Update credentials")}
              </Button>
              <Button type="button" className="text-action" onPress={() => { setError(""); setRemoving(id); }}
                aria-label={t(`移除 ${name}`, `Remove ${name}`)}>{t("移除", "Remove")}</Button>
            </div>}
          </li>)}
        </ul>}
      {error && <Problem>{error}</Problem>}
      {openForm && <Connect key={editing} kind={kind} user={user} editing={editRow} close={() => edit(undefined)} finished={async id => {
        await changed(id, "save");
        edit(undefined);
      }} />}
    </section>
  );
}
