import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { CloudDownload, Download, HardDriveDownload, Network, Server } from "lucide-react";
import { useSearchParams } from "react-router-dom";
import { query } from "./api";
import { downloadApi } from "./DownloadAction";
import IdentityDialog from "./IdentityDialog";
import { ListSkeleton } from "./ListSkeleton";
import { useLang, useText } from "./preferences";
import { Button, Problem } from "./ui";
import { TaskFeedback } from "./player-tools/OfflinePanel";
import { ServerJobStatus, serverProblem, serverRunning, serverVideo, useServerVideoDownloads, type ServerJob } from "./player-tools/serverVideoDownloads";
import { cancelVideoTask, removeVideoTask, useVideoTasks } from "./player-tools/videoDownloadTasks";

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
  const [removing, remove] = useState<ServerJob>();
  const server = useServerVideoDownloads(user, serverEnabled === true);
  const receipts = useQuery({
    queryKey: ["download-history", user],
    queryFn: ({ signal }) => downloadApi<{ tasks: Receipt[] }>(user, query("/api/downloads/tasks", { expectedUser: user }), { signal }),
    enabled: selected === "remote" && !server.changed,
    refetchOnMount: "always",
    refetchOnWindowFocus: "always",
  });
  const browserRows = useVideoTasks(user).filter((job) => (job.status === "done") === (selected === "done"));
  const serverRows = serverEnabled && !server.jobs.isError ? server.jobs.data?.jobs.filter((job) => (job.status === "ready") === (selected === "done")) ?? [] : [];
  const hasTasks = serverRows.length > 0 || browserRows.length > 0;
  const tasksPending = serverEnabled === undefined || serverEnabled && server.jobs.isPending;
  const recent = receipts.data?.tasks ?? [];
  const player = selected === "done" ? serverRows.find((row) => row.id === playing) : undefined;
  const date = new Intl.DateTimeFormat(lang === "zh" ? "zh-CN" : "en", { dateStyle: "medium", timeStyle: "short" });
  if (server.changed) return null;
  return <section id="video-downloads" className="download-card video-downloads" aria-label={t("下载任务", "Download tasks")}>
    <div className="download-filters" role="group" aria-label={t("按状态筛选", "Filter by status")}>
      {tabs.map(({ id, label }) => <button key={id} type="button" aria-pressed={selected === id} onClick={() => {
        const next = new URLSearchParams(params);
        if (id === "active") next.delete("status"); else next.set("status", id);
        setParams(next, { replace: true });
        play(undefined);
      }}>{label}</button>)}
    </div>
    {player && "title" in player && <video className="download-player" controls playsInline preload="metadata" aria-label={player.title} src={serverVideo(user, player.id)} />}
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
      {serverEnabled && server.jobs.isError && <Problem retry={server.jobs.refetch}>{serverProblem(server.jobs.error, t)}</Problem>}
      {hasTasks ? <ul className="download-task-list" role="list">
        {serverRows.map((job) => <li key={job.id}>
          <span className="download-tool-icon"><Server size={20} aria-hidden /></span>
          <div className="download-task-name"><strong dir="auto">{"title" in job ? job.title : t("服务器下载", "Server download")}</strong><small>{t("服务器", "Server")}{"episode" in job && t(` · 第 ${job.episode} 集`, ` · Episode ${job.episode}`)}</small></div>
          <div className="download-task-state"><ServerJobStatus job={job} t={t} pausing={server.pausing === job.id} /></div>
          <div className="download-instance-actions">
            {job.status === "ready" && <Button className="secondary" onPress={() => play(playing === job.id ? undefined : job.id)}>{playing === job.id ? t("关闭播放", "Close player") : t("播放", "Play")}</Button>}
            {job.status === "paused" && "source" in job && <Button className="secondary" disabled={server.busy} onPress={() => void server.act({ start: { source: job.source, videoId: job.videoId, episode: job.episode } })}>{t("继续", "Resume")}</Button>}
            {job.status === "running" && <Button className="secondary" disabled={server.busy || server.pausing === job.id} onPress={() => void server.act({ pause: job.id })}>{t("暂停", "Pause")}</Button>}
            {!serverRunning(job) && <Button className="secondary" disabled={server.busy} onPress={() => remove(job)}>{t("删除", "Delete")}</Button>}
          </div>
        </li>)}
        {browserRows.map((job) => <li key={job.id}>
          <span className="download-tool-icon"><HardDriveDownload size={20} aria-hidden /></span>
          <div className="download-task-name"><strong dir="auto">{job.filename}</strong><small>{t("本机浏览器", "This browser")}</small></div>
          <div className="download-task-state"><TaskFeedback task={job} t={t} /></div>
          {job.status === "saving" ? <Button className="secondary" onPress={() => cancelVideoTask(job)}>{t("取消下载", "Cancel download")}</Button>
            : job.status !== "finishing" && <Button className="secondary" onPress={() => removeVideoTask(job)}>{t("移除记录", "Remove entry")}</Button>}
        </li>)}
      </ul> : !tasksPending && (!serverEnabled || server.jobs.isSuccess) && <p className="download-empty">{selected === "done" ? t("暂无已完成的下载。", "No completed downloads yet.") : t("暂无进行中的下载。", "No downloads in progress.")}</p>}
    </>}
    {server.error != null && !removing && <Problem>{serverProblem(server.error, t)}</Problem>}
    {removing && <IdentityDialog title={t("删除服务器下载", "Delete server download")} busy={server.busy} onDismiss={() => remove(undefined)}>
      <div className="download-editor">
        <p>{"title" in removing ? t(`从服务器删除「${removing.title}」？`, `Delete ${removing.title} from the server?`) : t("从服务器删除此下载？", "Delete this download from the server?")}</p>
        {server.error != null && <Problem>{serverProblem(server.error, t)}</Problem>}
        <footer className="download-dialog-actions">
          <Button className="secondary" disabled={server.busy} onPress={() => remove(undefined)}>{t("取消", "Cancel")}</Button>
          <Button className="identity-danger" disabled={server.busy} onPress={async () => {
            if (await server.act({ remove: removing.id })) remove(undefined);
          }}>{t("删除下载", "Delete download")}</Button>
        </footer>
      </div>
    </IdentityDialog>}
  </section>;
}
