import { useEffect, useId, useMemo, useRef, useState } from "react";
import { Link } from "react-router-dom";
import { ArrowUpRight, CircleCheck } from "lucide-react";
import type { PlayerToolsProps, Text } from "../PlayerTools";
import { usePluginEnabled } from "../plugins";
import {
  cacheProgressLabel,
  cacheProblem,
  matchesCacheAdFilter, useCacheAdFilter,
  startEpisodeCache,
  useVideoCache,
  type CacheJob,
} from "./videoCache";

const errors: Record<string, [string, string]> = {
  filter: [
    "去广告插件不可用。恢复插件后可继续缓存。",
    "The ad filter is unavailable. Restore the plugin to resume caching.",
  ],
  network: [
    "片源连接中断，缓存已暂停。稍后可继续。",
    "The source connection dropped. The cache is paused and can resume later.",
  ],
  format: [
    "此媒体格式暂不支持缓存。",
    "This media format cannot be cached.",
  ],
  live: [
    "此播放列表仍在更新，只能缓存已结束的点播节目。",
    "This playlist is still updating. Only finished episodes can be cached.",
  ],
  tracks: [
    "此版本使用独立音视频轨道，请选择其他片源。",
    "This stream uses separate audio or video tracks. Try another source.",
  ],
  protected: [
    "此播放列表使用不支持的加密方式。",
    "The encryption on this playlist is unsupported.",
  ],
  large: [
    "这一集超过了单集缓存上限。",
    "This episode exceeds the per-episode cache limit.",
  ],
  storage: [
    "服务器无法写入缓存目录。",
    "The server could not write to the cache directory.",
  ],
  limit: [
    "服务器缓存空间不足。清理一些缓存后再试。",
    "The server cache is full. Free some space and try again.",
  ],
};

export function cacheState(job: CacheJob | undefined) {
  if (!job) return "";
  switch (job.status) {
    case "ready":
      return "done";
    case "running":
      return "active";
    case "queued":
      return "queued";
    case "paused":
      return job.error ? "failed" : "paused";
    default:
      return "";
  }
}

function mib(bytes: number) {
  return `${(bytes / 1048576).toFixed(1)} MiB`;
}

type EpisodeJob = Extract<CacheJob, { bytes: number }>;

function progress(job: EpisodeJob) {
  const ratio = job.total ? job.bytes / job.total : job.parts ? job.part / job.parts : undefined;
  return ratio === undefined ? undefined : Math.min(99, Math.floor(100 * ratio));
}

function CacheSpeed({ bytes, sampledAt }: { bytes: number; sampledAt: number }) {
  const previous = useRef({ bytes, sampledAt });
  const [rate, setRate] = useState<number>();
  useEffect(() => {
    const elapsed = sampledAt - previous.current.sampledAt;
    if (!elapsed) return;
    const delta = bytes - previous.current.bytes;
    previous.current = { bytes, sampledAt };
    setRate(elapsed > 0 && elapsed <= 10000 && delta >= 0 ? delta * 1000 / elapsed : undefined);
  }, [bytes, sampledAt]);
  if (rate === undefined) return null;
  return <span className="pt-cache-speed">{rate >= 1048576 ? mib(rate) : `${Math.round(rate / 1024)} KiB`}/s</span>;
}

function CacheFeedback({ job, t, sampledAt }: { job: CacheJob; t: Text; sampledAt: number }) {
  if (!("bytes" in job)) {
    return (
      <p role="status">
        {job.status === "stopping"
          ? t("权限已变更，正在停止。", "Source access changed. Stopping.")
          : t("片源已不可访问。", "The source is no longer available.")}
      </p>
    );
  }
  const percent = progress(job);
  const label =
    job.status === "ready"
      ? t("已缓存，可直接播放。", "Cached. Playback starts immediately.")
      : job.status === "running"
        ? t(`正在缓存第 ${job.episode} 集`, `Caching episode ${job.episode}`)
        : job.status === "queued"
          ? t("已排队，等待前面的任务完成。", "Queued behind the episode that is caching now.")
        : job.error
          ? t(...(errors[job.error] ?? errors.network))
          : t("已暂停，可继续。", "Paused. You can resume.");
  return (
    <>
      <div className="pt-cache-actions">
        <p role="status">{label}</p>
        {job.status === "running" && <CacheSpeed key={job.id} bytes={job.bytes} sampledAt={sampledAt} />}
      </div>
      {(job.status === "running" || job.status === "queued") && (
        <div className="pt-transfer pt-cache-progress">
          <progress
            aria-label={t("缓存进度", "Cache progress")}
            max={100}
            value={percent}
          />
          <span>
            {cacheProgressLabel(job)}
            {job.total ? ` · ${mib(job.total)}` : ""}
          </span>
        </div>
      )}
    </>
  );
}

