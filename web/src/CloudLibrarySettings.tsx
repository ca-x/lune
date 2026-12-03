import { useEffect, useState, type FormEvent } from "react";
import { ListSkeleton } from "./ListSkeleton";
import { useText } from "./preferences";
import { Button, Problem, TextInput } from "./ui";

type Config = Record<string, unknown>;
type HostedLibraryKind = "openlist" | "xiaoya";
export type PersonalLibraryKind = "dropbox" | "pan123";
export type CloudLibraryKind = HostedLibraryKind | PersonalLibraryKind;
export function cloudLibraryName(kind: CloudLibraryKind, t: ReturnType<typeof useText>) {
  switch (kind) {
    case "openlist": return "OpenList";
    case "xiaoya": return t("小雅", "Xiaoya");
    case "dropbox": return "Dropbox";
    case "pan123": return t("123 云盘", "123 Cloud Drive");
  }
}

export function CloudLibraryInstancesSkeleton({ kind }: { kind: CloudLibraryKind }) {
  const t = useText();
  const provider = cloudLibraryName(kind, t);
  return <ListSkeleton count={3} label={t(`正在加载 ${provider} 连接…`, `Loading ${provider} connections…`)} />;
}

type Instance = {
  id: string;
  name: string;
  url: string;
  token?: string | { stored: true };
  libraryPath: string;
  downloadPath?: string;
  tool?: string;
  shared?: boolean;
  disabled?: boolean;
};

export function CloudLibrarySettings({ kind, mode, config, edit, saved }: {
  kind: HostedLibraryKind;
  mode: "add" | "manage";
  config?: Config;
  edit: (next: Config) => void;
  saved: boolean;
}) {
  const t = useText();
  const [selected, select] = useState("");
  const [error, setError] = useState("");
  const [changed, setChanged] = useState(false);
  useEffect(() => { if (saved) setChanged(false); }, [saved]);
  const field = kind === "openlist" ? "OpenListConfig" : "XiaoyaConfig";
  const group = config?.[field] as { instances?: Instance[] } | undefined;
  const rows = Array.isArray(group?.instances) ? group.instances : [];
  const adding = mode === "add";
  const row = adding ? undefined : rows.find(({ id }) => id === selected);
  const provider = cloudLibraryName(kind, t);
  if (!adding && !rows.length) return null;
  function stage(instances: Instance[]) {
    if (!config) return;
    edit({ ...config, [field]: { ...group, instances } });
    setError("");
    setChanged(true);
  }
  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = event.currentTarget;
    const data = new FormData(form);
    const read = (name: string) => String(data.get(name) ?? "").trim();
    const id = read("id");
    const url = read("url");
    const downloadPath = read("downloadPath");
    const tool = read("tool");
    const supplied = read("token");
    const libraryPath = read("libraryPath");
    const normal = (path: string) => path === "/" || /^\/(?:[^/\\]+\/)*[^/\\]+$/.test(path) && !path.split("/").some((part) => part === "." || part === "..");
    const invalid = !normal(libraryPath) || (downloadPath && (!normal(downloadPath) || !tool));
    if (invalid) {
      setError(t("请填写以 / 开头的目录路径。配置投递目录时还需填写下载工具。", "Use absolute folder paths. A download folder also needs a download tool."));
      return;
    }
    if (!row && rows.some((item) => item.id === id)) {
      setError(t("该标识已存在。", "That instance ID already exists."));
      return;
    }
    const clear = data.has("clearToken");
    if (row?.token && url !== row.url && !supplied && !clear) {
      setError(t("更换服务地址后，请重新填写令牌或选择清除令牌。", "Re-enter or clear the token when changing the server URL."));
      return;
    }
    const next: Instance = {
      id, url, name: read("name"), libraryPath, downloadPath, tool,
      token: clear ? "" : supplied || row?.token || "",
      shared: data.has("shared"), disabled: data.has("disabled"),
    };
    stage(row ? rows.map((item) => item.id === id ? next : item) : [...rows, next]);
    if (adding) form.reset();
    else (form.elements.namedItem("token") as HTMLInputElement).value = "";
  }
  return (
    <details className="cloud-library-settings">
      <summary>{adding ? t(`添加 ${provider}`, `Add ${provider}`) : t(`编辑 ${provider}`, `Edit ${provider}`)}</summary>
      {!adding && <label>
        {t(`选择 ${provider} 实例`, `Select a ${provider} instance`)}
        <select value={row?.id ?? ""} onChange={(event) => { select(event.target.value); setError(""); setChanged(false); }}>
          <option value="">{t("请选择", "Select…")}</option>
          {rows.map((item) => <option key={item.id} value={item.id}>{item.name}</option>)}
        </select>
      </label>}
      {(adding || row) && <form className="source-form cms-source-form" key={row?.id} onSubmit={submit}>
        <label>{t("标识", "Instance ID")}<TextInput name="id" required pattern="[a-zA-Z0-9_\-]+" maxLength={128} readOnly={!!row} defaultValue={row?.id} /></label>
        <label>{t("显示名称", "Display name")}<TextInput name="name" required maxLength={128} defaultValue={row?.name} /></label>
        <label className="cms-source-address">{t("服务地址", "Server URL")}<TextInput name="url" type="url" required defaultValue={row?.url} /></label>
        <label>{t("影库根目录", "Library root folder")}<TextInput name="libraryPath" required defaultValue={row?.libraryPath ?? "/"} /></label>
        <label>{t("API 令牌", "API token")}
          <TextInput name="token" type="password" autoComplete="new-password" placeholder={row?.token ? t("已保存", "Saved") : undefined} />
        </label>
        {kind === "openlist" && <>
          <label>{t("离线投递目录（选填）", "Offline download folder (optional)")}<TextInput name="downloadPath" defaultValue={row?.downloadPath} /></label>
          <label>{t("OpenList 下载工具", "OpenList download tool")}<TextInput name="tool" defaultValue={row?.tool || "qBittorrent"} /></label>
        </>}
        <label className="check-label"><input name="shared" type="checkbox" defaultChecked={row?.shared} />
          {kind === "openlist" ? t("向已启用插件的成员共享访问和投递", "Share access and downloads with members using the plugin")
            : t("向已启用插件的成员共享影库", "Share the library with members using the plugin")}
        </label>
        <label className="check-label"><input name="disabled" type="checkbox" defaultChecked={row?.disabled} />{t("停用实例", "Disable instance")}</label>
        {!!row?.token && <label className="check-label"><input name="clearToken" type="checkbox" />{t("清除已保存的令牌", "Clear the saved token")}</label>}
        <div className="inline-actions">
          <Button type="submit" className="secondary" disabled={!config}>{adding ? t("添加到草稿", "Add to draft") : t("更新草稿", "Update draft")}</Button>
          {row && <Button type="button" className="secondary" onPress={() => { stage(rows.filter((item) => item.id !== row.id)); select(""); }}>
            {t("从草稿移除", "Remove from draft")}
          </Button>}
        </div>
      </form>}
      {error && <Problem>{error}</Problem>}
      {changed && <p role="status">{t("已更新草稿。保存配置后生效。", "Draft updated. Save the configuration to apply it.")}</p>}
    </details>
  );
}
