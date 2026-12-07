import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { CloudDownload, Download, Network, Server } from "lucide-react";
import { useSearchParams } from "react-router-dom";
import { query } from "./api";
import { downloadApi } from "./DownloadAction";
import IdentityDialog from "./IdentityDialog";
import { ListSkeleton } from "./ListSkeleton";
import { useLang, useText } from "./preferences";
import { Button, Problem } from "./ui";
import {
  cachePercent,
  cacheProgressLabel,
  cacheProblem,
  pauseCache,
  removeCache,
  startEpisodeCache,
  useVideoCache,
  type CacheJob,
} from "./player-tools/videoCache";

type CacheRow = Extract<CacheJob, { bytes: number }>;

function cacheVideo(user: string, id: string) {
  return query(`/api/video-cache/${encodeURIComponent(id)}`, { expectedUser: user });
}

function CacheStatus({ job, t }: { job: CacheRow; t: (zh: string, en: string) => string }) {
  const percent = cachePercent(job);
  const label =
    job.status === "ready"
      ? t("已缓存。", "Cached.")
      : job.status === "running"
        ? t("正在缓存…", "Caching…")
        : job.status === "queued"
          ? t("排队中…", "Queued…")
          : job.error
            ? t("缓存已中断，可继续。", "Caching was interrupted. You can resume it.")
            : t("已暂停。", "Paused.");
  return (
    <>
      <p role="status">{label}</p>
      {(job.status === "running" || job.status === "queued") && (
        <div className="pt-transfer">
          <progress aria-label={t("缓存进度", "Cache progress")} max={100} value={percent} />
          <small>{percent === undefined ? cacheProgressLabel(job) : `${percent}%`}</small>
        </div>
      )}
    </>
  );
}

type Receipt = { id: string; provider: string; tool: string; instance: string; title: string | null; status: "submitted" | "unknown"; at: number };
export const downloadIcons = { qbittorrent: Network, openlist: CloudDownload };

