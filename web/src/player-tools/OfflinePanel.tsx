import { useEffect, useRef, useState } from "react";
import {
  canStreamToDisk,
  destination,
  exportEpisode,
  prepare,
  type Plan,
  type Progress,
} from "./offline";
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
  disk: [
    "未能写入文件，请检查存储空间和写入权限。",
    "Could not write the file. Check disk space and write permission.",
  ],
};
const mib = (bytes: number) => `${(bytes / 1048576).toFixed(1)} MiB`;
export function OfflinePanel({
  title,
  episode,
  url,
  t,
  open,
}: PlayerToolsProps & { t: Text; open: boolean }) {
  const [plan, setPlan] = useState<Plan>(),
    [status, setStatus] = useState(""),
    [error, setError] = useState("");
  const [progress, setProgress] = useState<Progress>();
  const request = useRef<AbortController | null>(null);
  useEffect(
    () => () => {
      request.current?.abort();
      request.current = null;
    },
    [],
  );
  const busy = ["checking", "saving", "finishing"].includes(status);
  const filename = `${
    title
      .replace(/[<>:"/\\|?*\x00-\x1f]/g, "_")
      .slice(0, 96)
      .replace(/[. ]+$/, "") || t("视频", "Video")
  } - ${episode}.${plan?.ext || "mp4"}`;
  async function start(save: boolean) {
    if (request.current) return;
    const controller = new AbortController(),
      signal = controller.signal;
    request.current = controller;
    setProgress(undefined);
    setError("");
    setStatus(save ? "saving" : "checking");
    let output: Awaited<ReturnType<typeof destination>> | undefined;
    try {
      if (save && plan) {
        output = await destination(filename);
        signal.throwIfAborted();
        await exportEpisode(plan, output.disk, signal, (p) => {
          if (!signal.aborted) setProgress(p);
        });
        setStatus("finishing");
        await output.commit();
        output = undefined;
        if (!signal.aborted) setStatus("done");
      } else {
        const result = await prepare(url, signal);
        if (!signal.aborted) {
          setPlan(result);
          setStatus("ready");
        }
      }
    } catch (e) {
      if (output) await output.discard().catch(() => {});
      if (request.current !== controller) return;
      const cancelled =
        signal.aborted ||
        (e instanceof DOMException && e.name === "AbortError");
      setStatus(cancelled ? "cancelled" : "failed");
      if (!cancelled)
        setError(
          e instanceof Error && Object.hasOwn(errors, e.message)
            ? e.message
            : save
              ? "disk"
              : "network",
        );
    } finally {
      if (request.current === controller) request.current = null;
    }
  }
  if (!open) return null;
  const native =
    !!plan && !plan.playlist && new URL(plan.url).origin === location.origin;
  const supportsDisk = canStreamToDisk();
  return (
    <div className="pt-body">
      <p>
        {plan?.playlist
          ? t(
              "解压 ZIP 后，用 VLC 等播放器打开 index.m3u8 即可离线观看。",
              "Extract the ZIP and open index.m3u8 in a player such as VLC to watch offline.",
            )
          : plan
            ? t(
                `将保存为 ${plan.ext.toUpperCase()} 视频文件。`,
                `Saves a ${plan.ext.toUpperCase()} media file.`,
              )
            : t(
                "先检查本集的文件格式。保存期间请保持此页面打开。",
                "Check the episode format first. Keep this page open while saving.",
              )}
      </p>
      {plan && (
        <span className="pt-hint">
          {filename}
          {plan.size ? ` · ${mib(plan.size)}` : ""}
        </span>
      )}
      <div className="pt-row">
        {busy ? (
          status !== "finishing" && (
            <button onClick={() => request.current?.abort()}>
              {t("取消", "Cancel")}
            </button>
          )
        ) : !plan ? (
          <button
            className="pt-primary"
            disabled={!url}
            onClick={() => void start(false)}
          >
            {t("准备离线文件", "Prepare download")}
          </button>
        ) : supportsDisk ? (
          <button className="pt-primary" onClick={() => void start(true)}>
            {t("保存到设备", "Save to device")}
          </button>
        ) : native ? (
          <a download={filename} href={plan.url}>
            {t("使用浏览器下载", "Download with browser")}
          </a>
        ) : (
          <p>
            {t(
              "请使用支持文件写入的浏览器，通过安全连接或本机地址打开本页。",
              "Open this page over HTTPS or localhost in a browser that supports saving files.",
            )}
          </p>
        )}
      </div>
      {status === "saving" && progress && (
        <div className="pt-transfer">
          <progress
            aria-label={t("下载进度", "Download progress")}
            max={plan?.playlist ? progress.parts : plan?.size || 1}
            value={
              plan?.playlist
                ? progress.part
                : plan?.size
                  ? progress.bytes
                  : undefined
            }
          />
          <span>
            {mib(progress.bytes)}
            {plan?.playlist && ` · ${progress.part}/${progress.parts}`}
          </span>
        </div>
      )}
      <div role="status">
        {status === "checking"
          ? t("正在检查片源…", "Checking the source…")
          : status === "saving"
            ? progress?.retry
              ? t("连接中断，正在重试…", "Connection interrupted. Retrying…")
              : t("正在保存…", "Saving…")
            : status === "finishing"
              ? t("正在完成写入…", "Finishing the file…")
              : status === "done"
                ? t("离线文件已导出。", "Offline file exported.")
                : status === "cancelled"
                  ? t("已取消。", "Cancelled.")
                  : error
                    ? t(...errors[error])
                    : null}
      </div>
    </div>
  );
}
