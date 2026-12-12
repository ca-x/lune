import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Download, HardDriveDownload, Plus, Server } from "lucide-react";
import { useSearchParams } from "react-router-dom";
import { TabPanel } from "react-aria-components";
import { ApiError, message, query, useApi, type Session } from "./api";
import {
  downloadApi,
  DownloadAccountChanged,
  notifyDownloadChange,
  useDownloadAction,
} from "./DownloadAction";
import { useDownloadAccountChanged } from "./downloadAccount";
import { usePlugins, type Plugin } from "./plugins";
import PluginPage from "./PluginPage";
import { useText } from "./preferences";
import { Button, Problem } from "./ui";
import SettingsTabs from "./SettingsTabs";
import DownloadTaskDialog from "./DownloadTaskDialog";
import DownloadTasks, { downloadIcons } from "./DownloadTasks";
import OpenListDownloadSettings from "./OpenListDownloadSettings";
import CacheManager from "./CacheManager";

const instancesPath = "/api/qbittorrent/instances";

function InstanceManager({ user, plugin }: { user: string; plugin: Plugin }) {
  const probe = useRef<AbortController | undefined>(undefined);
  const writing = useRef(false);
  useEffect(() => () => probe.current?.abort(), []);
  const instances = useQuery({
    queryKey: ["download-instances", user],
    queryFn: ({ signal }) =>
      downloadApi<{ instances: { id: string; revision: string }[] }>(
        user,
        query(instancesPath, { expectedUser: user }),
        { signal },
      ),
    refetchOnWindowFocus: "always",
    refetchOnMount: "always",
    networkMode: "always",
  });
  async function invoke(method: string, params: unknown) {
    if (method === "instances.refresh") {
      await instances.refetch();
      return;
    }
    if (method === "instances.cancel") {
      probe.current?.abort();
      return;
    }
    const test = method === "instances.test", remove = method === "instances.remove";
    if ((!test && !remove && method !== "instances.save") || !params || typeof params !== "object" || writing.current) {
      throw new Error("Invalid instance action");
    }
    const { id, revision, ...data } = params as Record<string, unknown>;
    const saved = instances.data?.instances.find(item => item.id === id);
    if ((remove || id !== undefined) && (!saved || saved.revision !== revision)) return { status: 409 };
    const path = saved ? `${instancesPath}/${encodeURIComponent(saved.id)}` : instancesPath;
    const url = query(test ? `${path}/test` : path, {
      expectedUser: user, revision: remove ? saved?.revision : undefined,
    });
    probe.current?.abort();
    const controller = test ? new AbortController() : undefined;
    probe.current = controller;
    writing.current = !test;
    try {
      const result = await downloadApi<{ ok?: boolean }>(user, url, {
        method: remove ? "DELETE" : test || !saved ? "POST" : "PUT",
        body: remove ? undefined : JSON.stringify({ ...data, revision }),
        signal: controller?.signal,
      });
      return { ok: !test || result?.ok === true };
    } catch (error) {
      return {
        status: error instanceof ApiError ? error.status : 0,
        code: error instanceof ApiError ? error.message : "network",
        message: message(error),
      };
    } finally {
      if (probe.current === controller) probe.current = undefined;
      if (!test) {
        writing.current = false;
        notifyDownloadChange();
      }
    }
  }
  return <PluginPage plugin={plugin} user={user} title="qBittorrent" onCall={invoke}
    state={{ instances: instances.data?.instances, error: instances.isError ? message(instances.error) : undefined }} />;
}

const managers = {
  qbittorrent: InstanceManager,
  openlist: OpenListDownloadSettings,
};

export default function DownloadsPage() {
  const t = useText();
  const { list, permissions, user } = usePlugins();
  const session = useApi<Session>("/api/session");
  const capabilities = useApi<{ download: boolean }>("/api/player-tools/capabilities");
  const serverAllowed = permissions?.enabled.has("server-video-download");
  const serverSupported = capabilities.data?.download;
  const checkingServer = serverAllowed !== false && serverSupported !== false &&
    !list.isError && !capabilities.isError && (list.isPending || capabilities.isPending);
  const serverEnabled = checkingServer ? undefined : serverAllowed === true && serverSupported === true;
  const action = useDownloadAction("direct");
  const accountChanged = useDownloadAccountChanged(user);
  const [params, setParams] = useSearchParams();
  const [creating, create] = useState(false);
  const owner = session.data?.username === user && session.data.role === "owner";
  const requested = params.get("tab");
  const entries = owner && list.isSuccess ? list.data.plugins.filter((plugin) =>
    plugin.enabled && plugin.downloadManager && Object.hasOwn(managers, plugin.id),
  ) : [];
  const selected =
    requested === "cache" && serverEnabled
      ? "cache"
      : entries.some((plugin) => plugin.id === requested)
        ? requested!
        : "tasks";
  const tabList = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!list.isSuccess || !requested || requested === selected || (requested === "cache" && checkingServer)) return;
    const next = new URLSearchParams(params);
    next.delete("tab");
    setParams(next, { replace: true });
    if (document.activeElement === document.body) tabList.current?.querySelector<HTMLElement>("[role=tab][aria-selected=true]")?.focus();
  }, [list.isSuccess, requested, selected, checkingServer, params, setParams]);

  function select(tab: string) {
    const next = new URLSearchParams(params);
    if (tab === "tasks") next.delete("tab");
    else next.set("tab", tab);
    setParams(next, { replace: true });
  }

  return <div className="downloads-page">
    <header className="page-intro download-heading">
      <h1>{t("下载", "Downloads")}</h1>
      {!accountChanged && action.targets.length > 0 && <Button className="primary" disabled={action.busy} onPress={() => create(true)}>
        <Plus size={18} aria-hidden />{t("新建任务", "New task")}
      </Button>}
    </header>
    {accountChanged ? <DownloadAccountChanged /> : <>
      <div ref={tabList}>
        <SettingsTabs compact keyboardActivation="manual" label={t("下载管理", "Download management")} selectedKey={selected}
          onSelectionChange={(key) => select(String(key))} items={[
            { id: "tasks", label: t("任务", "Tasks"), icon: Download },
            ...(serverEnabled ? [{ id: "cache", label: t("媒体缓存", "Media cache"), icon: HardDriveDownload }] : []),
            ...entries.map((plugin) => ({ id: plugin.id, label: plugin.name ?? plugin.id, icon: downloadIcons[plugin.id as keyof typeof downloadIcons] ?? Server })),
          ]}>
          <TabPanel id="tasks">
            <DownloadTasks key={user} user={user} serverEnabled={serverEnabled} />
          </TabPanel>
          {serverEnabled && (
            <TabPanel id="cache">
              <CacheManager key={user} user={user} />
            </TabPanel>
          )}
          {entries.map(plugin => {
            const Manager = managers[plugin.id as keyof typeof managers];
            return <TabPanel key={plugin.id} id={plugin.id}><Manager key={user} user={user} plugin={plugin} /></TabPanel>;
          })}
        </SettingsTabs>
      </div>
      {list.isError && <Problem retry={list.refetch}>{message(list.error)}</Problem>}
      {action.discovery.isError && <Problem retry={action.discovery.refetch}>{t("无法读取下载实例。", "Could not load download instances.")}</Problem>}
      {creating && <DownloadTaskDialog user={user} action={action} dismiss={() => create(false)} dispatched={() => {
        create(false);
        setParams({ status: "remote" }, { replace: true });
      }} />}
      {action.controls}
    </>}
  </div>;
}
