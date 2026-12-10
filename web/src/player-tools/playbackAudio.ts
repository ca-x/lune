import { savedValue, storeValue } from "./playback";

const volumeKey = "lune.playbackVolume";
const muteKey = "lune.playbackMuted";
const fadeMs = 120;
const pauses = new WeakMap<HTMLVideoElement, (allowReverse: boolean) => boolean>();

/** Returns whether the user now intends to pause. A second press reverses the fade. */
export function pausePlayback(video: HTMLVideoElement, allowReverse: boolean) {
  const pause = pauses.get(video);
  if (pause) return pause(allowReverse);
  video.pause();
  return true;
}

export function playbackAudio(video: HTMLVideoElement) {
  const raw = savedValue(volumeKey);
  const saved = raw === null ? video.volume : Number(raw);
  video.volume = Number.isFinite(saved) && saved >= 0 && saved <= 1 ? saved : video.volume;
  video.muted = savedValue(muteKey) === "true";
  let volume = video.volume;
  let applied = volume;
  let muted = video.muted;
  let frame = 0;
  let deadline = 0;
  let fadingOut = false;

  function apply(value: number) {
    video.volume = value;
    applied = video.volume;
  }
  function clearFade() {
    cancelAnimationFrame(frame);
    clearTimeout(deadline);
    fadingOut = false;
  }
  function volumeChange() {
    if (video.volume !== applied) {
      const pendingPause = fadingOut;
      clearFade();
      volume = applied = video.volume;
      storeValue(volumeKey, String(volume));
      if (pendingPause) video.pause();
    }
    if (video.muted !== muted) {
      muted = video.muted;
      storeValue(muteKey, String(muted));
      if (muted && fadingOut) video.pause();
    }
  }
  function restore() {
    volumeChange();
    clearFade();
    apply(volume);
  }
  function animate(target: number, done: () => void) {
    const start = performance.now();
    const from = video.volume;
    function step(now: number) {
      if (video.volume !== applied || video.paused || video.ended || video.muted) {
        restore();
        return;
      }
      const ratio = Math.max(0, Math.min(1, (now - start) / fadeMs));
      apply(from + (target - from) * ratio);
      frame = requestAnimationFrame(step);
    }
    deadline = window.setTimeout(() => {
      volumeChange();
      clearFade();
      done();
    }, fadeMs);
    frame = requestAnimationFrame(step);
  }
  function start() {
    // The media element becomes unpaused before dispatching the queued play event.
    if (video.paused || fadingOut) return;
    restore();
    if (video.muted || !volume || document.hidden) return;
    apply(0);
    if (applied === 0) animate(volume, () => apply(volume));
  }
  pauses.set(video, (allowReverse) => {
    if (fadingOut && !allowReverse) return true;
    const reverse = fadingOut;
    volumeChange();
    clearFade();
    if (reverse) {
      animate(volume, () => apply(volume));
      return false;
    }
    if (video.muted || !video.volume || video.seeking || document.hidden || video.readyState < 2) {
      video.pause();
    } else {
      fadingOut = true;
      animate(0, () => {
        video.pause();
        apply(volume);
      });
    }
    return true;
  });
  video.addEventListener("volumechange", volumeChange);
  video.addEventListener("play", start);
  const resetEvents = ["pause", "ended", "emptied", "loadstart"];
  for (const event of resetEvents) video.addEventListener(event, restore);
  return () => {
    video.removeEventListener("volumechange", volumeChange);
    video.removeEventListener("play", start);
    for (const event of resetEvents) video.removeEventListener(event, restore);
    pauses.delete(video);
    restore();
  };
}
