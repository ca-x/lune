import Artplayer from "artplayer";
import { jump, savedValue, storeValue } from "./playback";

type Text = (zh: string, en: string) => string;
const { secondToTime } = Artplayer.utils;

export function scrubPlayback(art: Artplayer) {
  const control = art.controls.progress;
  const rail = control?.querySelector(".art-control-progress-inner");
  if (!control || !rail) return;
  const track = control;
  const { video } = art;
  const preview = document.createElement("span");
  const clock = document.createElement("span");
  preview.className = "cinema-scrub-preview";
  preview.setAttribute("aria-hidden", "true");
  preview.append(clock);
  rail.append(preview);
  let pointer: number | undefined;
  let frame = 0;
  let x = 0;

  function fraction(clientX: number) {
    const { left, width } = track.getBoundingClientRect();
    return width ? Math.max(0, Math.min(1, (clientX - left) / width)) : 0;
  }
  function paint() {
    frame = 0;
    const position = fraction(x);
    preview.style.setProperty("--scrub-position", String(position));
    clock.textContent = secondToTime(video.duration * position);
  }
  function clear() {
    const id = pointer;
    pointer = undefined;
    cancelAnimationFrame(frame);
    frame = 0;
    delete track.dataset.scrubbing;
    if (id !== undefined && track.hasPointerCapture(id)) track.releasePointerCapture(id);
  }
  art.proxy(track, "pointerdown", (event) => {
    if (!(event instanceof PointerEvent) || !event.isPrimary || event.button !== 0 || art.isLock ||
        !Number.isFinite(video.duration) || !video.seekable.length) return;
    event.preventDefault();
    track.focus({ preventScroll: true });
    pointer = event.pointerId;
    track.setPointerCapture(pointer);
    track.dataset.scrubbing = "";
    x = event.clientX;
    paint();
  });
  art.proxy(track, "pointermove", (event) => {
    if (!(event instanceof PointerEvent) || event.pointerId !== pointer) return;
    x = event.clientX;
    if (!frame) frame = requestAnimationFrame(paint);
  });
  art.proxy(track, "pointerup", (event) => {
    if (!(event instanceof PointerEvent) || event.pointerId !== pointer) return;
    clear();
    if (!art.isLock && Number.isFinite(video.duration)) {
      jump(video, video.duration * fraction(event.clientX) - video.currentTime);
    }
  });
  for (const event of ["pointercancel", "lostpointercapture"]) {
    art.proxy(track, event, (e) => {
      if (e instanceof PointerEvent && e.pointerId === pointer) clear();
    });
  }
  // ArtPlayer binds a parallel mouse and touch scrubber to the parent track.
  for (const event of ["mousedown", "click", "touchstart", "touchmove"]) {
    art.proxy(art.template.$progress, event, (e) => {
      if (e.target instanceof Node && track.contains(e.target)) e.stopImmediatePropagation();
    }, { capture: true });
  }
  art.proxy(video, "emptied", clear);
  art.on("lock", clear);
  art.on("destroy", clear);
}

export function playbackClock(art: Artplayer, t: Text) {
  const original = art.controls.time;
  if (!original) return;
  const { video } = art;
  const clock = document.createElement("button");
  clock.type = "button";
  clock.className = original.className;
  original.replaceWith(clock);
  let remaining = savedValue("lune.playbackClock") === "remaining";

  function update() {
    const { duration, currentTime } = video;
    const known = Number.isFinite(duration) && duration > 0;
    const position = remaining && known ? `−${secondToTime(Math.max(0, duration - currentTime))}` : secondToTime(currentTime);
    const next = `${position} / ${secondToTime(known ? duration : 0)}`;
    if (clock.textContent !== next) clock.textContent = next;
    clock.disabled = !known;
  }
  function label() {
    const text = remaining ? t("显示已播放时间", "Show elapsed time") : t("显示剩余时间", "Show remaining time");
    clock.title = text;
    clock.setAttribute("aria-label", text);
  }
  art.proxy(clock, "click", () => {
    if (art.isLock) return;
    remaining = !remaining;
    storeValue("lune.playbackClock", remaining ? "remaining" : "elapsed");
    label();
    update();
  });
  for (const event of ["durationchange", "timeupdate", "emptied"]) art.proxy(video, event, update);
  label();
  update();
}
