import { useEffect, useState } from "react";
import { SkipForward } from "lucide-react";
import { useText } from "../preferences";

const leadSeconds = 8;

export function NextEpisodePrompt({ video, next, play, stay }: {
  video: HTMLVideoElement | null;
  next: number;
  play: () => void;
  stay: () => void;
}) {
  const t = useText();
  const [seconds, setSeconds] = useState(0);

  useEffect(() => {
    if (!video) return;
    function update() {
      if (!video) return;
      const { duration, currentTime, paused, ended, seeking, readyState } = video;
      const outroStart = Number(video.dataset.autoOutroStart);
      const cutoff = outroStart >= leadSeconds && outroStart < duration ? outroStart : duration;
      const remaining = Math.ceil(cutoff - currentTime);
      setSeconds(!paused && !ended && !seeking && readyState >= HTMLMediaElement.HAVE_CURRENT_DATA &&
        Number.isFinite(duration) && duration >= 30 && remaining > 0 && remaining <= leadSeconds
        ? remaining : 0);
    }
    const events = ["timeupdate", "playing", "pause", "seeking", "seeked", "ended", "emptied"];
    events.forEach((event) => video.addEventListener(event, update));
    update();
    return () => events.forEach((event) => video.removeEventListener(event, update));
  }, [video]);

  if (!video || !seconds) return null;
  return (
    <aside className="cinema-next-up" aria-label={t("下一集即将播放", "Up next")}>
      <p>{t(`第 ${next} 集 · ${seconds} 秒后播放`, `Episode ${next} in ${seconds} s`)}</p>
      <div>
        <button type="button" className="cinema-next-stay" onClick={() => {
          video.focus({ preventScroll: true });
          stay();
        }}>{t("留在本集", "Stay here")}</button>
        <button type="button" className="cinema-next-play" onClick={play}>
          <SkipForward size={16} aria-hidden />
          {t("立即播放", "Play now")}
        </button>
      </div>
    </aside>
  );
}
