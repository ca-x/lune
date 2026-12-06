import { useEffect, useId, useRef, useState } from "react";
import { Link } from "react-router-dom";
import { availableFormats, canStreamToDisk, prepare, saveEpisode, type ExportFormat, type Plan } from "./offline";
import { savedValue, storeValue } from "./playback";
import { canSaveFolder, localVideoKey, saveToFolder } from "./localVideo";
import { ServerEpisodeDownload } from "./serverVideoDownloads";
import { cancelVideoTask, startVideoTask, useVideoTasks, type VideoTask } from "./videoDownloadTasks";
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
        {task.status === "saving" ? progress?.retry ? t("连接中断，正在重试…", "Connection interrupted. Retrying…") : t("正在保存…", "Saving…")
          : task.status === "finishing" ? t("正在完成写入…", "Finishing the file…")
          : task.status === "done" ? t("文件已保存。", "File saved.")
          : task.status === "cancelled" ? t("已取消。", "Cancelled.")
          : t(...(errors[task.error || ""] ?? errors.disk))}
      </p>
    </>
  );
}

export function OfflinePanel({ account, source, id, title, episode, url, mirror, t, open, serverDownload }:
  PlayerToolsProps & { account: string; t: Text; open: boolean; serverDownload: boolean }) {
  const key = JSON.stringify([source, id, episode]);
  const task = useVideoTasks(account).find((item) => item.id === key);
  const [plans, setPlans] = useState<{ ordinary: Plan; mirrored?: Plan }>();
  const [preferMirror, setPreferMirror] = useState<boolean>();
  const mirrorHint = useId();
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const formatKey = `lune.videoDownloadFormat:${JSON.stringify(account)}`;
  const [preferred, setPreferred] = useState(() => savedValue(formatKey));
  const request = useRef<AbortController | null>(null);
  useEffect(() => () => request.current?.abort(), []);
  const mirrorInput = (canStreamToDisk() || canSaveFolder()) ? mirror?.url : undefined;
  const useMirror = !!plans?.mirrored && (preferMirror ?? mirror?.enabled ?? false);
  const plan = useMirror ? plans?.mirrored : plans?.ordinary;
  const formats = plan ? availableFormats(plan) : [];
  const format = formats.find((value) => value === preferred) ?? formats[0] ?? "original";
  const filename = `${title.replace(/[<>:"/\\|?*\x00-\x1f]/g, "_").slice(0, 96).replace(/[. ]+$/, "") || t("视频", "Video")} - ${episode}.${format === "original" ? plan?.ext || "mp4" : format}`;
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
  if (!open) return null;
  const native = !!plan && !plan.playlist && new URL(plan.url).origin === location.origin;
  const busy = task?.status === "saving" || task?.status === "finishing";
  return (
    <div className="pt-body">
      <Link className="pt-link" to="/downloads#video-downloads">{t("下载任务", "Download tasks")}</Link>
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
          <small id={mirrorHint}>{t("保存当前版本。服务器校验每段 SHA-256，并按条件使用多条线路。",
            "Save this version. The server checks each segment’s SHA-256 and uses multiple routes when available.")}</small>
        </label>
      ) : mirrorInput && plans?.ordinary.playlist ? (
        <p>{t("当前清单无法使用已验证分段镜像，可从原线路保存。", "Verified mirrors are unavailable for this playlist. You can save from the original source.")}</p>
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
      {format === "zip" && <p className="pt-hint">{t("解压 ZIP 后，用 VLC 等播放器打开 index.m3u8。", "Extract the ZIP and open index.m3u8 in a player such as VLC.")}</p>}
      </div>
      </section>
      <section className="pt-group" aria-label={t("保存", "Save")}>
      <h3 className="pt-group-title">{t("保存", "Save")}</h3>
      <div className="pt-fields">
      {plan && <span className="pt-hint">{filename}{plan.size ? ` · ${mib(plan.size)}` : ""}</span>}
      <div className="pt-row">
        {status === "checking" ? (
          <button type="button" onClick={() => request.current?.abort()}>{t("取消", "Cancel")}</button>
        ) : busy && task ? (
          task.status === "saving" && <button type="button" onClick={() => cancelVideoTask(task)}>{t("取消下载", "Cancel download")}</button>
        ) : !plan ? (
          <button type="button" className="pt-primary" disabled={!url} onClick={() => void check()}>{t("检查可用格式", "Check available formats")}</button>
        ) : canStreamToDisk() ? (
          <button type="button" className="pt-primary" onClick={() => void startVideoTask(account, key, filename, plan.size, (signal, update, finishing) => saveEpisode(plan, format, filename, signal, update, finishing))}>{t("保存到设备", "Save to device")}</button>
        ) : native ? (
          <a download={filename} href={plan.url}>{t("使用浏览器下载", "Download with browser")}</a>
        ) : (
          <p>{t("请使用支持文件写入的浏览器，通过 HTTPS 或本机地址打开本页。", "Open this page over HTTPS or localhost in a browser that supports saving files.")}</p>
        )}
      </div>
      {plan && !busy && status !== "checking" && canSaveFolder() && (
        <button type="button" onClick={() => void startVideoTask(account, key, filename, plan.size,
          (signal, update, finishing) => saveToFolder(localVideoKey(account, source, id, episode), plan, filename, signal, update, finishing))}>
          {t("保存到本地文件夹", "Save to a local folder")}
        </button>
      )}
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
