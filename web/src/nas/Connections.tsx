import { useQueries } from "@tanstack/react-query";
import { useRef, useState } from "react";
import { api, client } from "../api";
import { ListSkeleton } from "../ListSkeleton";
import PluginPage from "../PluginPage";
import { usePlugins } from "../plugins";
import { useText } from "../preferences";
import { Problem } from "../ui";
import { sourcePath, sourcesPath, useNasError, useNasRead, type Connection } from "./api";

type Scan = {
  state: "idle" | "running" | "success" | "failed";
  finishedAt: number | null;
  added: number;
  updated: number;
  removed: number;
  unchanged: number;
};

const validId = (id: unknown): id is string => typeof id === "string" && /^[0-9a-f]{32}$/.test(id);

export default function Connections() {
  const t = useText(), explain = useNasError();
  const { user, list } = usePlugins();
  const plugin = list.data?.plugins.find(item => item.id === "nas-library" && item.enabled);
  const connections = useNasRead<{ sources: Connection[] }>("connections", sourcesPath);
  const sources = connections.data?.sources.filter(source => validId(source.id)) ?? [];
  const queryKey = ["nas-library", user];
  const writing = useRef(false);
  const scanning = useRef(new Set<string>());
  const [jobs, setJobs] = useState<Record<string, { pending: boolean; error?: string }>>({});
  const scans = useQueries({ queries: sources.map(({ id }) => ({
    queryKey: [...queryKey, "scan", id],
    queryFn: ({ signal }: { signal: AbortSignal }) => api<Scan>(`${sourcePath(id)}/scan`, { signal, cache: "no-store" }),
    staleTime: 0,
    retry: false,
    refetchInterval: (query: { state: { data?: Scan } }) =>
      query.state.data?.state === "running" || jobs[id]?.pending ? 1500 : false as const,
  })) });

  function scan(id: string) {
    if (scanning.current.has(id)) return;
    scanning.current.add(id);
    setJobs(previous => ({ ...previous, [id]: { pending: true } }));
    void api(`${sourcePath(id)}/scan`, { method: "POST" }).then(
      () => setJobs(previous => ({ ...previous, [id]: { pending: false } })),
      (error: unknown) => setJobs(previous => ({ ...previous, [id]: { pending: false, error: explain(error) } })),
    ).finally(() => {
      scanning.current.delete(id);
      void client.invalidateQueries({ queryKey });
    });
  }

  async function invoke(method: string, params: unknown) {
    if (!params || typeof params !== "object" || writing.current) throw new Error("Invalid storage request");
    const fields = params as Record<string, unknown>;
    const { id, name, kind, address, username, password, clearPassword } = fields;
    if (id !== undefined && (!validId(id) || !sources.some(source => source.id === id))) throw new Error("Unknown storage");
    if (id && method === "nas.retry") {
      await client.invalidateQueries({ queryKey: [...queryKey, "scan", id] });
      return;
    }
    if (id && method === "nas.scan") return scan(id);
    writing.current = true;
    try {
      if (id && method === "nas.testSaved") {
        await api(`${sourcePath(id)}/test`, { method: "POST" });
        return;
      }
      if (id && method === "nas.remove") {
        await api(sourcePath(id), { method: "DELETE" });
      } else {
        if ((method !== "nas.save" && method !== "nas.test") || typeof name !== "string" || typeof address !== "string" ||
            (kind !== "mount" && kind !== "smb" && kind !== "webdav") ||
            (username !== undefined && typeof username !== "string") || (password !== undefined && typeof password !== "string"))
          throw new Error("Invalid storage settings");
        const input = { name, kind, address, ...(kind !== "mount" && { username, password, clearPassword: clearPassword === true }) };
        if (method === "nas.test") {
          await api(`${sourcesPath}/test`, { method: "POST", body: JSON.stringify({ ...input, id }) });
          return;
        }
        const result = await api<Connection>(id ? sourcePath(id) : sourcesPath, {
          method: id ? "PUT" : "POST", body: JSON.stringify(input),
        });
        if (fields.scan === true && validId(result.id)) scan(result.id);
      }
      client.removeQueries({ queryKey, type: "inactive" });
      void client.invalidateQueries({ queryKey });
    } catch (error) {
      throw new Error(explain(error));
    } finally {
      writing.current = false;
    }
  }

  if (!plugin?.page) return <Problem>{t("存储设置不可用。", "Storage settings unavailable.")}</Problem>;
  if (connections.isPending) return <ListSkeleton variant="cards" label={t("正在加载存储连接…", "Loading storage connections…")} />;
  if (connections.isError) return <Problem retry={connections.refetch}>{explain(connections.error)}</Problem>;
  const state = sources.map(({ id, name, kind, address, username, hasPassword }, index) => {
    const { data, error } = scans[index];
    const { state, finishedAt, added, updated, removed, unchanged } = data ?? {};
    return { id, name, kind, address, username, hasPassword, scan: {
      state: jobs[id]?.pending ? "running" : state, finishedAt, added, updated, removed, unchanged,
      error: error ? explain(error) : jobs[id]?.error, retry: !!error,
    } };
  });
  return <PluginPage user={user} plugin={plugin} title={t("存储连接", "Storage connections")} state={state} onCall={invoke} />;
}
