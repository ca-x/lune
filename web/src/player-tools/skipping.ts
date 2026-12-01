export type Segment = {
  type: "opening" | "ending";
  start: number;
  end: number;
  mode?: "absolute" | "remaining";
  remainingTime?: number;
  autoSkip?: boolean;
};
export type Preset = { title: string; segments: Segment[] };

function isSegment(value: unknown): value is Segment {
  if (!value || typeof value !== "object") return false;
  const s = value as Partial<Segment>;
  return (
    (s.type === "opening" || s.type === "ending") &&
    typeof s.start === "number" &&
    Number.isFinite(s.start) &&
    s.start >= 0 &&
    typeof s.end === "number" &&
    Number.isFinite(s.end) &&
    s.end > s.start &&
    (s.autoSkip === undefined || typeof s.autoSkip === "boolean") &&
    (s.mode === undefined || s.mode === "absolute" || s.mode === "remaining") &&
    (s.remainingTime === undefined
      ? s.mode !== "remaining"
      : Number.isFinite(s.remainingTime) && s.remainingTime >= 0)
  );
}

export function normalizePreset(value: unknown): Preset | null {
  if (
    !value ||
    typeof value !== "object" ||
    !("segments" in value) ||
    !Array.isArray(value.segments)
  )
    return null;
  const segments = value.segments.filter(isSegment);
  // An explicitly empty override turns skipping off for just this episode.
  if (value.segments.length && !segments.length) return null;
  return {
    title:
      "title" in value && typeof value.title === "string" ? value.title : "",
    segments,
  };
}

export function windowFor(
  segment: Segment,
  duration: number,
): [number, number] | null {
  if (!Number.isFinite(duration) || duration <= 0) return null;
  const remaining =
    segment.type === "ending" &&
    segment.mode === "remaining" &&
    Number.isFinite(segment.remainingTime);
  const start = remaining ? duration - segment.remainingTime! : segment.start;
  const end = remaining
    ? Math.min(duration, start + segment.end - segment.start)
    : Math.min(segment.end, duration);
  return Number.isFinite(start) &&
    start >= 0 &&
    start < end &&
    end <= duration &&
    !(start === 0 && end === duration)
    ? [start, end]
    : null;
}
export function makeSegments(
  intro: number,
  outro: number,
  duration: number,
): Segment[] {
  if (
    ![intro, outro].every((n) => Number.isFinite(n) && n >= 0 && n <= 86400) ||
    (duration > 0 && intro + outro >= duration)
  )
    throw new Error("interval");
  const segments: Segment[] = [];
  if (intro) segments.push({ type: "opening", start: 0, end: intro });
  if (outro) {
    const end = Number.isFinite(duration) && duration > 0 ? duration : outro;
    segments.push({
      type: "ending",
      start: end - outro,
      end,
      mode: "remaining",
      remainingTime: outro,
    });
  }
  return segments;
}
export function autoSkip(video: HTMLVideoElement, segments: Segment[]) {
  const seen = new Set<number>();
  let duration = -1;
  let ranges: [number, number][] = [];
  function advance() {
    if (
      video.paused ||
      video.ended ||
      video.seeking ||
      !Number.isFinite(video.duration)
    )
      return;
    if (duration !== video.duration) {
      duration = video.duration;
      ranges = segments
        .filter((s) => s.autoSkip !== false)
        .map((s) => windowFor(s, duration))
        .filter((r): r is [number, number] => r !== null)
        .sort((a, b) => a[0] - b[0]);
      // A short special can be shorter than the series intro and outro combined.
      let covered = 0;
      for (const [start, end] of ranges) {
        if (start > covered) break;
        covered = Math.max(covered, end);
      }
      if (covered >= duration) ranges = [];
      seen.clear();
    }
    for (const [i, range] of ranges.entries()) {
      if (seen.has(i)) continue;
      if (video.currentTime >= range[0] && video.currentTime < range[1]) {
        // Some progressive sources report a duration before their target is seekable.
        for (let j = 0; j < video.seekable.length; j++) {
          if (
            video.seekable.start(j) <= range[1] &&
            range[1] <= video.seekable.end(j)
          ) {
            seen.add(i);
            video.currentTime = range[1];
            return;
          }
        }
      }
    }
  }
  const restart = () => seen.clear();
  const events = ["playing", "timeupdate", "seeked"];
  events.forEach((name) => video.addEventListener(name, advance));
  video.addEventListener("ended", restart);
  advance();
  return () => {
    events.forEach((name) => video.removeEventListener(name, advance));
    video.removeEventListener("ended", restart);
  };
}
