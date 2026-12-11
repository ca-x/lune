import { matchesCacheAdFilter } from "../cacheAffinity";
import { useEffect, useRef } from "react";
import { useQuery } from "@tanstack/react-query";
import { ApiError, client, query } from "../api";
import { downloadApi, useDownloadAction } from "../DownloadAction";
import { useDownloadAccountChanged } from "../downloadAccount";
import { usePluginEnabled } from "../plugins";
import type { Text } from "../PlayerTools";

export type CacheEpisode = { source: string; videoId: string; episode: number };
export type CacheJob =
  | { id: string; status: "unavailable" | "stopping" }
  | (CacheEpisode & {
      id: string;
      title: string;
      extension: string;
      year?: string | null;
      episodeIdentity?: string | null;
      sourceName?: string | null;
      canStream?: boolean;
      automatic?: boolean;
      superseded?: boolean;
      quality?: string;
      durationSeconds?: number | null;
      playableRanges?: [number, number][];
      filterAds?: boolean;
      filterFingerprint?: boolean;
      currentFilter?: boolean;
      status: "running" | "paused" | "ready" | "queued";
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
  readyBytes: number;
  entries: number;
  partialBytes: number;
  queued: number;
  hits: number;
  misses: number;
  retentionDays: number;
  maxParallelPerUser: number;
  quality: "lowest" | "medium" | "highest";
};

const base = "/api/video-cache";
export const cacheKey = (user: string) => ["video-cache", user];

export function cachePlayLink(job: CacheEpisode & { id: string }) {
  return query("/play", { source: job.source, id: job.videoId, episode: job.episode, cacheJob: job.id });
}

export function cachedMediaUrl(job: Extract<CacheJob, { bytes: number }>, user: string) {
  const resource = job.extension === "hls"
    ? job.status === "ready" ? "index.m3u8" : "play.m3u8"
    : `asset/1.${job.extension}`;
  return query(`${base}/${encodeURIComponent(job.id)}/${resource}`, { expectedUser: user });
}

export function useCacheAdFilter() {
  const enabled = usePluginEnabled("hls-ad-filter") === true;
  const learning = usePluginEnabled("hls-ad-fingerprint") === true;
  return { enabled, fingerprint: enabled && learning };
}

export { matchesCacheAdFilter };

export function canPlayCache(job: Extract<CacheJob, { bytes: number }>, quality: string | undefined,
  filter: ReturnType<typeof useCacheAdFilter>) {
  return job.quality === quality && matchesCacheAdFilter(job, filter.enabled, filter.fingerprint) &&
    (job.status === "ready" || job.canStream === true);
}

/// Whole-episode size is only known once every segment lands, so an in-flight
/// job reports progress by segment count and falls back to bytes when it can.
export function cachePercent(job: {
  bytes: number;
  part: number;
  parts: number;
  total: number | null;
}): number | undefined {
  if (job.total && job.total > 0) {
    return Math.min(100, Math.round((job.bytes / job.total) * 100));
  }
  if (job.parts > 0) {
    return Math.min(100, Math.round((job.part / job.parts) * 100));
  }
  return undefined;
}

export function cacheProgressLabel(job: {
  bytes: number;
  part: number;
  parts: number;
  total: number | null;
}, percent?: number): string {
  if (job.parts > 0 && !job.total) return `${job.part}/${job.parts}`;
  return percent === undefined ? `${(job.bytes / 1048576).toFixed(1)} MiB` : `${percent}%`;
}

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
      state.data?.jobs.some((job) => job.status === "running" || job.status === "queued")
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

// Playback asks the server to cache the episode being opened. The server plays
// it back progressively while it downloads, so this never delays the start.
function startPlaybackCache(user: string, episode: CacheEpisode, reason: "playback" | "prefetch", failedCacheId?: string) {
  return downloadApi<CacheJob>(user, query(base, { expectedUser: user, [reason]: "true", failedCacheId }), {
    method: "POST",
    body: JSON.stringify(episode),
  }).then(async () => {
    const queryKey = cacheKey(user);
    await client.cancelQueries({ queryKey });
    await client.invalidateQueries({ queryKey });
  }).catch(() => undefined);
}

const nextEpisodeLead = 90;

// Cache the open episode, then queue the next one when about 90 seconds remain.
export function usePlaybackCache(
  user: string,
  enabled: boolean,
  video: HTMLVideoElement | null,
  episode: CacheEpisode,
  episodes: number,
  failedCacheId?: string,
) {
  const { source, videoId, episode: index } = episode;
  const { enabled: filterAds, fingerprint } = useCacheAdFilter();
  const queued = useRef(new Set<string>());
  useEffect(() => {
    if (!enabled) return;
    const key = JSON.stringify([user, source, videoId, index, filterAds, fingerprint]);
    if (queued.current.has(key)) return;
    queued.current.add(key);
    void startPlaybackCache(user, { source, videoId, episode: index }, "playback", failedCacheId);
  }, [enabled, user, source, videoId, index, filterAds, fingerprint, failedCacheId]);
  useEffect(() => {
    if (!enabled || !video || index >= episodes) return;
    const key = JSON.stringify([user, source, videoId, index + 1, filterAds, fingerprint]);
    const check = () => {
      if (queued.current.has(key) || !Number.isFinite(video.duration) ||
          video.duration - video.currentTime > nextEpisodeLead) return;
      queued.current.add(key);
      void startPlaybackCache(user, { source, videoId, episode: index + 1 }, "prefetch");
    };
    video.addEventListener("timeupdate", check);
    return () => video.removeEventListener("timeupdate", check);
  }, [enabled, video, user, source, videoId, index, episodes, filterAds, fingerprint]);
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
    if (error.message === "cache_full") {
      return t(
        "服务器缓存空间已满。清理缓存后再试。",
        "The server cache is full. Free some space and try again.",
      );
    }
    if (error.status === 409) {
      return t(
        "这一集正在缓存中，请稍后再试。",
        "This episode is already being cached. Try again shortly.",
      );
    }
    if (error.status === 403 || error.status === 404) {
      return t("任务或片源已不可访问。", "The cache or source is no longer available.");
    }
  }
  return t("未能确认缓存操作结果。请查看缓存列表后再试。", "The cache action could not be confirmed. Check the cache list and try again.");
}

export { useDownloadAction };
