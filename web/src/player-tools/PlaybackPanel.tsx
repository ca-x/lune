import { useCallback, useEffect, useState } from "react";
import { useLocation, useSearchParams } from "react-router-dom";
import { RotateCcw, RotateCw } from "lucide-react";
import { client, query, type Film } from "../api";
import type { PlayerToolsProps, Text } from "../PlayerTools";
import {
  adjacentEpisode,
  jump,
  keepSpeed,
  playerKeys,
  savedValue,
  seekStep,
  storeValue,
} from "./playback";
import { audioChoices, selectAudio, watchAudio } from "./audio";

function initialFit() {
  const choice = savedValue("lune.videoFit") ?? savedValue("video_object_fit");
  return choice === "cover" || choice === "fill" ? choice : "contain";
}
export function PlaybackPanel({
  video,
  id,
  source,
  episode,
  t,
  open,
}: PlayerToolsProps & { t: Text; open: boolean }) {
  const [step, setStep] = useState(() =>
    seekStep(savedValue("lune.seekStep") ?? savedValue("seek_time")),
  );
  const [fit, setFit] = useState(initialFit);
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
    if (video) return playerKeys(video, step, adjacent);
  }, [video, step, adjacent]);
  useEffect(() => {
    if (video) return keepSpeed(video);
  }, [video]);
  useEffect(() => {
    if (!video) return;
    const original = video.style.objectFit;
    video.style.objectFit = fit;
    return () => {
      video.style.objectFit = original;
    };
  }, [fit, video]);
  useEffect(() => {
    if (video && open)
      return watchAudio(video, () => setTracks(audioChoices(video)));
  }, [video, open]);
  if (!open || !video) return null;
  return (
    <div className="pt-body">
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
          onChange={(e) => {
            const value = e.target.value as typeof fit;
            setFit(value);
            storeValue("lune.videoFit", value);
          }}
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