export function OfflinePanel({
  account,
  source,
  id,
  title,
  episode,
  episodes,
  t,
  open,
}: PlayerToolsProps & { account: string; t: Text; open: boolean }) {
  const query = useVideoCache(account, open);
  const statusId = useId();
  const [selected, setSelected] = useState<Set<number>>(() => new Set([episode]));
  const [group, setGroup] = useState(() => Math.floor((episode - 1) / 24));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>();
  const [status, setStatus] = useState("");
  const locked = useRef(false);
  const count = Math.max(1, episodes?.length || 1);
  const pageCount = Math.ceil(count / 24);
  const numbers = useMemo(() => {
    const first = group * 24 + 1;
    return Array.from({ length: Math.min(24, count - first + 1) }, (_, index) => first + index);
  }, [group, count]);
  useEffect(() => {
    if (!open) setStatus("");
  }, [open]);
  const { enabled: filterAds, fingerprint } = useCacheAdFilter();
  const jobs = query.data?.jobs.filter((job) => "episode" in job && matchesCacheAdFilter(job, filterAds, fingerprint)) ?? [];
  const jobFor = (n: number) =>
    jobs.find(
      (item) =>
        "episode" in item &&
        item.source === source &&
        item.videoId === id &&
        item.episode === n,
    );
  const active = jobs.filter(
    (item) =>
      "episode" in item &&
      item.source === source &&
      item.videoId === id &&
      (item.status === "running" || item.status === "queued"),
  );
  const running = active.find((item) => item.status === "running");
  const queued = active.filter((item) => item.status === "queued").length;
  const cachedCount = jobs.filter(
    (item) =>
      "episode" in item &&
      item.source === source &&
      item.videoId === id &&
      item.status === "ready",
  ).length;
  async function cacheSelected() {
    if (!selected.size || locked.current) return;
    locked.current = true;
    setBusy(true);
    setError(undefined);
    setStatus("submitting");
    const choices = [...selected].sort((a, b) => a - b);
    try {
      let failed = 0;
      for (const n of choices) {
        try {
          await startEpisodeCache(account, { source, videoId: id, episode: n });
        } catch (cause) {
          // One rejected episode must not drop the rest of the batch.
          failed += 1;
          setError(cause);
        }
      }
      setStatus(failed && failed === choices.length ? "failed" : "queued");
      await query.refetch();
    } catch (cause) {
      setError(cause);
      setStatus("failed");
    } finally {
      locked.current = false;
      setBusy(false);
    }
  }
  function toggle(n: number) {
    setSelected((current) => {
      const next = new Set(current);
      if (next.has(n)) next.delete(n);
      else next.add(n);
      return next;
    });
  }
  if (!open) return null;
  const cachedLabel = t("已缓存", "Cached");
  return (
    <div className="pt-body">
      <section className="pt-group" aria-label={t("缓存范围", "Cache range")}>
        <div className="pt-cache-heading">
          <h3 className="pt-group-title">{t("选择剧集", "Choose episodes")}</h3>
          <Link className="pt-cache-manage" to="/downloads?tab=cache#video-cache">
            {t("管理缓存", "Manage cache")}
            <ArrowUpRight size={15} aria-hidden />
          </Link>
        </div>
        <span className="sr-only" id={statusId}>{cachedLabel}</span>
        <div className="pt-fields">
          {pageCount > 1 && (
            <label>
              {t("集数范围", "Episode range")}
              <select value={group} onChange={(event) => setGroup(Number(event.target.value))}>
                {Array.from({ length: pageCount }, (_, index) => (
                  <option key={index} value={index}>
                    {index * 24 + 1} – {Math.min(count, (index + 1) * 24)}
                  </option>
                ))}
              </select>
            </label>
          )}
          <div className="pt-episode-grid">
            {numbers.map((n) => {
              const job = jobFor(n);
              const state = cacheState(job);
              const label = t(`第 ${n} 集`, `Episode ${n}`);
              const percent = job?.status === "running" && "bytes" in job ? progress(job) : undefined;
              const detail = state === "active" ? t("缓存中", "Caching") + (percent === undefined ? "" : ` ${percent}%`)
                : state === "queued" ? t("排队中", "Queued") : state === "failed" ? t("失败", "Failed") : undefined;
              return (
                <button
                  key={n}
                  type="button"
                  className="pt-episode"
                  data-state={state}
                  aria-pressed={selected.has(n)}
                  aria-label={label}
                  aria-describedby={state === "done" ? statusId : detail ? `${statusId}-${n}` : undefined}
                  title={state === "done" ? cachedLabel : detail}
                  onClick={() => toggle(n)}
                >
                  {percent !== undefined && <span aria-hidden className="pt-water" style={{ transform: `translateY(${100 - percent}%)` }} />}
                  <span>{String(n).padStart(2, "0")}</span>
                  {detail && <small id={`${statusId}-${n}`}>{percent === undefined ? detail : `${percent}%`}</small>}
                  {state === "done" && <CircleCheck className="pt-episode-cached" size={14} aria-hidden />}
                </button>
              );
            })}
          </div>
          <div className="pt-row">
            <button type="button" onClick={() => setSelected(new Set(numbers))}>
              {t("本页全选", "Select this page")}
            </button>
            <button type="button" onClick={() => setSelected(new Set())}>
              {t("清空选择", "Clear selection")}
            </button>
          </div>
        </div>
      </section>
      <section className="pt-group" aria-label={t("缓存操作", "Cache actions")}>
        <div className="pt-fields">
          <div className="pt-cache-actions">
            <p className="pt-hint">
              {t(
                `已选 ${selected.size} 集 · ${cachedCount} 集已缓存${queued ? ` · ${queued} 集排队` : ""}`,
                `${selected.size} selected · ${cachedCount} cached${queued ? ` · ${queued} queued` : ""}`,
              )}
            </p>
            <button
              type="button"
              className="pt-primary"
              disabled={!selected.size || busy}
              onClick={cacheSelected}
            >
              {t("缓存所选", "Cache selected")}
            </button>
          </div>
          {status === "queued" && (
            <p role="status">
              {t("已提交，关闭页面后仍会继续。", "Submitted. It keeps running after you close the page.")}
            </p>
          )}
          {status === "failed" && error != null && (
            <p role="status">{cacheProblem(error, t)}</p>
          )}
          {running && !query.isError && <CacheFeedback key={`${account}:${running.id}`} job={running} t={t} sampledAt={query.dataUpdatedAt} />}
          {query.isError && <p role="status">{cacheProblem(query.error, t)}</p>}
        </div>
      </section>
    </div>
  );
}

