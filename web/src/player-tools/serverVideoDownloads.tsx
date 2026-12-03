import { useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router-dom";
import { ApiError, client, query } from "../api";
import { DownloadAccountChanged, downloadApi } from "../DownloadAction";
import { useDownloadAccountChanged } from "../downloadAccount";
import { ListSkeleton } from "../ListSkeleton";
import type { Text } from "../PlayerTools";
import { useText } from "../preferences";
import { Problem } from "../ui";

type Episode = { source: string; videoId: string; episode: number };
export type ServerJob = { id: string; status: "unavailable" | "stopping" } | (Episode & {
  id: string;
  title: string;
  status: "running" | "paused" | "ready";
  bytes: number;
  total: number | null;
  error: string | null;
});
type Action = { start: Episode } | { pause: string } | { remove: string };
const base = "/api/video-downloads";
const taskPath = (id: string) => `${base}/${encodeURIComponent(id)}`;
export const serverVideo = (user: string, id: string) => query(`${taskPath(id)}/stream`, { expectedUser: user });
export const serverRunning = (job: ServerJob) => job.status === "running" || job.status === "stopping";

export function useServerVideoDownloads(user: string, enabled: boolean) {
  const key = ["server-video-downloads", user];
  const changed = useDownloadAccountChanged(user);
  const jobs = useQuery({
    queryKey: key,
    enabled: enabled && !changed,
    queryFn: ({ signal }) => downloadApi<{ jobs: ServerJob[] }>(user, query(base, { expectedUser: user }), { signal }),
    refetchOnMount: "always",
    refetchOnWindowFocus: "always",
    refetchInterval: ({ state }) => state.data?.jobs.some(serverRunning) ? 1700 : false,
  });
  const gate = useRef(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>();
  const [pausing, setPausing] = useState<string>();
  async function act(action: Action) {
    if (gate.current || changed || !enabled) return false;
    gate.current = true;
    setBusy(true);
    setError(undefined);
    try {
      const endpoint = "start" in action ? base : "pause" in action ? `${taskPath(action.pause)}/pause` : taskPath(action.remove);
      const job = await downloadApi<ServerJob | undefined>(user, query(endpoint, { expectedUser: user }), {
        method: "remove" in action ? "DELETE" : "POST",
        body: "start" in action ? JSON.stringify(action.start) : undefined,
      });
      if (job) {
        client.setQueryData<{ jobs: ServerJob[] }>(key, (data) => ({ jobs: [job, ...(data?.jobs ?? []).filter((item) => item.id !== job.id)] }));
        setPausing(undefined);
      }
      if ("pause" in action) setPausing(action.pause);
      return true;
    } catch (cause) {
      setError(cause);
      return false;
    } finally {
      await client.invalidateQueries({ queryKey: key });
      gate.current = false;
      setBusy(false);
    }
  }
  return { jobs, changed, busy, error, pausing, act };
}

export function serverProblem(error: unknown, t: Text) {
  if (error instanceof ApiError) {
    if (error.status === 415) return t("服务器下载支持 MP4 和 WebM 直链。M3U8 可保存到设备。", "Server downloads support direct MP4 and WebM links. Save M3U8 to your device.");
    if (error.message === "Archive capacity reached") return t("服务器下载已满。请等待任务完成或删除旧下载。", "Wait for an active download to finish or delete an older download.");
    if (error.status === 403 || error.status === 404) return t("任务或片源已不可访问。", "The download or source is no longer available.");
  }
  return t("未能确认操作结果。请查看任务状态后再试。", "The operation could not be confirmed. Check the task status before trying again.");
}

const errorLabels: Record<string, [string, string]> = {
  limit: ["已达到文件大小上限。", "The file reached the size limit."],
  format: ["片源没有返回支持的视频格式。", "The source did not return a supported video format."],
  storage: ["无法写入服务器存储。", "Could not write to server storage."],
  range: ["片源返回了不一致的续传数据。", "The source returned inconsistent resume data."],
};
const mib = (bytes: number) => `${(bytes / 1048576).toFixed(1)} MiB`;

export function ServerJobStatus({ job, t, pausing }: { job: ServerJob; t: Text; pausing: boolean }) {
  if (!("bytes" in job)) return <p>{job.status === "stopping" ? t("权限已变更，正在停止。", "Source access changed. Stopping…") : t("片源已不可访问。", "The source is no longer available.")}</p>;
  const label = job.status === "ready" ? t("已保存。", "Saved.")
    : job.status === "running" ? pausing ? t("正在暂停…", "Pausing…") : t("正在下载…", "Downloading…")
    : job.error ? t(...(errorLabels[job.error] ?? ["下载已中断，可手动继续。", "Download was interrupted. You can resume it."])) : t("已暂停。", "Paused.");
  return <>
    <p role="status">{label}</p>
    {job.status === "running" && <div className="pt-transfer">
      <progress aria-label={t("服务器下载进度", "Server download progress")} max={job.total ?? 1} value={job.total ? job.bytes : undefined} />
      <small>{mib(job.bytes)}{job.total ? ` / ${mib(job.total)}` : ""}</small>
    </div>}
  </>;
}

export function ServerEpisodeDownload({ user, episode, direct }: { user: string; episode: Episode; direct: boolean }) {
  const t = useText();
  const { jobs, changed, busy, error, pausing, act } = useServerVideoDownloads(user, true);
  const job = jobs.data?.jobs.find((item) => "source" in item && item.source === episode.source && item.videoId === episode.videoId && item.episode === episode.episode);
  if (changed) return <DownloadAccountChanged />;
  return <div className="server-episode-download">
    <h3>{t("保存到服务器", "Save to server")}</h3>
    {job && <ServerJobStatus job={job} t={t} pausing={pausing === job.id} />}
    {jobs.isPending ? <ListSkeleton count={1} label={t("正在加载服务器下载…", "Loading server downloads…")} />
      : jobs.isError ? <Problem retry={jobs.refetch}>{serverProblem(jobs.error, t)}</Problem>
      : job?.status === "ready" ? <Link to="/downloads?status=done#video-downloads">{t("在下载任务中播放", "Play from download tasks")}</Link>
      : job?.status === "running" ? <button type="button" disabled={busy || pausing === job.id} onClick={() => void act({ pause: job.id })}>{t("暂停", "Pause")}</button>
      : direct ? <button type="button" disabled={busy} onClick={() => void act({ start: episode })}>{job ? t("继续下载", "Resume download") : t("开始服务器下载", "Start server download")}</button>
      : <p>{t("服务器下载支持 MP4 和 WebM 直链。M3U8 可保存到设备。", "Server downloads support direct MP4 and WebM links. Save M3U8 to your device.")}</p>}
    {error != null && <Problem>{serverProblem(error, t)}</Problem>}
  </div>;
}
