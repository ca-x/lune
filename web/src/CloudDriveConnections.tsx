import { useRef } from "react";
import { ApiError, message, query } from "./api";
import { cloudLibraryName, type PersonalLibraryKind } from "./CloudLibrarySettings";
import { downloadApi } from "./DownloadAction";
import { ListSkeleton } from "./ListSkeleton";
import PluginPage from "./PluginPage";
import { usePlugins } from "./plugins";
import { useText } from "./preferences";

export type CloudInstance = { id: string; name: string };
type Attempt = { attempt: string; url: string; instance?: string };

export function CloudDriveConnections({ kind, user, instances, selected, choose, changed }: {
  kind: PersonalLibraryKind;
  user: string;
  instances: readonly CloudInstance[] | undefined;
  selected?: string;
  choose: (id: string) => void;
  changed: (id: string, action: "save" | "remove") => Promise<void>;
}) {
  const t = useText();
  const plugin = usePlugins().list.data?.plugins.find(item => item.id === kind && item.enabled);
  const attempt = useRef<Attempt | undefined>(undefined);
  const pending = useRef(false);
  const dropbox = kind === "dropbox";
  const prefix = `/api/file-library/${kind}`;

  async function invoke(method: string, params: unknown) {
    if (!instances || pending.current) throw new Error("Drive unavailable");
    if (method === "drive.cancel") {
      attempt.current = undefined;
      return;
    }
    if (method === "drive.docs" || method === "drive.open") {
      const docs = dropbox ? "https://www.dropbox.com/developers/apps" : "https://123yunpan.yuque.com/org-wiki-123yunpan-muaork/cr6ced";
      const link = method === "drive.docs" ? docs : attempt.current?.url;
      if (!link || !navigator.userActivation.isActive) throw new Error("Invalid drive link");
      window.open(link, "_blank", "noopener,noreferrer");
      return;
    }
    if (!params || typeof params !== "object") throw new Error("Missing drive parameters");
    const fields = params as Record<string, unknown>;
    const read = (key: string) => {
      const value = fields[key];
      if (typeof value !== "string" || !value.trim()) throw new Error("Invalid drive parameters");
      return value.trim();
    };
    const id = fields.id === undefined ? undefined : read("id");
    if (id && (!/^[0-9a-f]{32}$/.test(id) || !instances.some(row => row.id === id))) throw new Error("Unknown drive account");
    if (method === "drive.choose" && id) return choose(id);
    const address = query(`${prefix}/instances${id ? `/${id}` : ""}`, { expectedUser: user });
    pending.current = true;
    try {
      if (method === "drive.remove" && id) {
        await downloadApi(user, address, { method: "DELETE" });
        if (attempt.current?.instance === id) attempt.current = undefined;
        return await changed(id, "remove");
      }
      if (method === "drive.authorize" && dropbox) {
        attempt.current = undefined;
        const result = await downloadApi<Attempt>(user, query(`${prefix}/authorize`, { expectedUser: user }), {
          method: "POST", body: JSON.stringify({ name: read("name"), appKey: read("appKey"), instance: id }),
        });
        const url = new URL(result.url);
        if (url.origin !== "https://www.dropbox.com" || url.pathname !== "/oauth2/authorize" || url.username || url.password)
          throw new Error("Invalid Dropbox authorization URL");
        attempt.current = { ...result, instance: id };
        return;
      }
      if (method !== "drive.save") throw new Error("Unknown drive action");
      let settings;
      if (dropbox) {
        const current = attempt.current;
        attempt.current = undefined;
        if (!current || current.instance !== id) throw new Error("Invalid Dropbox authorization");
        settings = { attempt: current.attempt, code: read("code") };
      } else {
        settings = { name: read("name"), clientId: read("clientId"), clientSecret: read("clientSecret") };
      }
      const result = await downloadApi<CloudInstance>(user, address, { method: id ? "PUT" : "POST", body: JSON.stringify(settings) });
      await changed(result.id, "save");
    } catch (error) {
      if (error instanceof ApiError && error.status === 422)
        throw new Error(t("网盘拒绝了连接。请检查凭据和读取权限。", "The drive rejected the connection. Check the credentials and read permissions."));
      throw new Error(message(error));
    } finally {
      pending.current = false;
    }
  }

  if (!instances) return <ListSkeleton count={2} label={t("正在加载网盘账号…", "Loading drive accounts…")} />;
  if (!plugin?.page) return <p role="alert">{t("网盘设置不可用。", "Drive settings unavailable.")}</p>;
  return <PluginPage plugin={plugin} user={user} title={cloudLibraryName(kind, t)} onCall={invoke}
    state={{ kind, selected, instances: instances.map(({ id, name }) => ({ id, name })) }} />;
}
