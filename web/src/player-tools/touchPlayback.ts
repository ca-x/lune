import Artplayer from "artplayer";
import type { Text } from "../PlayerTools";
import type { TogglePlayback } from "./ArtMedia";
import { isPlayerFullscreen, observePlayerFullscreen } from "./fullscreenSurface";
import { jump, savedSeekStep } from "./playback";
import { touchDeviceLevel } from "./touchDeviceLevel";
import "./touch-playback.css";

const DOUBLE_TAP_MS = 240;
const HOLD_MS = 480;
const HOLD_RATE = 2;
const SEEK_FEEDBACK_MS = 600;
const TAP_SLOP = 12;
const DOUBLE_TAP_SLOP = 48;
const SEEK_SECONDS_PER_WIDTH = 90;

type Feedback = "back" | "forward" | "speed" | "seek" | "brightness" | "volume";
type Drag =
  | { kind: "seek"; start: number; target: number; width: number }
  | { kind: "level"; controls: ReturnType<typeof touchDeviceLevel>; height: number };

function distance(a: Touch, b: Touch) {
  return Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY);
}

export function touchPlayback(
  art: Artplayer,
  togglePlayback: TogglePlayback,
  t: Text,
  fullscreen?: () => boolean,
) {
  const { video, controls, template: { $player: player, $state: state } } = art;
  const doc = video.ownerDocument;
  const feedback = doc.createElement("div");
  const ripple = doc.createElement("span");
  const label = doc.createElement("span");
  feedback.className = "art-lune-touch-feedback";
  feedback.setAttribute("role", "status");
  ripple.setAttribute("aria-hidden", "true");
  feedback.append(ripple, label);
  player.append(feedback);
  const motion = window.matchMedia("(prefers-reduced-motion: no-preference)");
  const ease = getComputedStyle(player).getPropertyValue("--ease-out").trim();
  let pressed: { touch: Touch; at: number; moved: boolean; drag?: Drag } | undefined;
  let level: ReturnType<typeof touchDeviceLevel> | undefined;
  let firstTap: { touch: Touch; at: number; zone: number } | undefined;
  let singleTap: number | undefined;
  let holdTimer: number | undefined;
  let normalRate: number | undefined;
  let feedbackTimer: number | undefined;
  let pulse: Animation | undefined;
  let ignoredTouch = false;
  video.dataset.touchSeek = "";

  function hideFeedback() {
    window.clearTimeout(feedbackTimer);
    pulse?.cancel();
    delete feedback.dataset.kind;
    label.textContent = "";
  }
  function showFeedback(kind: Feedback, message: string, linger = false) {
    const previous = feedback.dataset.kind;
    feedback.dataset.kind = kind;
    if (label.textContent !== message) label.textContent = message;
    window.clearTimeout(feedbackTimer);
    if (kind !== "back" && kind !== "forward") {
      pulse?.cancel();
    } else if (motion.matches && (previous !== kind || pulse?.playState !== "running")) {
      pulse?.cancel();
      pulse = ripple.animate([
        { opacity: 0.38, transform: "scale(0.94)" },
        { opacity: 0, transform: "scale(1.08)" },
      ], { duration: 150, easing: ease || "ease-out" });
    }
    if (linger || kind === "back" || kind === "forward") {
      feedbackTimer = window.setTimeout(hideFeedback, SEEK_FEEDBACK_MS);
    }
  }
  function clearTap() {
    window.clearTimeout(singleTap);
    firstTap = undefined;
  }
  function stopHold() {
    window.clearTimeout(holdTimer);
    if (normalRate === undefined) return;
    if (video.playbackRate === HOLD_RATE) video.playbackRate = normalRate;
    normalRate = undefined;
    hideFeedback();
  }
  function interrupt() {
    if (pressed) {
      if (pressed.drag) hideFeedback();
      pressed.drag = undefined;
      pressed.moved = true;
    }
    if (level) {
      level.cancel();
      level = undefined;
      hideFeedback();
    }
    clearTap();
    stopHold();
  }
  function cancel() {
    interrupt();
    pressed = undefined;
  }
  function controlsAreActive() {
    return player.hasAttribute("data-settings-open") || !!doc.activeElement?.closest(
      "input, select, textarea, [contenteditable]:not([contenteditable='false'])",
    );
  }
  function canHandleTap() {
    // ArtMedia still handles play intent while a transport is being prepared.
    return !!video.currentSrc && !video.error && !art.isLock && !controlsAreActive();
  }
  function canHold() {
    return !video.paused && !video.ended && Number.isFinite(video.duration) && video.duration > 0;
  }
  function startDrag(touch: Touch, dx: number, dy: number): Drag | undefined {
    const bounds = video.getBoundingClientRect();
    if (!bounds.width || !bounds.height) return;
    if (Math.abs(dx) >= Math.abs(dy)) {
      if (!Number.isFinite(video.duration) || video.duration <= 0 || !video.seekable.length) return;
      const start = video.currentTime;
      return { kind: "seek", start, target: start, width: bounds.width };
    }
    const kind = touch.clientX - bounds.left < bounds.width / 2 ? "brightness" : "volume";
    level = touchDeviceLevel(kind, video, t, (message, finished) => showFeedback(kind, message, finished));
    return { kind: "level", controls: level, height: bounds.height };
  }
  function seekFeedback(time: number, linger = false) {
    const clock = Artplayer.utils.secondToTime;
    const target = `${clock(time)} / ${clock(video.duration)}`;
    showFeedback("seek", t(`定位 ${target}`, `Seek ${target}`), linger);
  }

  // Settings dismiss on pointerdown, before the corresponding touchstart.
  art.proxy(doc, "pointerdown", (event) => {
    if (event instanceof PointerEvent && event.pointerType === "touch") {
      ignoredTouch = controlsAreActive();
    }
  }, { capture: true, passive: true });

  art.proxy(doc, "touchstart", (event) => {
    if (!(event instanceof TouchEvent)) return;
    const ignore = ignoredTouch;
    ignoredTouch = false;
    const target = event.target;
    const onSurface = target === video || (target instanceof Node && state.contains(target));
    if (ignore || !onSurface || event.touches.length !== 1 || !canHandleTap()) {
      cancel();
      return;
    }
    if (level) {
      level.cancel();
      level = undefined;
      hideFeedback();
    }
    stopHold();
    pressed = { touch: event.touches[0], at: event.timeStamp, moved: false };
    if (canHold()) {
      holdTimer = window.setTimeout(() => {
        if (!pressed || pressed.moved || !canHandleTap() || !canHold()) return;
        clearTap();
        normalRate = video.playbackRate;
        video.playbackRate = HOLD_RATE;
        showFeedback("speed", t("2× 快进中", "2× fast forward"));
      }, HOLD_MS);
    }
  }, { capture: true, passive: true });
  art.proxy(player, "touchmove", (event) => {
    if (!(event instanceof TouchEvent) || !pressed) return;
    if (event.touches.length !== 1 || !canHandleTap()) {
      interrupt();
      return;
    }
    const touch = event.touches[0];
    const dx = touch.clientX - pressed.touch.clientX;
    const dy = touch.clientY - pressed.touch.clientY;
    if (!pressed.moved && distance(touch, pressed.touch) > TAP_SLOP) {
      const held = normalRate !== undefined;
      pressed.moved = true;
      clearTap();
      stopHold();
      if (!held && isPlayerFullscreen(player)) pressed.drag = startDrag(pressed.touch, dx, dy);
    }
    const drag = pressed.drag;
    if (!drag) return;
    if (!isPlayerFullscreen(player)) {
      interrupt();
      return;
    }
    event.preventDefault();
    if (drag.kind === "seek") {
      const range = Math.min(video.duration, SEEK_SECONDS_PER_WIDTH);
      drag.target = Math.max(0, Math.min(video.duration, drag.start + dx / drag.width * range));
      seekFeedback(drag.target);
    } else {
      drag.controls.move(-dy / (drag.height * 0.65));
    }
  }, { passive: false });
  art.proxy(player, "touchend", (event) => {
    if (!(event instanceof TouchEvent) || !pressed) return;
    const start = pressed;
    pressed = undefined;
    const held = normalRate !== undefined;
    stopHold();
    const touch = event.changedTouches[0];
    if (!touch || touch.identifier !== start.touch.identifier) {
      cancel();
      return;
    }
    // Suppress the compatibility click so ArtPlayer won't also count the tap.
    event.preventDefault();
    if (start.drag) {
      if (!canHandleTap() || !isPlayerFullscreen(player)) {
        cancel();
        hideFeedback();
      } else if (start.drag.kind === "seek") {
        jump(video, start.drag.target - video.currentTime);
        seekFeedback(video.currentTime, true);
      } else {
        start.drag.controls.finish();
      }
      return;
    }
    const bounds = video.getBoundingClientRect();
    if (
      held || start.moved || !canHandleTap() || event.timeStamp - start.at > DOUBLE_TAP_MS ||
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
        if (!fullscreen?.()) togglePlayback(video);
        return;
      }
      const before = video.currentTime;
      jump(video, zone * savedSeekStep());
      const seconds = Math.round(Math.abs(video.currentTime - before));
      if (seconds > 0) {
        showFeedback(zone < 0 ? "back" : "forward", zone < 0
          ? t(`后退 ${seconds} 秒`, `Back ${seconds} s`)
          : t(`前进 ${seconds} 秒`, `Forward ${seconds} s`));
      }
      return;
    }
    if (previous) controls.toggle();
    firstTap = { touch, at: event.timeStamp, zone };
    singleTap = window.setTimeout(() => {
      firstTap = undefined;
      if (!canHandleTap()) return;
      if (zone === 0) togglePlayback(video);
      else controls.toggle();
    }, DOUBLE_TAP_MS);
  }, { passive: false });
  art.proxy(player, "contextmenu", (event) => {
    if (!pressed) return;
    event.preventDefault();
    event.stopPropagation();
  });
  art.proxy(player, "touchcancel", cancel);
  art.proxy(video, ["loadstart", "emptied", "error", "pause", "ended"], interrupt);
  art.proxy(doc, "focusin", () => { if (controlsAreActive()) interrupt(); });
  art.proxy(doc, "visibilitychange", () => { if (doc.hidden) cancel(); });
  art.proxy(window, ["blur", "pagehide", "orientationchange"], cancel);
  art.on("lock", interrupt);
  const releaseFullscreen = observePlayerFullscreen(player, () => {
    interrupt();
    hideFeedback();
  });
  art.on("destroy", () => {
    cancel();
    releaseFullscreen();
    hideFeedback();
    feedback.remove();
  });
}
