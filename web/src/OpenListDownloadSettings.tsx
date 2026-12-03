import { useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { ApiError, client, query } from "./api";
import { CloudLibraryInstancesSkeleton, CloudLibrarySettings } from "./CloudLibrarySettings";
import { downloadApi, notifyDownloadChange } from "./DownloadAction";
import { useText } from "./preferences";
import { Button, Problem } from "./ui";

type Settings = { config: Record<string, unknown>; revision: string };

export default function OpenListDownloadSettings({ user }: { user: string }) {
  const t = useText();
  const path = query("/api/downloads/openlist", { expectedUser: user });
  const key = ["openlist-settings", user];
  const settings = useQuery({ queryKey: key, queryFn: ({ signal }) => downloadApi<Settings>(user, path, { signal }), refetchOnMount: "always" });
  const [draft, stage] = useState<Settings>();
  const [status, setStatus] = useState<"saving" | "saved" | "failed" | "conflict">();
  const locked = useRef(false);
  if (settings.isPending) return <CloudLibraryInstancesSkeleton kind="openlist" />;
  if (settings.isError) return <Problem retry={settings.refetch}>{t("无法读取 OpenList 实例配置。", "Could not load OpenList instance settings.")}</Problem>;
  const current = draft ?? settings.data;
  async function save() {
    if (!draft || locked.current || status === "conflict") return;
    locked.current = true;
    setStatus("saving");
    try {
      const result = await downloadApi<Settings>(user, path, { method: "PUT", headers: { "If-Match": draft.revision }, body: JSON.stringify(draft.config) });
      client.setQueryData(key, result);
      void client.invalidateQueries({ queryKey: ["/api/admin/config_file"] });
      void client.invalidateQueries({ queryKey: ["file-library", user, "openlist"] });
      notifyDownloadChange();
      stage(undefined);
      setStatus("saved");
    } catch (cause) {
      setStatus(cause instanceof ApiError && cause.status === 412 ? "conflict" : "failed");
    } finally { locked.current = false; }
  }
  function edit(config: Settings["config"]) {
    if (locked.current || status === "conflict") return;
    stage({ ...current, config });
    setStatus(undefined);
  }
  return <section className="download-card" aria-label={t("OpenList 实例", "OpenList instances")}>
    <p className="download-hint">{t("设置可使用的 OpenList 实例及各自的投递目录。", "Set up OpenList instances and their download folders.")}</p>
    <CloudLibrarySettings key={`manage:${current.revision}`} kind="openlist" mode="manage" config={current.config} edit={edit} saved={status === "saved"} />
    <CloudLibrarySettings key={`add:${current.revision}`} kind="openlist" mode="add" config={current.config} edit={edit} saved={status === "saved"} />
    <Button className="primary" disabled={!draft || status === "saving" || status === "conflict"} onPress={save}>{status === "saving" ? t("正在保存…", "Saving…") : t("保存实例", "Save instances")}</Button>
    {status === "saved" && <p role="status">{t("OpenList 实例已保存。", "OpenList instances saved.")}</p>}
    {status === "failed" && <Problem>{t("未能保存 OpenList 实例。", "Could not save OpenList instances.")}</Problem>}
    {status === "conflict" && <Problem retry={async () => {
      const result = await settings.refetch();
      if (result.isSuccess) { stage(undefined); setStatus(undefined); }
    }}>{t("配置已更新。载入最新配置后再编辑。", "Settings changed. Load the latest settings before editing.")}</Problem>}
  </section>;
}
