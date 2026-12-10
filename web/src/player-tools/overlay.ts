export type Comment = {
  time: number;
  text: string;
  color: string;
  mode: number;
};
const lifetime = 5;
/** Each lane stays reserved for the lifetime of its comment. Seeking uses the media clock. */
export function lanes(items: Comment[], count: number) {
  const rows: Comment[][] = Array.from({ length: count }, () => []);
  for (const item of items) {
    const last = (row: Comment[]) => row.at(-1)?.time ?? -Infinity;
    for (let lane = 0; lane < count; lane++) {
      const row = rows[item.mode === 2 ? count - 1 - lane : lane];
      if (last(row) + lifetime <= item.time) {
        row.push(item);
        break;
      }
    }
  }
  return rows;
}
function current(row: Comment[], time: number) {
  let lo = 0,
    hi = row.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (row[mid].time <= time) lo = mid + 1;
    else hi = mid;
  }
  const item = row[lo - 1];
  return item && time < item.time + lifetime ? item : null;
}
export function overlay(
  video: HTMLVideoElement,
  items: Comment[],
  trackName: string,
) {
  const parent = video.parentElement;
  if (!parent || !items.length) return;
  const canvas = document.createElement("canvas"),
    ctx = canvas.getContext("2d");
  if (!ctx) return;
  const oldPosition = parent.style.position,
    positioned = getComputedStyle(parent).position === "static";
  if (positioned) parent.style.position = "relative";
  canvas.className = "pt-overlay";
  canvas.setAttribute("aria-hidden", "true");
  parent.append(canvas);
  const reduced = window.matchMedia("(prefers-reduced-motion: reduce)");
  let width = 0,
    height = 0,
    frame = 0,
    running = !video.paused,
    rows: Comment[][] = [];
  let native = false;
  const subtitles = document.createElement("track");
  subtitles.kind = "captions";
  subtitles.label = trackName;
  subtitles.setAttribute("data-lune-danmu", "");
  function fullscreen() {
    native =
      document.fullscreenElement === video ||
      !!(video as HTMLVideoElement & { webkitDisplayingFullscreen?: boolean })
        .webkitDisplayingFullscreen;
    if (native && typeof VTTCue !== "undefined") {
      if (!subtitles.parentElement) {
        video.append(subtitles);
        subtitles.track.mode = "hidden";
        rows.forEach((row, lane) =>
          row.forEach((c) => {
            const cue = new VTTCue(
              c.time,
              c.time + lifetime,
              c.text.replaceAll("&", "&amp;").replaceAll("<", "&lt;"),
            );
            cue.line = lane;
            subtitles.track.addCue(cue);
          }),
        );
      }
      subtitles.track.mode = "showing";
    } else if (subtitles.parentElement) subtitles.track.mode = "disabled";
    draw();
  }
  function draw() {
    cancelAnimationFrame(frame);
    if (!ctx || native || document.hidden) return;
    ctx.clearRect(0, 0, width, height);
    const font = width < 480 ? 16 : 20;
    ctx.font = `600 ${font}px system-ui, sans-serif`;
    ctx.lineWidth = 3;
    ctx.strokeStyle = "rgba(0,0,0,.85)";
    ctx.lineJoin = "round";
    const time = video.currentTime;
    rows.forEach((row, i) => {
      const item = current(row, time);
      if (!item) return;
      const size = Math.min(ctx.measureText(item.text).width, width * 0.9);
      const x =
        !reduced.matches && item.mode === 0
          ? width - (width + size) * ((time - item.time) / lifetime)
          : (width - size) / 2;
      const y = font + 4 + i * (font + 7);
      ctx.fillStyle = item.color;
      ctx.strokeText(item.text, x, y, width * 0.9);
      ctx.fillText(item.text, x, y, width * 0.9);
    });
    if (running && !video.paused && !video.ended)
      frame = requestAnimationFrame(draw);
  }
  function resize() {
    width = video.offsetWidth;
    height = video.offsetHeight;
    canvas.style.left = `${video.offsetLeft}px`;
    canvas.style.top = `${video.offsetTop}px`;
    canvas.style.width = `${width}px`;
    canvas.style.height = `${height}px`;
    const ratio = Math.min(devicePixelRatio || 1, 2);
    canvas.width = Math.round(width * ratio);
    canvas.height = Math.round(height * ratio);
    ctx?.setTransform(ratio, 0, 0, ratio, 0, 0);
    const count = Math.min(
      6,
      Math.max(1, Math.floor((height - 52) / (width < 480 ? 23 : 27))),
    );
    if (rows.length !== count) rows = lanes(items, count);
    draw();
  }
  const play = () => {
      running = true;
      draw();
    },
    pause = () => {
      running = false;
      draw();
    };
  const observer = new ResizeObserver(resize);
  observer.observe(video);
  resize();
  fullscreen();
  const events: [string, EventListener][] = [
    ["playing", play],
    ["pause", pause],
    ["waiting", pause],
    ["ended", pause],
    ["seeked", draw],
    ["timeupdate", draw],
    ["webkitbeginfullscreen", fullscreen],
    ["webkitendfullscreen", fullscreen],
  ];
  events.forEach(([e, fn]) => video.addEventListener(e, fn));
  document.addEventListener("fullscreenchange", fullscreen);
  document.addEventListener("visibilitychange", draw);
  reduced.addEventListener("change", draw);
  return () => {
    observer.disconnect();
    cancelAnimationFrame(frame);
    events.forEach(([e, fn]) => video.removeEventListener(e, fn));
    document.removeEventListener("fullscreenchange", fullscreen);
    document.removeEventListener("visibilitychange", draw);
    reduced.removeEventListener("change", draw);
    subtitles.remove();
    canvas.remove();
    if (positioned) parent.style.position = oldPosition;
  };
}
