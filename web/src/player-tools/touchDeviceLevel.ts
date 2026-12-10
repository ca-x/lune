import { callIosBridge, hasIosBridge } from "../lazycatMobile";
import type { Text } from "../PlayerTools";

const devices = {
  brightness: { read: "GetScreenBrightness", write: "SetScreenBrightness" },
  volume: { read: "GetDeviceVolume", write: "SetDeviceVolume" },
} as const;

export function touchDeviceLevel(
  kind: keyof typeof devices,
  video: HTMLVideoElement,
  t: Text,
  report: (message: string, finished: boolean) => void,
) {
  const brightness = kind === "brightness";
  const { read, write } = devices[kind];
  let native = hasIosBridge(read) && hasIosBridge(write);
  let active = true;
  let finished = false;
  let busy = native;
  let timer: number | undefined;
  let offset = 0;
  let base: number | undefined;
  let actual = 0;

  function localLevel() {
    if (brightness) return Number(video.style.getPropertyValue("--lune-video-brightness") || "1");
    return video.muted ? 0 : video.volume;
  }

  function show(value: number) {
    const percent = Math.round(value * 100);
    const name = brightness
      ? native ? t("屏幕亮度", "Screen brightness") : t("画面亮度", "Video brightness")
      : native ? t("系统音量", "System volume") : t("播放音量", "Playback volume");
    report(`${name} ${percent}%`, finished);
  }

  function apply() {
    if (!active || busy || base === undefined) return;
    const minimum = brightness && !native ? 0.15 : 0;
    const next = Math.round(100 * Math.max(minimum, Math.min(1, base + offset))) / 100;
    if (native) {
      if (next === actual) {
        show(actual);
        return;
      }
      busy = true;
      void callIosBridge(write, next).then(() => {
        if (!active) return;
        actual = next;
        show(actual);
        // Coalesce consecutive pointer moves while the host handles the last write.
        timer = window.setTimeout(() => {
          busy = false;
          apply();
        }, 40);
      }, useLocal);
    } else if (brightness) {
      video.style.setProperty("--lune-video-brightness", String(next));
      video.toggleAttribute("data-touch-dimmed", next < 1);
      show(next);
    } else {
      try {
        video.volume = next;
        if (Math.abs(video.volume - next) < 0.01) {
          if (next > 0) video.muted = false;
          show(video.muted ? 0 : video.volume);
          return;
        }
      } catch {
        // Some mobile browsers reserve volume for physical device controls.
      }
      report(t("请用设备按键调节音量", "Use device buttons for volume"), finished);
    }
  }

  function useLocal() {
    if (!active) return;
    native = false;
    base = localLevel();
    busy = false;
    apply();
  }

  if (native) {
    void callIosBridge(read).then((value) => {
      if (!active) return;
      if (typeof value !== "number" || !Number.isFinite(value) || value < 0 || value > 1) {
        useLocal();
        return;
      }
      base = actual = value;
      busy = false;
      apply();
    }, useLocal);
  } else {
    base = localLevel();
  }

  return {
    move(delta: number) {
      offset = delta;
      apply();
    },
    finish() {
      finished = true;
      apply();
    },
    cancel() {
      active = false;
      window.clearTimeout(timer);
    },
  };
}
