import { useRef } from "react";
import { useNavigate } from "react-router-dom";
import { ListSkeleton } from "./ListSkeleton";
import PluginPage from "./PluginPage";
import { usePlugins } from "./plugins";
import { useText } from "./preferences";
import { Problem } from "./ui";
import {
  cachePercent,
  cachePlayLink,
  canPlayCache,
  useCacheAdFilter,
  cacheProgressLabel,
  cacheProblem,
  clearCache,
  pauseCache,
  pinCache,
  removeCache,
  useVideoCache,
  type CacheJob,
} from "./player-tools/videoCache";

export default function CacheManager({ user }: { user: string }) {
  const t = useText();
  const navigate = useNavigate();
  const plugin = usePlugins().list.data?.plugins.find(item => item.id === "server-video-download" && item.enabled);
  const adFilter = useCacheAdFilter();
  const cache = useVideoCache(user, !!plugin?.page);
  const busy = useRef(false);
  const jobs = (cache.data?.jobs ?? []).filter(
    (job): job is Extract<CacheJob, { bytes: number }> => "bytes" in job,
  );
  async function invoke(method: string, params: unknown) {
    if (busy.current || !cache.data) throw new Error("Cache unavailable");
    const fields = params && typeof params === "object" ? params as Record<string, unknown> : {};
    const job = jobs.find(item => item.id === fields.id);
    busy.current = true;
    try {
      if (method === "cache.clear" && fields.confirm === true) {
        await clearCache(user);
      } else {
        if (!job || !/^[a-f0-9]{32}$/i.test(job.id)) throw new Error("Invalid cache entry");
        const active = job.status === "running" || job.status === "queued";
        if (method === "cache.play" && canPlayCache(job, cache.data.quality, adFilter)) {
          return navigate(cachePlayLink(job), { state: { autoplay: true } });
        }
        if (method === "cache.pause" && active) await pauseCache(user, job.id);
        else if (method === "cache.remove" && !active) await removeCache(user, job.id);
        else if (method === "cache.pin" && !active && typeof fields.pinned === "boolean") await pinCache(user, job.id, fields.pinned);
        else throw new Error("Invalid cache action");
      }
      await cache.refetch();
    } catch (error) {
      throw new Error(cacheProblem(error, t));
    } finally {
      busy.current = false;
    }
  }
  if (!plugin?.page) return <Problem>{t("缓存管理不可用。", "Cache manager unavailable.")}</Problem>;
  if (cache.isPending) return <ListSkeleton count={3} label={t("正在加载缓存…", "Loading the cache…")} />;
  if (cache.isError) return <Problem retry={cache.refetch}>{cacheProblem(cache.error, t)}</Problem>;
  const { used, limit, hits, misses, entries, queued, retentionDays, quality } = cache.data;
  const state = { used, limit, hits, misses, entries, queued, retentionDays, jobs: jobs.map(job => {
    const { id, title, sourceName, source, episode, accessed, bytes, total, status, pinned } = job;
    const percent = cachePercent(job);
    return {
      id, title, episode, accessed, bytes, total, status, pinned, percent,
      source: sourceName || source, failed: !!job.error, filtered: job.extension === "hls" && !!job.filterAds,
      playable: canPlayCache(job, quality, adFilter),
      progress: cacheProgressLabel(job, percent) + (job.parts > 0 && !total && percent !== undefined ? ` · ${percent}%` : ""),
    };
  }) };
  const title = t("媒体缓存", "Media cache");
  return <section id="video-cache" aria-label={title}>
    <PluginPage user={user} plugin={plugin} title={title} state={state} onCall={invoke} />
  </section>;
}
