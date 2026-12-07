import { useEffect, useId, useMemo, useRef, useState } from "react";
import { Link } from "react-router-dom";
import { availableFormats, canStreamToDisk, prepare, saveEpisode, type ExportFormat, type Plan } from "./offline";
import { savedValue, storeValue } from "./playback";
import { canSaveFolder, localVideoKey, saveToFolder } from "./localVideo";
import { ServerEpisodeDownload } from "./serverVideoDownloads";
import { cancelQueuedVideoTasks, cancelVideoTask, queueVideoTasks, removeVideoTask, startVideoTask, useVideoTasks, type VideoTask, type VideoTaskRequest } from "./videoDownloadTasks";
import type { PlayerToolsProps, Text } from "../PlayerTools";

const errors: Record<string, [string, string]> = {
  access: [
    "片源拒绝了下载。请刷新播放页或更换片源。",
    "The source declined the download. Reload the player or try another source.",
  ],
  network: [
    "连接多次中断。网络恢复后可重试。",
    "The connection kept dropping. Try again when it improves.",
  ],
  range: [
    "片源返回的续传位置不一致，请重新保存。",
    "The source returned an inconsistent byte range. Start a new export.",
  ],
  format: [
    "此媒体格式暂不支持离线导出。",
    "This media format cannot be exported.",
  ],
  live: [
    "此播放列表仍在更新，只能保存已结束的点播节目。",
    "This playlist is still updating. Only finished episodes can be saved.",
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
    "播放列表超过了导出限制（ZIP 最大 4 GiB）。",
    "This playlist exceeds the export limits (4 GiB per ZIP).",
  ],
  join: [
    "这条片源无法合并成所选格式。请选择 ZIP。",
    "This source could not be joined into the selected format. Choose ZIP.",
  ],
  disk: [
    "未能写入文件，请检查存储空间和写入权限。",
    "Could not write the file. Check disk space and write permission.",
  ],
};
const mib = (bytes: number) => `${(bytes / 1048576).toFixed(1)} MiB`;
export function TaskFeedback({ task, t }: { task: VideoTask; t: Text }) {
  const progress = task.progress;
  const segments = progress && progress.parts > 1;
  return (
    <>
      {task.status === "saving" && progress && (
        <div className="pt-transfer">
          <progress
            aria-label={t("下载进度", "Download progress")}
            max={segments ? progress.parts : task.total ?? 1}
            value={segments ? progress.part : task.total ? progress.bytes : undefined}
          />
          <span>{mib(progress.bytes)}{segments && ` · ${progress.part}/${progress.parts}`}</span>
        </div>
      )}
      <p role="status">
        {task.status === "queued" ? t("排队中", "Queued")
          : task.status === "preparing" ? t("正在检查片源…", "Checking the source…")
          : task.status === "saving" ? progress?.retry ? t("连接中断，正在重试…", "Connection interrupted. Retrying…") : t("正在保存…", "Saving…")
          : task.status === "finishing" ? t("正在完成写入…", "Finishing the file…")
          : task.status === "done" ? t("文件已保存。", "File saved.")
          : task.status === "cancelled" ? t("已取消。", "Cancelled.")
          : t(...(errors[task.error || ""] ?? errors.disk))}
      </p>
    </>
  );
}