export default function DownloadTasks({ user, serverEnabled }: { user: string; serverEnabled: boolean | undefined }) {
  const t = useText(), lang = useLang();
  const [params, setParams] = useSearchParams();
  const filter = params.get("status") || "active";
  const tabs = [
    { id: "active", label: t("下载中", "In progress") },
    { id: "done", label: t("已完成", "Completed") },
    { id: "remote", label: t("远程投递", "Remote submissions") },
  ];
  const selected = tabs.find(({ id }) => id === filter)?.id ?? "active";
  const [playing, play] = useState<string>();
  const [removing, remove] = useState<CacheRow>();
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<unknown>();
  const cache = useVideoCache(user, serverEnabled === true);
  const changed = false;
  const receipts = useQuery({
    queryKey: ["download-history", user],
    queryFn: ({ signal }) => downloadApi<{ tasks: Receipt[] }>(user, query("/api/downloads/tasks", { expectedUser: user }), { signal }),
    enabled: selected === "remote",
    refetchOnMount: "always",
    refetchOnWindowFocus: "always",
  });
  async function act(job: CacheRow, action: "pause" | "remove" | "resume") {
    if (busy) return false;
    setBusy(true);
    setActionError(undefined);
    try {
      if (action === "pause") await pauseCache(user, job.id);
      else if (action === "remove") await removeCache(user, job.id);
      else await startEpisodeCache(user, { source: job.source, videoId: job.videoId, episode: job.episode });
      await cache.refetch();
      return true;
    } catch (cause) {
      setActionError(cause);
      return false;
    } finally {
      setBusy(false);
    }
  }
  const serverRows = serverEnabled && !cache.isError
    ? (cache.data?.jobs ?? []).filter(
        (job): job is CacheRow =>
          "bytes" in job &&
          (selected === "done" ? job.status === "ready" : job.status !== "ready"),
      )
    : [];
  const hasTasks = serverRows.length > 0;
  const tasksPending = serverEnabled === undefined || (serverEnabled && cache.isPending);
  const recent = receipts.data?.tasks ?? [];
  const player = selected === "done" ? serverRows.find((row) => row.id === playing) : undefined;
  const date = new Intl.DateTimeFormat(lang === "zh" ? "zh-CN" : "en", { dateStyle: "medium", timeStyle: "short" });
  if (changed) return null;
  return <section id="video-downloads" className="download-card video-downloads" aria-label={t("下载任务", "Download tasks")}>
    <div className="download-filters" role="group" aria-label={t("按状态筛选", "Filter by status")}>
      {tabs.map(({ id, label }) => <button key={id} type="button" aria-pressed={selected === id} onClick={() => {
        const next = new URLSearchParams(params);
        if (id === "active") next.delete("status"); else next.set("status", id);
        setParams(next, { replace: true });
        play(undefined);
      }}>{label}</button>)}
    </div>
    {player && <video className="download-player" controls playsInline preload="metadata" aria-label={player.title} src={cacheVideo(user, player.id)} />}
    {selected === "remote" ? receipts.isPending ? <ListSkeleton label={t("正在加载远程投递回执…", "Loading remote submission receipts…")} />
      : receipts.isError ? <Problem retry={receipts.refetch}>{t("无法读取远程投递回执。", "Could not load remote submission receipts.")}</Problem>
      : recent.length ? <ul className="download-task-list" role="list">
        {recent.map((task) => {
          const Icon = Object.hasOwn(downloadIcons, task.provider) ? downloadIcons[task.provider as keyof typeof downloadIcons] : Download;
          return <li key={task.id}>
            <span className="download-tool-icon"><Icon size={20} aria-hidden /></span>
            <div className="download-task-name"><strong dir="auto">{task.title || t("磁力下载", "Magnet download")}</strong><small>{task.tool} · {task.instance}</small></div>
            <div className="download-task-state"><strong>{task.status === "submitted" ? t("已提交", "Submitted") : t("待确认", "Unconfirmed")}</strong>
              {Number.isFinite(task.at) && Math.abs(task.at) <= 8.64e15 && <small>{date.format(task.at)}</small>}</div>
          </li>;
        })}
      </ul> : <p className="download-empty">{t("暂无远程投递。", "No remote submissions yet.")}</p> : <>
      {!hasTasks && tasksPending && <ListSkeleton label={t("正在加载下载任务…", "Loading download tasks…")} />}
      {serverEnabled && cache.isError && <Problem retry={cache.refetch}>{cacheProblem(cache.error, t)}</Problem>}
      {hasTasks ? <ul className="download-task-list" role="list">
        {serverRows.map((job) => <li key={job.id}>
          <span className="download-tool-icon"><Server size={20} aria-hidden /></span>
          <div className="download-task-name"><strong dir="auto">{job.title}</strong><small>{t("服务器", "Server")}{t(` · 第 ${job.episode} 集`, ` · Episode ${job.episode}`)}</small></div>
          <div className="download-task-state"><CacheStatus job={job} t={t} /></div>
          <div className="download-instance-actions">
            {job.status === "ready" && <Button className="secondary" onPress={() => play(playing === job.id ? undefined : job.id)}>{playing === job.id ? t("关闭播放", "Close player") : t("播放", "Play")}</Button>}
            {job.status === "paused" && <Button className="secondary" disabled={busy} onPress={() => void act(job, "resume")}>{t("继续", "Resume")}</Button>}
            {(job.status === "running" || job.status === "queued") && <Button className="secondary" disabled={busy} onPress={() => void act(job, "pause")}>{t("暂停", "Pause")}</Button>}
            {job.status !== "running" && job.status !== "queued" && <Button className="secondary" disabled={busy} onPress={() => remove(job)}>{t("删除", "Delete")}</Button>}
          </div>
        </li>)}
      </ul> : !tasksPending && (!serverEnabled || cache.isSuccess) && <p className="download-empty">{selected === "done" ? t("暂无已完成的下载。", "No completed downloads yet.") : t("暂无进行中的下载。", "No downloads in progress.")}</p>}
    </>}
    {actionError != null && !removing && <Problem>{cacheProblem(actionError, t)}</Problem>}
    {removing && <IdentityDialog title={t("删除服务器下载", "Delete server download")} busy={busy} onDismiss={() => remove(undefined)}>
      <div className="download-editor">
        <p>{t(`从服务器删除「${removing.title}」？`, `Delete ${removing.title} from the server?`)}</p>
        {actionError != null && <Problem>{cacheProblem(actionError, t)}</Problem>}
        <footer className="download-dialog-actions">
          <Button className="secondary" disabled={busy} onPress={() => remove(undefined)}>{t("取消", "Cancel")}</Button>
          <Button className="identity-danger" disabled={busy} onPress={async () => {
            if (await act(removing, "remove")) remove(undefined);
          }}>{t("删除下载", "Delete download")}</Button>
        </footer>
      </div>
    </IdentityDialog>}
  </section>;
}
