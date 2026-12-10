import { useContext, useEffect, useId, useRef, useState, type ReactNode } from "react";
import { RotateCcw, RotateCw } from "lucide-react";
import type { PlayerToolsProps, Text } from "../PlayerTools";
import {
  jump,
  keepSpeed,
  savedSeekStep,
  seekStep,
  storeValue,
} from "./playback";
import { usePluginEnabled } from "../plugins";
import { useProbeMode } from "../smartSources";
import { setParallelSources, setStreamStrategy, useParallelSources } from "./parallel";
import { streamStrategy, type BufferStatus, type StreamStrategy } from "./streamPolicy";
import {
  audioChoices,
  qualityChoices,
  selectAudio,
  selectQuality,
  selectSubtitle,
  subtitleChoices,
  watchMediaChoices,
} from "./mediaChoices";
import { PictureFit } from "./PlayerStage";
import { IosDeviceControls } from "./IosDeviceControls";
export function PlaybackPanel({
  video,
  mirror,
  account,
  strategy,
  systemSaving,
  bufferStatus,
  t,
  open,
  general,
}: PlayerToolsProps & {
  account: string;
  strategy: StreamStrategy;
  systemSaving: boolean;
  bufferStatus?: BufferStatus;
  t: Text;
  open: boolean;
  general?: ReactNode;
}) {
  const [step, setStep] = useState(savedSeekStep);
  const parallel = useParallelSources();
  const smart = usePluginEnabled("smart-source");
  const mode = useProbeMode();
  const hints = useId();
  const mirrorToggle = useRef<HTMLInputElement>(null);
  const { fit, setFit } = useContext(PictureFit);
  const [tracks, setTracks] = useState<ReturnType<typeof audioChoices>>({
    labels: [],
    selected: -1,
  });
  const [quality, setQuality] = useState<ReturnType<typeof qualityChoices>>({
    labels: [],
    selected: -1,
  });
  const [subtitles, setSubtitles] = useState<ReturnType<typeof subtitleChoices>>({
    options: [],
    selected: "off",
  });
  useEffect(() => {
    if (video) return keepSpeed(video);
  }, [video]);
  useEffect(() => {
    if (video && open) {
      return watchMediaChoices(video, () => {
        setTracks(audioChoices(video));
        setQuality(qualityChoices(video));
        setSubtitles(subtitleChoices(video));
      });
    }
  }, [video, open]);
  if (!open || !video) return null;
  const saving = systemSaving || strategy === "saving";
  return (
    <div className="pt-body">
      {general && (
        <section className="pt-group" aria-label={t("常规", "General")}>
          <h3 className="pt-group-title">{t("常规", "General")}</h3>
          {general}
        </section>
      )}
      <section className="pt-group" aria-labelledby={`${hints}-seek`}>
        <h3 id={`${hints}-seek`} className="pt-group-title">{t("快进与后退", "Seek")}</h3>
        <div className="pt-fields">
          <div className="pt-row" role="group" aria-label={t("快进与后退", "Seek")}>
            <button type="button" className="pt-jump" onClick={() => jump(video, -step)}>
              <RotateCcw size={16} aria-hidden="true" />
              {t(`后退 ${step} 秒`, `Back ${step} s`)}
            </button>
            <button type="button" className="pt-jump" onClick={() => jump(video, step)}>
              <RotateCw size={16} aria-hidden="true" />
              {t(`前进 ${step} 秒`, `Forward ${step} s`)}
            </button>
          </div>
          <label className="pt-slider">
            <span>{t("步长", "Step")} <output>{t(`${step} 秒`, `${step} s`)}</output></span>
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
        </div>
      </section>
      <section className="pt-group" aria-labelledby={`${hints}-picture`}>
        <h3 id={`${hints}-picture`} className="pt-group-title">{t("画面与声音", "Picture and sound")}</h3>
        <div className="pt-fields">
          <label>
            {t("画面适配", "Picture fit")}
            <select value={fit} onChange={(e) => setFit(e.target.value as typeof fit)}>
              <option value="contain">{t("完整显示", "Fit entire picture")}</option>
              <option value="cover">{t("裁切铺满", "Crop to fill")}</option>
              <option value="fill">{t("拉伸铺满", "Stretch to fill")}</option>
            </select>
          </label>
          {quality.labels.length > 1 && (
            <label htmlFor={`${hints}-quality`}>
              {t("画质", "Video quality")}
              <select
                id={`${hints}-quality`}
                value={quality.selected}
                onChange={(e) => {
                  selectQuality(video, Number(e.target.value));
                  setQuality(qualityChoices(video));
                }}
              >
                <option value="-1">{t("自动", "Automatic")}</option>
                {quality.labels.map((label, i) => (
                  <option key={i} value={i}>
                    {label || t(`画质 ${i + 1}`, `Quality ${i + 1}`)}
                  </option>
                ))}
              </select>
            </label>
          )}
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
                  <option value="-1" disabled>{t("自动", "Automatic")}</option>
                )}
                {tracks.labels.map((label, i) => (
                  <option key={i} value={i}>
                    {label || t(`音轨 ${i + 1}`, `Track ${i + 1}`)}
                  </option>
                ))}
              </select>
            </label>
          )}
          {subtitles.options.length > 0 && (
            <label htmlFor={`${hints}-subtitles`}>
              {t("字幕", "Subtitles")}
              <select
                id={`${hints}-subtitles`}
                value={subtitles.selected}
                onChange={(e) => {
                  selectSubtitle(video, e.target.value);
                  setSubtitles(subtitleChoices(video));
                }}
              >
                <option value="off">{t("关闭", "Off")}</option>
                {subtitles.options.map(({ label, value }, i) => (
                  <option key={value} value={value}>
                    {label || t(`字幕 ${i + 1}`, `Track ${i + 1}`)}
                  </option>
                ))}
              </select>
            </label>
          )}
          <IosDeviceControls t={t} />
        </div>
      </section>
      <section className="pt-group" aria-labelledby={`${hints}-network`}>
        <h3 id={`${hints}-network`} className="pt-group-title">{t("网络与缓冲", "Network and buffering")}</h3>
        <div className="pt-fields">
          <label>
            {t("播放策略", "Streaming strategy")}
            <select value={strategy} aria-describedby={`${hints}-strategy`}
              onChange={(e) => setStreamStrategy(account, streamStrategy(e.target.value))}>
              <option value="auto">{t("自动", "Automatic")}</option>
              <option value="saving">{t("省流", "Data saver")}</option>
              <option value="steady">{t("稳播", "Smooth playback")}</option>
            </select>
          </label>
          <p id={`${hints}-strategy`} className="pt-hint">
            {systemSaving ? t("当前网络优先省流。", "Data saver takes priority on this connection.") :
              strategy === "saving" ? t("减少预读，暂停主动测速和并行镜像。", "Read less ahead and skip active probes and parallel mirrors.") :
              strategy === "steady" ? t("多缓冲一些内容，适合倍速或网络波动时播放。", "Buffer further ahead for faster playback or an uneven connection.") :
              t("按当前带宽、码率和倍速调整缓冲。", "Adjust buffering to bandwidth, bitrate and playback speed.")}
          </p>
          <p className="pt-hint">
            {bufferStatus
              ? t(`目标约 ${bufferStatus.playoutSeconds} 秒，暂停时继续预读。`, `Target about ${bufferStatus.playoutSeconds} s. Paused playback keeps reading ahead.`)
              : t("由浏览器管理，暂停时继续预读。", "Managed by the browser. Paused playback keeps reading ahead.")}
          </p>
          {smart === true && mode === "desktop" && !saving && (
            <label className="pt-switch">
              <span className="pt-switch-text">
                <span id={`${hints}-parallel-label`}>{t("并行选源", "Prepare sources in parallel")}</span>
                <small id={`${hints}-parallel`}>
                  {t(
                    "前一片源较慢时提前检测后续候选，可能多用流量。",
                    "Check other candidates when a source is slow. This can use more data.",
                  )}
                </small>
              </span>
              <input
                type="checkbox"
                checked={parallel}
                aria-describedby={`${hints}-parallel`}
                aria-labelledby={`${hints}-parallel-label`}
                onChange={(e) => setParallelSources(e.target.checked)}
              />
            </label>
          )}
          {mirror?.playbackAvailable && (
            <div className="pt-stack">
              <label className="pt-switch">
                <span className="pt-switch-text">
                  <span id={`${hints}-mirror-label`}>{t("已验证分段镜像", "Verified segment mirrors")}</span>
                  <small id={`${hints}-mirror`}>
                    {t("从本站配置的线路读取同一版本的分段，每段经 SHA-256 校验。",
                      "Read segments of this version from configured mirrors. Each mirrored segment is checked with SHA-256.")}
                  </small>
                </span>
                <input
                  ref={mirrorToggle}
                  type="checkbox"
                  checked={mirror.enabled}
                  aria-describedby={`${hints}-mirror`}
                  aria-labelledby={`${hints}-mirror-label`}
                  onChange={(e) => mirror.setEnabled(e.target.checked)}
                />
              </label>
              {mirror.reset && (
                <button type="button" className="pt-link" onClick={() => {
                  mirror.reset?.();
                  mirrorToggle.current?.focus();
                }}>
                  {t("恢复此设备的默认设置", "Restore device default")}
                </button>
              )}
            </div>
          )}
        </div>
      </section>
      <details className="pt-presets">
        <summary>{t("键盘快捷键", "Keyboard shortcuts")}</summary>
        <dl className="pt-keys">
          <div><dt><kbd>Space</kbd> / <kbd>K</kbd></dt><dd>{t("播放 / 暂停", "Play / pause")}</dd></div>
          <div><dt><kbd>←</kbd> <kbd>→</kbd></dt><dd>{t("按步长后退 / 前进", "Seek back / forward by step")}</dd></div>
          <div><dt><kbd>Shift</kbd> + <kbd>←</kbd> <kbd>→</kbd></dt><dd>{t("跳转 5 倍步长", "Seek five steps")}</dd></div>
          <div><dt><kbd>J</kbd> <kbd>L</kbd></dt><dd>{t("后退 / 前进 10 秒", "Back / forward 10 s")}</dd></div>
          <div><dt><kbd>Home</kbd> / <kbd>End</kbd></dt><dd>{t("开头 / 结尾", "Start / end")}</dd></div>
          <div><dt><kbd>,</kbd> <kbd>.</kbd></dt><dd>{t("暂停时逐帧后退 / 前进", "Step back / forward a frame while paused")}</dd></div>
          <div><dt><kbd>↑</kbd> <kbd>↓</kbd></dt><dd>{t("音量", "Volume")}</dd></div>
          <div><dt><kbd>M</kbd></dt><dd>{t("静音", "Mute")}</dd></div>
          <div><dt><kbd>F</kbd></dt><dd>{t("全屏", "Fullscreen")}</dd></div>
          <div><dt><kbd>Alt</kbd> + <kbd>←</kbd> <kbd>→</kbd></dt><dd>{t("上一集 / 下一集", "Previous / next episode")}</dd></div>
        </dl>
      </details>
    </div>
  );
}
