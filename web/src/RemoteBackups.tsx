import { useEffect, useRef } from "react";
import { useQuery } from "@tanstack/react-query";
import { api, ApiError, client, query, type Session } from "./api";
import PluginPage from "./PluginPage";
import { usePlugins, type Plugin } from "./plugins";
import { useText } from "./preferences";

const base = "/api/admin/remote-backups";
type Destination = { id: string; revision: string; enabled: boolean; lastStatus: string };

export default function RemoteBackups() {
  const { list, user } = usePlugins();
  const plugin = list.data?.plugins.find(entry => entry.id === "remote-backup" && entry.enabled);
  return plugin?.page ? <BackupPage key={user} user={user} plugin={plugin} /> : null;
}

function BackupPage({ user, plugin }: { user: string; plugin: Plugin }) {
  const t = useText();
  const active = useRef<AbortController | null>(null);
  useEffect(() => () => active.current?.abort(), []);
  const targets = useQuery({
    queryKey: [base, user],
    queryFn: ({ signal }) => api<{ backends: Destination[] }>(base, { signal, cache: "no-store" }),
    gcTime: 0,
    staleTime: 0,
    retry: false,
    refetchOnWindowFocus: true,
    refetchInterval: ({ state }) => {
      const backends = state.data?.backends;
      if (backends?.some(item => item.lastStatus === "running")) return 5000;
      return backends?.some(item => item.enabled) ? 60_000 : false;
    },
  });
  async function invoke(method: string, params: unknown) {
    if (client.getQueryData<Session>(["/api/session"])?.role !== "owner") return { status: 403 };
    if (method === "backup.refresh") {
      await targets.refetch();
      return { status: 200 };
    }
    if (active.current || targets.isError || !targets.data || !params || typeof params !== "object") return { status: 409 };
    const { id, revision, confirmed, ...body } = params as Record<string, unknown>;
    const target = targets.data.backends.find(item => item.id === id);
    if (id !== undefined && (!target || target.revision !== revision)) {
      void targets.refetch();
      return { status: 409 };
    }
    if (!target && method !== "backup.test" && method !== "backup.save") return { status: 400 };
    const path = target ? `${base}/${encodeURIComponent(target.id)}` : base;
    const version = { revision: target?.revision };
    const controller = new AbortController();
    function request(url: string, verb: string, data?: unknown) {
      return api(url, { method: verb, signal: controller.signal, cache: "no-store", body: JSON.stringify(data) });
    }
    active.current = controller;
    try {
      let result: unknown;
      switch (method) {
        case "backup.test":
          result = await request(`${base}/test`, "POST", { ...body, id, ...version });
          break;
        case "backup.save":
          result = await request(path, target ? "PUT" : "POST", { ...body, ...version });
          break;
        case "backup.run":
          result = await request(`${path}/run`, "POST", version);
          break;
        case "backup.files":
          result = await request(query(`${path}/objects`, version), "GET");
          break;
        case "backup.remove":
          if (confirmed !== true) return { status: 400 };
          await request(query(path, version), "DELETE");
          break;
        case "backup.restore":
          if (confirmed !== true) return { status: 400 };
          await request(`${base}/restore`, "POST", { ...body, backendId: id, ...version });
          client.clear();
          window.location.replace("/login");
          break;
        default: return { status: 400 };
      }
      if (["backup.run", "backup.save", "backup.remove"].includes(method)) void targets.refetch();
      return { status: 200, result };
    } catch (error) {
      const status = error instanceof ApiError ? error.status : 0;
      if (!controller.signal.aborted && (method === "backup.run" || [401, 403, 404, 409].includes(status))) void targets.refetch();
      return { status };
    } finally {
      active.current = null;
    }
  }
  return <PluginPage plugin={plugin} user={user} title={t("远端备份", "Remote backups")} onCall={invoke}
    state={targets.isError ? { error: targets.error instanceof ApiError ? targets.error.status : 0 } : targets.data ?? {}} />;
}
