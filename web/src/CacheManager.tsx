import { useState } from "react";
import { Link } from "react-router-dom";
import { HardDriveDownload, Pin, PinOff, Trash2 } from "lucide-react";
import { client } from "./api";
import { ListSkeleton } from "./ListSkeleton";
import { useText } from "./preferences";
import { Button, Empty, Problem } from "./ui";
import type { Text } from "./PlayerTools";
import {
  cachePercent,
  cachePlayLink,
  canPlayCache,
  useCacheAdFilter,
  cacheProgressLabel,
  cacheKey,
  cacheProblem,
  clearCache,
  pauseCache,
  pinCache,
  removeCache,
  useVideoCache,
  type CacheJob,
} from "./player-tools/videoCache";

function gib(bytes: number) {
  return `${(bytes / 1073741824).toFixed(2)} GiB`;
}
function mib(bytes: number) {
  return `${(bytes / 1048576).toFixed(1)} MiB`;
}
function when(value: number, lang: string) {
  if (!value) return "—";
  return new Intl.DateTimeFormat(lang === "zh" ? "zh-CN" : "en", {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(value * 1000);
}

function CacheRow({
  job,
  playable,
  t,
  lang,
  busy,
  act,
}: {
  job: Extract<CacheJob, { bytes: number }>;
  playable: boolean;
  t: Text;
  lang: string;
  busy: boolean;
  act: (action: "pause" | "remove" | "pin") => void;
}) {
  const percent = cachePercent(job);
  return (
    <li>
      <span className="download-tool-icon">
        <HardDriveDownload size={20} aria-hidden />
      </span>
      <div className="download-task-name">
        <strong dir="auto">{job.title}</strong>
        <small>
          {job.sourceName || job.source} · {t(`第 ${job.episode} 集`, `Episode ${job.episode}`)}
          {job.extension === "hls" && job.filterAds && ` · ${t("去广告模式", "Ad filter")}`} · {mib(job.bytes)}
          {job.total ? ` / ${mib(job.total)}` : ""} ·{" "}
          {t(`最近播放 ${when(job.accessed, lang)}`, `Last played ${when(job.accessed, lang)}`)}
        </small>
      </div>
      <div className="download-task-state">
        <strong>
          {job.status === "ready"
            ? t("已缓存", "Cached")
            : job.status === "running"
              ? t("正在缓存", "Caching")
              : job.status === "queued"
                ? t("排队中", "Queued")
              : job.error
                ? t("失败", "Failed")
                : t("已暂停", "Paused")}
        </strong>
        {(job.status === "running" || job.status === "queued") && (
          <div className="pt-transfer">
            <progress aria-label={t("缓存进度", "Cache progress")} max={100} value={percent ?? 0} />
            <small>{job.status === "queued" && !job.bytes ? t("等待下载", "Waiting to download") : cacheProgressLabel(job, percent)}{job.parts > 0 && !job.total && percent !== undefined && ` · ${percent}%`}</small>
          </div>
        )}
      </div>
      <div className="download-instance-actions">
        {playable && <Link className="secondary" to={cachePlayLink(job)} state={{ autoplay: true }}>{job.status === "ready" ? t("播放", "Play") : t("边下边播", "Play while caching")}</Link>}
        {job.status === "running" || job.status === "queued" ? (
          <Button className="secondary" disabled={busy} onPress={() => act("pause")}>
            {t("暂停", "Pause")}
          </Button>
        ) : (
          <Button className="secondary" disabled={busy} onPress={() => act("pin")}>
            {job.pinned ? <PinOff size={16} aria-hidden /> : <Pin size={16} aria-hidden />}
            {job.pinned ? t("取消固定", "Unpin") : t("固定", "Pin")}
          </Button>
        )}
        <Button className="secondary" disabled={busy || job.status === "running" || job.status === "queued"} onPress={() => act("remove")}>
          <Trash2 size={16} aria-hidden />
          {t("删除", "Delete")}
        </Button>
      </div>
    </li>
  );
}

export default function CacheManager({ user }: { user: string }) {
  const t = useText();
  const lang = t("zh", "en");
  const adFilter = useCacheAdFilter();
  const cache = useVideoCache(user, true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>();
  const [confirmClear, setConfirmClear] = useState(false);
  const data = cache.data;
  const jobs = (data?.jobs ?? []).filter(
    (job): job is Extract<CacheJob, { bytes: number }> => "bytes" in job,
  );
  const used = data?.used ?? 0;
  const limit = data?.limit ?? 0;
  const percent = limit ? Math.min(100, (used / limit) * 100) : 0;
  const requests = data ? data.hits + data.misses : 0;
  const hitRate = requests ? Math.round((data!.hits / requests) * 100) : undefined;
  async function act(job: Extract<CacheJob, { bytes: number }>, action: "pause" | "remove" | "pin") {
    if (busy) return;
    setBusy(true);
    setError(undefined);
    try {
      if (action === "pause") await pauseCache(user, job.id);
      else if (action === "remove") await removeCache(user, job.id);
      else await pinCache(user, job.id, !job.pinned);
      await cache.refetch();
    } catch (cause) {
      setError(cause);
    } finally {
      setBusy(false);
    }
  }
  async function clear() {
    if (busy) return;
    setBusy(true);
    setError(undefined);
    try {
      await clearCache(user);
      setConfirmClear(false);
      await cache.refetch();
    } catch (cause) {
      setError(cause);
    } finally {
      setBusy(false);
    }
  }
  if (cache.isPending) {
    return <ListSkeleton count={3} label={t("正在加载缓存…", "Loading the cache…")} />;
  }
  if (cache.isError) {
    return <Problem retry={cache.refetch}>{cacheProblem(cache.error, t)}</Problem>;
  }
  return (
    <section id="video-cache" className="download-card video-downloads" aria-label={t("媒体缓存", "Media cache")}>
      <div className="cache-usage">
        <div className="cache-usage-head">
          <strong>{t("服务器缓存", "Server cache")}</strong>
          <span>
            {gib(used)} / {gib(limit)}
          </span>
        </div>
        <progress
          aria-label={t("已用缓存空间", "Cache space used")}
          max={100}
          value={percent}
        />
        <p>
          {t(
            `${data?.entries ?? 0} 个已缓存 · ${data?.queued ?? 0} 个排队 · 命中率 ${hitRate === undefined ? "—" : `${hitRate}%`} · 保留 ${data?.retentionDays ?? 30} 天`,
            `${data?.entries ?? 0} cached · ${data?.queued ?? 0} queued · ${hitRate === undefined ? "no samples yet" : `${hitRate}% hit rate`} · kept ${data?.retentionDays ?? 30} days`,
          )}
        </p>
      </div>
      {jobs.length ? (
        <ul className="download-task-list" role="list">
          {jobs.map((job) => (
            <CacheRow
              key={job.id}
              job={job}
              playable={canPlayCache(job, data?.quality, adFilter)}
              t={t}
              lang={lang}
              busy={busy}
              act={(action) => void act(job, action)}
            />
          ))}
        </ul>
      ) : (
        <Empty figure="storage" title={t("还没有缓存", "No cached episodes yet")}
          hint={t("在播放器的「视频缓存」里选择剧集。", "Pick episodes under Video cache in the player.")} />
      )}
      <div className="download-instance-actions">
        {confirmClear ? (
          <>
            <Button className="secondary" disabled={busy} onPress={() => setConfirmClear(false)}>
              {t("取消", "Cancel")}
            </Button>
            <Button className="identity-danger" disabled={busy} onPress={clear}>
              {t("清除全部未固定缓存", "Clear all unpinned")}
            </Button>
          </>
        ) : (
          <Button className="secondary" disabled={busy || !jobs.length} onPress={() => setConfirmClear(true)}>
            <Trash2 size={16} aria-hidden />
            {t("清理缓存", "Clear cache")}
          </Button>
        )}
      </div>
      {error != null && <Problem>{cacheProblem(error, t)}</Problem>}
    </section>
  );
}

export function refreshCache(user: string) {
  void client.invalidateQueries({ queryKey: cacheKey(user) });
}
