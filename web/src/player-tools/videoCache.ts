import { matchesCacheAdFilter } from "../cacheAffinity";
import { useEffect } from "react";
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
      doubanId?: number | null;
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

export type PlaybackJobs = Pick<CacheList, "quality" | "jobs">;
type CacheLookup = { jobId: string } | { matchTitle: string; matchSource?: string; matchVideoId?: string };

function useCacheQuery<Response extends PlaybackJobs>(user: string, enabled: boolean, lookup?: CacheLookup) {
  const changed = useDownloadAccountChanged(user);
  const url = query(base, { expectedUser: user, ...lookup });
  return useQuery({
    queryKey: lookup ? [...cacheKey(user), url] : cacheKey(user),
    enabled: enabled && !changed,
    queryFn: ({ signal }) =>
      downloadApi<Response>(user, url, { signal }),
    refetchOnMount: "always",
    refetchOnWindowFocus: "always",
    refetchInterval: ({ state }) =>
      state.data?.jobs.some((job) => job.status === "running" || job.status === "queued")
        ? 2000
        : false,
  });
}

export function useVideoCache(user: string, enabled: boolean) {
  return useCacheQuery<CacheList>(user, enabled);
}

export function usePlaybackJobs(user: string, enabled: boolean, lookup: CacheLookup) {
  return useCacheQuery<PlaybackJobs>(user, enabled, lookup);
}

export async function startEpisodeCache(user: string, episode: CacheEpisode) {
  return downloadApi<CacheJob>(user, query(base, { expectedUser: user }), {
    method: "POST",
    body: JSON.stringify(episode),
  });
}

// Playback asks the server to cache the episode being opened. The server plays
// it back progressively while it downloads, so this never delays the start.
function startPlaybackCache(user: string, episode: CacheEpisode, reason: "playback" | "prefetch", failedCacheId?: string, preferredCacheId?: string) {
  let stopped = false;
  let timer: number | undefined;
  const url = query(base, { expectedUser: user, [reason]: "true", failedCacheId, preferredCacheId });
  async function submit(attempt: number) {
    try {
      await downloadApi<CacheJob>(user, url, { method: "POST", body: JSON.stringify(episode) });
    } catch (error) {
      const temporary = error instanceof TypeError || error instanceof ApiError &&
        (error.status >= 500 || error.status === 408 || error.status === 429);
      if (!stopped && temporary && attempt < 2) {
        timer = window.setTimeout(() => void submit(attempt + 1), 500 * 3 ** attempt);
      }
      return;
    }
    const queryKey = cacheKey(user);
    await client.cancelQueries({ queryKey });
    await client.invalidateQueries({ queryKey });
  }
  timer = window.setTimeout(() => void submit(0), 0);
  return () => {
    stopped = true;
    window.clearTimeout(timer);
  };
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
  preferredCacheId?: string,
) {
  const { source, videoId, episode: index } = episode;
  const { enabled: filterAds, fingerprint } = useCacheAdFilter();
  useEffect(() => {
    if (!enabled) return;
    return startPlaybackCache(user, { source, videoId, episode: index }, "playback", failedCacheId, preferredCacheId);
  }, [enabled, user, source, videoId, index, filterAds, fingerprint, failedCacheId, preferredCacheId]);
  useEffect(() => {
    if (!enabled || !video || index >= episodes) return;
    let stop: (() => void) | undefined;
    const check = () => {
      if (stop || !Number.isFinite(video.duration) ||
          video.duration - video.currentTime > nextEpisodeLead) return;
      stop = startPlaybackCache(user, { source, videoId, episode: index + 1 }, "prefetch");
    };
    video.addEventListener("timeupdate", check);
    return () => {
      stop?.();
      video.removeEventListener("timeupdate", check);
    };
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
