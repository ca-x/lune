import { useQuery } from "@tanstack/react-query";
import { ApiError, query } from "../api";
import { downloadApi, useDownloadAction } from "../DownloadAction";
import { useDownloadAccountChanged } from "../downloadAccount";
import type { Text } from "../PlayerTools";

export type CacheEpisode = { source: string; videoId: string; episode: number };
export type CacheJob =
  | { id: string; status: "unavailable" | "stopping" }
  | (CacheEpisode & {
      id: string;
      title: string;
      extension: string;
      status: "running" | "paused" | "ready";
      bytes: number;
      part: number;
      parts: number;
      total: number | null;
      error: string | null;
      pinned: boolean;
      created: number;
      accessed: number;
    });
export type CacheList = {
  jobs: CacheJob[];
  limit: number;
  used: number;
  entries: number;
  hits: number;
  misses: number;
  retentionDays: number;
};

const base = "/api/video-cache";
export const cacheKey = (user: string) => ["video-cache", user];

export function useVideoCache(user: string, enabled: boolean) {
  const changed = useDownloadAccountChanged(user);
  return useQuery({
    queryKey: cacheKey(user),
    enabled: enabled && !changed,
    queryFn: ({ signal }) =>
      downloadApi<CacheList>(user, query(base, { expectedUser: user }), { signal }),
    refetchOnMount: "always",
    refetchOnWindowFocus: "always",
    refetchInterval: ({ state }) =>
      state.data?.jobs.some((job) => "status" in job && job.status === "running")
        ? 2000
        : false,
  });
}

export async function startEpisodeCache(user: string, episode: CacheEpisode) {
  return downloadApi<CacheJob>(user, query(base, { expectedUser: user }), {
    method: "POST",
    body: JSON.stringify(episode),
  });
}

export async function pauseCache(user: string, id: string) {
  return downloadApi<void>(
    user,
    query(`${base}/${encodeURIComponent(id)}/pause`, { expectedUser: user }),
    { method: "POST" },
  );
}

export async function pinCache(user: string, id: string, pinned: boolean) {
  return downloadApi<CacheJob>(user, query(`${base}/${encodeURIComponent(id)}`, { expectedUser: user }), {
    method: "PATCH",
    body: JSON.stringify({ expectedUser: user, pinned }),
  });
}

export async function removeCache(user: string, id: string) {
  return downloadApi<void>(
    user,
    query(`${base}/${encodeURIComponent(id)}`, { expectedUser: user }),
    { method: "DELETE" },
  );
}

export async function clearCache(user: string) {
  return downloadApi<{ removed: number }>(
    user,
    query(`${base}/clear`, { expectedUser: user }),
    { method: "POST" },
  );
}

export function cacheProblem(error: unknown, t: Text) {
  if (error instanceof ApiError) {
    if (error.message === "cache_full" || error.status === 409) {
      return t(
        "服务器缓存空间已满，或这个账号已有一个缓存任务在运行。清理缓存或等任务完成后再试。",
        "The server cache is full, or this account already has a cache job running. Free space or wait for it to finish.",
      );
    }
    if (error.status === 403 || error.status === 404) {
      return t("任务或片源已不可访问。", "The cache or source is no longer available.");
    }
  }
  return t("未能确认缓存操作结果。请查看缓存列表后再试。", "The cache action could not be confirmed. Check the cache list and try again.");
}

export { useDownloadAction };
