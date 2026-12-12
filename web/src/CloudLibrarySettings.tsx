import { ListSkeleton } from "./ListSkeleton";
import PluginPage from "./PluginPage";
import { usePlugins } from "./plugins";
import { useText } from "./preferences";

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

type Instance = { id: string; url: string; token?: string | { stored: true } };

export function CloudLibrarySettings({ kind, mode, config, edit, saved, disabled }: {
  kind: HostedLibraryKind;
  mode: "add" | "manage";
  config?: Config;
  edit: (next: Config) => void;
  saved: boolean;
  disabled: boolean;
}) {
  const t = useText();
  const { list, user } = usePlugins();
  const plugin = list.data?.plugins.find(item => item.id === kind && item.enabled);
  const field = kind === "openlist" ? "OpenListConfig" : "XiaoyaConfig";
  const group = config?.[field] as { instances?: Instance[] } | undefined;
  const rows = Array.isArray(group?.instances) ? group.instances : [];
  if (!plugin?.page || !config || (mode === "manage" && !rows.length)) return null;
  const instances = rows.map(row => ({ ...row, token: row.token ? { stored: true } : "" }));
  return <PluginPage plugin={plugin} user={user} title={cloudLibraryName(kind, t)}
    state={{ kind, mode, instances, saved, disabled }}
    onCall={async (method, params) => {
      if (disabled || method !== "draft.apply" || !Array.isArray(params)) throw new Error("Invalid library update");
      const next = params.map((row: Instance) => {
        if (typeof row.token !== "object" || !row.token?.stored) return row;
        const original = rows.find(item => item.id === row.id && item.url === row.url);
        if (!original?.token) throw new Error("Library token changed");
        return { ...row, token: original.token };
      });
      edit({ ...config, [field]: { ...group, instances: next } });
    }} />;
}
