import { useCallback, useContext, useEffect, useId, useRef, useState } from "react";
import { useLocation, useSearchParams } from "react-router-dom";
import { RotateCcw, RotateCw } from "lucide-react";
import { client, query, type Film } from "../api";
import type { PlayerToolsProps, Text } from "../PlayerTools";
import {
  adjacentEpisode,
  jump,
  keepSpeed,
  playerKeys,
  savedSeekStep,
  seekStep,
  storeValue,
} from "./playback";
import { usePluginEnabled } from "../plugins";
import { useProbeMode } from "../smartSources";
import { setParallelSources, setStreamStrategy, useParallelSources } from "./parallel";
import { streamStrategy, type BufferStatus, type StreamStrategy } from "./streamPolicy";
import { audioChoices, selectAudio, watchAudio } from "./audio";
import { PictureFit } from "./PlayerStage";
export function PlaybackPanel({
  video,
  mirror,
  account,
  strategy,
  systemSaving,
  bufferStatus,
  id,
  source,
  episode,
  t,
  open,
  togglePlayback,
}: PlayerToolsProps & {
  account: string;
  strategy: StreamStrategy;
  systemSaving: boolean;
  bufferStatus?: BufferStatus;
  t: Text;
  open: boolean;
  togglePlayback: (video: HTMLVideoElement) => void;
}) {
  const [step, setStep] = useState(savedSeekStep);
  const parallel = useParallelSources();
  const smart = usePluginEnabled("smart-source");
  const mode = useProbeMode();
  const hints = useId();
  const mirrorToggle = useRef<HTMLInputElement>(null);
  const { fit, setFit } = useContext(PictureFit);
  const [tracks, setTracks] = useState<{ labels: string[]; selected: number }>({
    labels: [],
    selected: -1,
  });
  const loc = useLocation();
  const [params, setParams] = useSearchParams();
  const adjacent = useCallback(
    (delta: number) => {
      const episodes = client.getQueryData<Film>([
        query("/api/detail", { source, id }),
      ])?.episodes;
      const updated = adjacentEpisode(
        params,
        episode,
        delta,
        episodes?.length ?? 0,
      );
      if (!updated) return false;
      setParams(updated, {
        replace: true,
        preventScrollReset: true,
        state: loc.state,
      });
      return true;
    },
    [episode, source, id, params, setParams, loc.state],
  );
  useEffect(() => {
    if (video) return playerKeys(video, step, adjacent, togglePlayback);
  }, [video, step, adjacent, togglePlayback]);
  useEffect(() => {
    if (video) return keepSpeed(video);
  }, [video]);
  useEffect(() => {
    if (video && open)
      return watchAudio(video, () => setTracks(audioChoices(video)));
  }, [video, open]);
  if (!open || !video) return null;
  const saving = systemSaving || strategy === "saving";
  return (
    <div className="pt-body">
      <div className="pt-stream-strategy">
        <label>
          {t("播放策略", "Streaming strategy")}
          <select value={strategy} aria-describedby={`${hints}-strategy`}
            onChange={(e) => setStreamStrategy(account, streamStrategy(e.target.value))}>
            <option value="auto">{t("自动", "Automatic")}</option>
            <option value="saving">{t("省流", "Data saver")}</option>
            <option value="steady">{t("稳播", "Smooth playback")}</option>
          </select>
        </label>
        <p id={`${hints}-strategy`}>
          {systemSaving ? t("当前网络优先省流。", "Data saver takes priority on this connection.") :
            strategy === "saving" ? t("减少预读，暂停主动测速和并行镜像。", "Read less ahead and skip active probes and parallel mirrors.") :
            strategy === "steady" ? t("多缓冲一些内容，适合倍速或网络波动时播放。", "Buffer further ahead for faster playback or an uneven connection.") :
            t("按当前带宽、码率和倍速调整缓冲。", "Adjust buffering to bandwidth, bitrate and playback speed.")}
        </p>
        <p>
          {bufferStatus
            ? t(`缓冲目标约 ${bufferStatus.playoutSeconds} 秒播放时间`, `Buffer target about ${bufferStatus.playoutSeconds} seconds of playback`)
            : t("缓冲由浏览器管理", "Buffering managed by the browser")}
        </p>
      </div>
      <div className="pt-row">
        <button
          type="button"
          className="pt-jump"
          onClick={() => jump(video, -step)}
        >
          <RotateCcw size={16} aria-hidden="true" />
          {t(`后退 ${step} 秒`, `Back ${step} s`)}
        </button>
        <button
          type="button"
          className="pt-jump"
          onClick={() => jump(video, step)}
        >
          <RotateCw size={16} aria-hidden="true" />
          {t(`前进 ${step} 秒`, `Forward ${step} s`)}
        </button>
      </div>
      <label>
        {t(`快进与后退步长（${step} 秒）`, `Seek step (${step} seconds)`)}
        <input
          type="range"
          min="3"
          max="60"
          step="1"
          value={step}
          aria-valuetext={t(`${step} 秒`, `${step} seconds`)}
          onChange={(e) => {
            const value = seekStep(e.target.value);
            setStep(value);
            storeValue("lune.seekStep", String(value));
          }}
        />
      </label>
      <label>
        {t("画面适配", "Picture fit")}
        <select
          value={fit}
          onChange={(e) => setFit(e.target.value as typeof fit)}
        >
          <option value="contain">{t("完整显示", "Fit entire picture")}</option>
          <option value="cover">{t("裁切铺满", "Crop to fill")}</option>
          <option value="fill">{t("拉伸铺满", "Stretch to fill")}</option>
        </select>
      </label>
      {tracks.labels.length > 1 && (
        <label>
          {t("音轨", "Audio track")}
          <select
            value={tracks.selected}
            onChange={(e) => {
              selectAudio(video, Number(e.target.value));
              setTracks(audioChoices(video));
            }}
          >
            {tracks.selected < 0 && (
              <option value="-1" disabled>
                {t("自动", "Automatic")}
              </option>
            )}
            {tracks.labels.map((label, i) => (
              <option key={i} value={i}>
                {label || t(`音轨 ${i + 1}`, `Track ${i + 1}`)}
              </option>
            ))}
          </select>
        </label>
      )}
      {smart === true && mode === "desktop" && !saving && (
        <label className="pt-option">
          <span>
            <input
              type="checkbox"
              checked={parallel}
              aria-describedby={`${hints}-parallel`}
              aria-labelledby={`${hints}-parallel-label`}
              onChange={(e) => setParallelSources(e.target.checked)}
            />{" "}
            <span id={`${hints}-parallel-label`}>{t("并行选源", "Prepare sources in parallel")}</span>
          </span>
          <small id={`${hints}-parallel`}>
            {t(
              "前一片源较慢时，提前检测后续候选，可能多用流量。关闭后参考近期实播和站点权重。",
              "Check other candidates when a source is slow. This can use more data. With this off, use recent playback and site priorities.",
            )}
          </small>
        </label>
      )}
      {mirror?.playbackAvailable && (
        <div>
          <label className="pt-option">
            <span>
              <input
                ref={mirrorToggle}
                type="checkbox"
                checked={mirror.enabled}
                aria-describedby={`${hints}-mirror`}
                aria-labelledby={`${hints}-mirror-label`}
                onChange={(e) => mirror.setEnabled(e.target.checked)}
              />
              <span id={`${hints}-mirror-label`}>{t("已验证分段镜像", "Verified segment mirrors")}</span>
            </span>
            <small id={`${hints}-mirror`}>
              {t("从本站配置的线路读取同一版本的分段，每段经 SHA-256 校验。",
                "Read segments of this version from configured mirrors. Each mirrored segment is checked with SHA-256.")}
            </small>
          </label>
          {mirror.reset && (
            <button type="button" onClick={() => {
              mirror.reset?.();
              mirrorToggle.current?.focus();
            }}>
              {t("恢复此设备的默认设置", "Restore device default")}
            </button>
          )}
        </div>
      )}
      <details className="pt-presets">
        <summary>{t("键盘快捷键", "Keyboard shortcuts")}</summary>
        <p>
          {t(
            "在视频或页面空白处，按空格播放或暂停，← / → 快退或快进，↑ / ↓ 调节音量，F 切换全屏。聚焦视频后，还可按 M 静音、Alt + ← / → 切换集数。",
            "On the video or page background, use Space to play or pause, ← / → to seek, ↑ / ↓ for volume and F for fullscreen. With the video focused, M toggles mute and Alt + ← / → changes episode.",
          )}
        </p>
      </details>
    </div>
  );
}
