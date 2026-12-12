import { useRef } from "react";
import { ApiError } from "./api";
import PluginPage from "./PluginPage";
import { usePlugins } from "./plugins";
import { useText } from "./preferences";
import { saveResourceSearchSettings, type ResourceSearchConfig } from "./useResourceSearchSettings";

export default function ResourceSearchSettings({ user, config, saving, blocked }: {
  user: string;
  config: ResourceSearchConfig;
  saving: boolean;
  blocked: boolean;
}) {
  const t = useText();
  const plugin = usePlugins().list.data?.plugins.find(item => item.id === "resource-search");
  const pending = useRef(false);
  async function call(method: string, params: unknown) {
    if (method !== "search.configure" || pending.current || blocked || saving ||
        !params || typeof params !== "object" || !("revision" in params) || typeof params.revision !== "string" ||
        !("adultConfirmed" in params) || typeof params.adultConfirmed !== "boolean" ||
        !("selectedEngines" in params) || !Array.isArray(params.selectedEngines)) throw new Error("Invalid selection");
    const { adultConfirmed, revision } = params;
    if (revision !== config.revision) throw new Error("412");
    const selected = new Set(params.selectedEngines);
    const selectedEngines = config.engines.filter(engine => selected.has(engine.id) && (adultConfirmed || !engine.adult)).map(engine => engine.id);
    pending.current = true;
    try {
      return await saveResourceSearchSettings(user, { adultConfirmed, selectedEngines, revision });
    } catch (error) {
      if (error instanceof ApiError) throw new Error(String(error.status));
      throw error;
    } finally {
      pending.current = false;
    }
  }
  if (!plugin?.page) return <p role="alert">{t("资源搜索设置不可用。", "Search settings unavailable.")}</p>;
  return <PluginPage plugin={plugin} user={user} title={t("资源搜索设置", "Resource search settings")}
    state={{ config, saving, blocked }} onCall={call} />;
}