export function OfflinePanel({ account, source, id, title, episode, url, episodes, episodeTitles, mirror, t, open, serverDownload }:
  PlayerToolsProps & { account: string; t: Text; open: boolean; serverDownload: boolean }) {
  const tasks = useVideoTasks(account);
  const key = JSON.stringify([source, id, episode]);
  const task = tasks.find((item) => item.id === key);
  const [plans, setPlans] = useState<{ ordinary: Plan; mirrored?: Plan }>();
  const [preferMirror, setPreferMirror] = useState<boolean>();
  const mirrorHint = useId();
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const [selected, setSelected] = useState<Set<number>>(() => new Set([episode]));
  const [group, setGroup] = useState(() => Math.floor((episode - 1) / 24));
  const formatKey = `lune.videoDownloadFormat:${JSON.stringify(account)}`;
  const [preferred, setPreferred] = useState(() => savedValue(formatKey));
  const request = useRef<AbortController | null>(null);
  useEffect(() => () => request.current?.abort(), []);
  const mirrorInput = (canStreamToDisk() || canSaveFolder()) ? mirror?.url : undefined;
  const useMirror = !!plans?.mirrored && (preferMirror ?? mirror?.enabled ?? false);
  const plan = useMirror ? plans?.mirrored : plans?.ordinary;
  const formats = plan ? availableFormats(plan) : [];
  const format = formats.find((value) => value === preferred) ?? formats[0] ?? "original";
  const filenameFor = (n: number) =>
    `${title.replace(/[<>:"'/\\|?*\x00-\x1f]/g, "_").slice(0, 96).replace(/[. ]+$/, "") || t("视频", "Video")} - ${n}.${format === "original" ? plan?.ext || "mp4" : format}`;
  const filename = filenameFor(episode);
  const count = Math.max(1, episodes?.length || 1);
  const pageCount = Math.ceil(count / 24);
  const numbers = useMemo(() => {
    const first = group * 24 + 1;
    return Array.from({ length: Math.min(24, count - first + 1) }, (_, index) => first + index);
  }, [group, count]);
  const taskFor = (n: number) => tasks.find((item) =>
    item.id === JSON.stringify([account, title, n]) || item.id === JSON.stringify([source, id, n]));
  async function check() {
    if (request.current) return;
    const controller = new AbortController();
    const { signal } = controller;
    request.current = controller;
    setStatus("checking");
    setError("");
    try {
      const alternate = mirrorInput
        ? prepare(mirrorInput, AbortSignal.any([signal, AbortSignal.timeout(8000)]), "verified-mirrors").catch(() => undefined)
        : undefined;
      const [ordinary, mirrored] = await Promise.all([prepare(url, signal), alternate]);
      signal.throwIfAborted();
      setPlans({ ordinary, mirrored: ordinary.playlist ? mirrored : undefined });
      setStatus("");
    } catch (reason) {
      setStatus(signal.aborted ? "cancelled" : "failed");
      setError(!signal.aborted && reason instanceof Error && Object.hasOwn(errors, reason.message) ? reason.message : "network");
      controller.abort();
    } finally {
      request.current = null;
    }
  }
  function toggleEpisode(n: number) {
    setSelected((current) => {
      const next = new Set(current);
      if (next.has(n)) {
        next.delete(n);
        cancelQueuedVideoTasks(account, title, [n]);
      } else next.add(n);
      return next;
    });
  }
  function startBatch() {
    if (!selected.size) return;
    const choices = [...selected].sort((a, b) => a - b);
    const prepared = new Map<number, Plan>();
    const useFolder = canSaveFolder();
    const requests: VideoTaskRequest[] = choices.map((n) => ({
      episode: n,
      filename: filenameFor(n),
      prepare: async (signal) => {
        const sourceUrl = episodes?.[n - 1] || url;
        const chosen = await prepare(sourceUrl, signal);
        prepared.set(n, chosen);
        return { plan: chosen, total: chosen.size };
      },
      run: async (signal, update, finishing) => {
        const chosen = prepared.get(n) ?? await prepare(episodes?.[n - 1] || url, signal);
        if (useFolder) {
          await saveToFolder(localVideoKey(account, source, id, n), chosen, filenameFor(n), signal, update, finishing);
        } else {
          await saveEpisode(chosen, format, filenameFor(n), signal, update, finishing);
        }
      },
    }));
    queueVideoTasks(account, title, requests);
  }
  if (!open) return null;
  const native = !!plan && !plan.playlist && new URL(plan.url).origin === location.origin;
  const busy = task?.status === "saving" || task?.status === "finishing" || task?.status === "preparing";
  const activeCount = tasks.filter((item) => item.title === title &&
    (item.status === "queued" || item.status === "preparing" || item.status === "saving" || item.status === "finishing")).length;
  return (
    <div className="pt-body">
      <Link className="pt-link" to="/downloads#video-downloads">{t("查看下载列表", "View downloads")}</Link>
      <section className="pt-group" aria-label={t("下载选项", "Download options")}>
        <h3 className="pt-group-title">{t("下载选项", "Download options")}</h3>
        <div className="pt-fields">
          {plans?.mirrored ? (
            <label className="pt-option">
              <span>
                <input type="checkbox" checked={useMirror} disabled={busy}
                  aria-labelledby={`${mirrorHint}-label`} aria-describedby={mirrorHint}
                  onChange={(event) => setPreferMirror(event.target.checked)} />
                <span id={`${mirrorHint}-label`}>{t("通过已验证分段镜像下载", "Download via verified segment mirrors")}</span>
              </span>
              <small id={mirrorHint}>{t("服务器校验每段 SHA-256。", "The server checks each segment's SHA-256.")}</small>
            </label>
          ) : null}
          {formats.length > 1 && (
            <label>{t("下载格式", "Download format")}
              <select disabled={busy} value={format} onChange={(event) => {
                const value = event.target.value as ExportFormat;
                setPreferred(value);
                storeValue(formatKey, value);
              }}>
                {formats.map((value) => <option key={value} value={value}>{value.toUpperCase()}</option>)}
              </select>
            </label>
          )}
          {format === "zip" && <p className="pt-hint">{t("ZIP 解压后可用 VLC 打开 index.m3u8。", "Extract the ZIP and open index.m3u8 in a player such as VLC.")}</p>}
        </div>
      </section>
      {episodes && episodes.length > 1 && (
        <section className="pt-group" aria-label={t("选择剧集", "Select episodes")}>
          <h3 className="pt-group-title">{t("点击集数选择缓存范围", "Tap episode numbers to choose what to cache")}</h3>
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
                const item = taskFor(n);
                const state = item?.status === "done" ? "done"
                  : item?.status === "failed" ? "failed"
                  : item?.status === "queued" ? "queued"
                  : item?.status === "preparing" ? "preparing"
                  : item?.status === "saving" || item?.status === "finishing" ? "active"
                  : selected.has(n) ? "selected" : "";
                const label = t(`第 ${n} 集`, `Episode ${n}`);
                return (
                  <button key={n} type="button" className="pt-episode" data-state={state}
                    aria-pressed={selected.has(n)} aria-label={label}
                    onClick={() => {
                      if (item?.status === "done" || item?.status === "failed") {
                        cancelQueuedVideoTasks(account, title, [n]);
                        removeVideoTask(item);
                        setSelected((current) => new Set(current).add(n));
                        return;
                      }
                      toggleEpisode(n);
                    }}>
                    <span>{String(n).padStart(2, "0")}</span>
                    {item?.status === "saving" && item.progress && (
                      <small>{Math.round(item.progress.bytes / Math.max(1, item.total || 1) * 100)}%</small>
                    )}
                    {state === "queued" && <small>{t("排队", "Queued")}</small>}
                    {state === "preparing" && <small>{t("检查", "Check")}</small>}
                  </button>
                );
              })}
            </div>
            <div className="pt-row">
              <button type="button" onClick={() => setSelected(new Set(numbers))}>{t("本页全选", "Select this page")}</button>
              <button type="button" onClick={() => setSelected(new Set())}>{t("清空选择", "Clear selection")}</button>
            </div>
          </div>
        </section>
      )}
      <section className="pt-group" aria-label={t("缓存", "Cache")}>
        <h3 className="pt-group-title">{t("缓存", "Cache")}</h3>
        <div className="pt-fields">
          <p className="pt-hint">
            {t(`已选 ${selected.size} 集${activeCount ? ` · ${activeCount} 个任务进行中` : ""}`,
              `${selected.size} selected${activeCount ? ` · ${activeCount} task(s) active` : ""}`)}
          </p>
          <div className="pt-row">
            <button type="button" className="pt-primary" disabled={!selected.size || activeCount > 0} onClick={startBatch}>
              {t("缓存所选", "Cache selected")}
            </button>
            {activeCount > 0 && (
              <button type="button" onClick={() => cancelQueuedVideoTasks(account, title)}>{t("取消排队", "Cancel queued")}</button>
            )}
          </div>
          {task && <TaskFeedback task={task} t={t} />}
          {status && <p role="status">{status === "checking" ? t("正在检查片源…", "Checking the source…") : status === "cancelled" ? t("已取消。", "Cancelled.") : t(...(errors[error] ?? errors.network))}</p>}
        </div>
      </section>
      {serverDownload && <section className="pt-group" aria-label={t("服务器下载", "Server download")}>
        <h3 className="pt-group-title">{t("服务器下载", "Server download")}</h3>
        <ServerEpisodeDownload user={account} episode={{ source, videoId: id, episode }}
          direct={/\.(?:mp4|m4v|webm)(?:[?#]|$)/i.test(url)} />
      </section>}
    </div>
  );
}
