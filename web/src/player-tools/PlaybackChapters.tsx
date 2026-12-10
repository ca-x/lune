import { useEffect, useMemo, useState, type CSSProperties } from "react";
import { createPortal } from "react-dom";
import { SkipForward } from "lucide-react";
import type Artplayer from "artplayer";
import type { Text } from "../PlayerTools";
import { windowFor, type Segment } from "./skipping";

export function PlaybackChapters({ art, segments, t }: {
  art: Artplayer;
  segments: Segment[];
  t: Text;
}) {
  const { video } = art;
  const [duration, setDuration] = useState(video.duration);
  useEffect(() => {
    const update = () => setDuration(video.duration);
    const events = ["loadedmetadata", "durationchange", "emptied"];
    for (const type of events) video.addEventListener(type, update);
    update();
    return () => { for (const type of events) video.removeEventListener(type, update); };
  }, [video]);

  const sections = useMemo(() => segments.flatMap((segment) => {
    const range = windowFor(segment, duration);
    return range ? [{ segment, start: range[0], end: range[1] }] : [];
  }), [segments, duration]);
  useEffect(() => {
    const automaticOutro = sections.find(({ segment, end }) =>
      segment.type === "ending" && segment.autoSkip !== false && end === duration);
    if (!automaticOutro) return;
    video.dataset.autoOutroStart = String(automaticOutro.start);
    return () => { delete video.dataset.autoOutroStart; };
  }, [duration, sections, video]);
  const [manualSkip, setManualSkip] = useState<{ type: Segment["type"]; end: number }>();
  useEffect(() => {
    const manual = sections.filter(({ segment }) => segment.autoSkip === false);
    function update() {
      const active = manual.find(({ start, end }) => start <= video.currentTime && video.currentTime < end);
      const ranges = video.seekable;
      if (active) {
        for (let i = 0; i < ranges.length; i++) {
          if (ranges.start(i) <= active.end && active.end <= ranges.end(i)) {
            const { type } = active.segment;
            setManualSkip((previous) => previous?.type === type && previous.end === active.end ? previous : { type, end: active.end });
            return;
          }
        }
      }
      setManualSkip(undefined);
    }
    const events = ["timeupdate", "seeking", "seeked", "progress", "emptied"];
    for (const type of events) video.addEventListener(type, update);
    update();
    return () => { for (const type of events) video.removeEventListener(type, update); };
  }, [sections, video]);

  const progress = art.controls.progress?.querySelector(".art-control-progress-inner");
  return (
    <>
      {progress && sections.length > 0 && createPortal(
        <div className="cinema-chapter-marks" aria-hidden="true">
          {sections.map(({ segment, start, end }, index) => (
            <span key={index} className="cinema-chapter-mark" data-kind={segment.type} style={{
              "--chapter-start": `${start / duration * 100}%`,
              "--chapter-length": `${(end - start) / duration * 100}%`,
            } as CSSProperties}>
              <span>{segment.type === "opening" ? t("片头", "Intro") : t("片尾", "Outro")}</span>
            </span>
          ))}
        </div>, progress,
      )}
      {manualSkip && createPortal(
        <button type="button" className="cinema-skip-intro" onClick={() => {
          if (art.isLock) return;
          video.focus({ preventScroll: true });
          video.currentTime = manualSkip.end;
        }}>
          <SkipForward size={16} aria-hidden />
          {manualSkip.type === "opening" ? t("跳过片头", "Skip intro") : t("跳过片尾", "Skip outro")}
        </button>, art.template.$player,
      )}
    </>
  );
}
