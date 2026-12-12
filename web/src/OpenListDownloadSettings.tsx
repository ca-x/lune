import { useRef } from "react";
import { ApiError, client, query } from "./api";
import { downloadApi, notifyDownloadChange } from "./DownloadAction";
import PluginPage from "./PluginPage";
import { usePlugins } from "./plugins";

type Settings = { config: { OpenListConfig?: { instances: unknown[] } }; revision: string };

export default function OpenListDownloadSettings({ user }: { user: string }) {
  const { list } = usePlugins();
  const plugin = list.data?.plugins.find(item => item.id === "openlist" && item.enabled);
  const locked = useRef(false);
  const snapshot = useRef<Settings | undefined>(undefined);
  if (!plugin?.page) return null;
  const path = query("/api/downloads/openlist", { expectedUser: user });

  async function invoke(method: string, params: unknown) {
    if (locked.current) throw new Error("OpenList settings busy");
    if (method === "instances.read") {
      const settings = await downloadApi<Settings>(user, path);
      snapshot.current = settings;
      return settings;
    }
    if (method !== "instances.save" || !params || typeof params !== "object" ||
        !("revision" in params) || typeof params.revision !== "string" ||
        !("instances" in params) || !Array.isArray(params.instances)) throw new Error("Invalid OpenList request");
    if (snapshot.current?.revision !== params.revision) return { conflict: true };
    locked.current = true;
    try {
      const result = await downloadApi<Settings>(user, path, {
        method: "PUT", headers: { "If-Match": params.revision },
        body: JSON.stringify({ OpenListConfig: { ...snapshot.current.config.OpenListConfig, instances: params.instances } }),
      });
      snapshot.current = result;
      void client.invalidateQueries({ queryKey: ["/api/admin/config_file"] });
      void client.invalidateQueries({ queryKey: ["file-library", user, "openlist"] });
      notifyDownloadChange();
      return result;
    } catch (error) {
      if (error instanceof ApiError && error.status === 412) return { conflict: true };
      throw error;
    } finally {
      locked.current = false;
    }
  }

  return <PluginPage plugin={plugin} user={user} title="OpenList" state={{ kind: "openlist", mode: "downloads" }} onCall={invoke} />;
}
