import type Artplayer from "artplayer";
import type { MediaPlayerProps } from "../media";
import type { Text } from "../PlayerTools";
import { jump, savedSeekStep } from "./playback";

const DOUBLE_TAP_MS = 280;
const TAP_SLOP = 12;
const DOUBLE_TAP_SLOP = 48;

function distance(a: Touch, b: Touch) {
  return Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY);
}

export function touchPlayback(
  art: Artplayer,
  togglePlayback: MediaPlayerProps["togglePlayback"],
  t: Text,
) {
  const { video, controls } = art;
  let pressed: { touch: Touch; at: number; moved: boolean } | undefined;
  let firstTap: { touch: Touch; at: number; zone: number } | undefined;
  let singleTap: number | undefined;
  video.dataset.touchSeek = "";

  function clearTap() {
    window.clearTimeout(singleTap);
    firstTap = undefined;
  }
  function cancel() {
    pressed = undefined;
    clearTap();
  }
  function canHandleTap() {
    // ArtMedia still handles play intent while a transport is being prepared.
    return !!video.currentSrc && !video.error && !art.isLock;
  }

  art.proxy(video.ownerDocument, "touchstart", (event) => {
    if (!(event instanceof TouchEvent)) return;
    if (event.target !== video || event.touches.length !== 1 || !canHandleTap()) {
      cancel();
      return;
    }
    pressed = { touch: event.touches[0], at: event.timeStamp, moved: false };
  }, { capture: true, passive: true });
  art.proxy(video, "touchmove", (event) => {
    if (!(event instanceof TouchEvent) || !pressed) return;
    if (event.touches.length !== 1 || distance(event.touches[0], pressed.touch) > TAP_SLOP) {
      pressed.moved = true;
      clearTap();
    }
  }, { passive: true });
  art.proxy(video, "touchend", (event) => {
    if (!(event instanceof TouchEvent) || !pressed) return;
    const start = pressed;
    pressed = undefined;
    const touch = event.changedTouches[0];
    if (!touch || touch.identifier !== start.touch.identifier || !canHandleTap()) {
      clearTap();
      return;
    }
    // Suppress the compatibility click so ArtPlayer won't also count the tap.
    event.preventDefault();
    const bounds = video.getBoundingClientRect();
    if (
      start.moved || event.timeStamp - start.at > DOUBLE_TAP_MS ||
      distance(touch, start.touch) > TAP_SLOP ||
      touch.clientX < bounds.left || touch.clientX > bounds.right ||
      touch.clientY < bounds.top || touch.clientY > bounds.bottom || !bounds.width
    ) {
      clearTap();
      return;
    }
    const x = (touch.clientX - bounds.left) / bounds.width;
    const zone = x < 1 / 3 ? -1 : x > 2 / 3 ? 1 : 0;
    const previous = firstTap;
    clearTap();
    if (
      previous?.zone === zone && event.timeStamp - previous.at <= DOUBLE_TAP_MS &&
      distance(touch, previous.touch) <= DOUBLE_TAP_SLOP
    ) {
      if (zone === 0) {
        togglePlayback(video);
        return;
      }
      const before = video.currentTime;
      jump(video, zone * savedSeekStep());
      const seconds = Math.round(Math.abs(video.currentTime - before));
      if (seconds > 0) {
        art.notice.show = zone < 0
          ? t(`后退 ${seconds} 秒`, `Back ${seconds} s`)
          : t(`前进 ${seconds} 秒`, `Forward ${seconds} s`);
      }
      return;
    }
    if (previous) controls.toggle();
    firstTap = { touch, at: event.timeStamp, zone };
    singleTap = window.setTimeout(() => {
      firstTap = undefined;
      if (canHandleTap()) controls.toggle();
    }, DOUBLE_TAP_MS);
  }, { passive: false });
  art.proxy(video, ["touchcancel", "emptied"], cancel);
  art.on("destroy", cancel);
}
