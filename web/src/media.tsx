import { useEffect, useRef, useState } from "react";
import type Hls from "hls.js";
import { safeMedia } from "./api";
import { useText } from "./preferences";
import { Problem } from "./ui";

type Props = {
  url: string;
  relay?: string;
  poster?: string;
  title: string;
  resume?: number;
  seek?: number;
  onSeekApplied?: () => void;
  speed?: number;
  live?: boolean;
  autoplay?: boolean;
  onProgress?: (position: number, duration: number) => void;
  onElement?: (el: HTMLVideoElement | null) => void;
  onEnd?: () => void;
};
export default function Media({
  url,
  relay,
  poster,
  title,
  resume = 0,
  seek,
  onSeekApplied,
  speed = 1,
  live = false,
  autoplay = false,
  onProgress,
  onElement,
  onEnd,
}: Props) {
  const t = useText(),
    ref = useRef<HTMLVideoElement>(null),
    resumeRef = useRef(resume),
    seekRef = useRef(seek),
    applied = useRef(onSeekApplied),
    relayTime = useRef<number | undefined>(undefined),
    callback = useRef(onProgress),
    [failed, setFailed] = useState(false),
    [attempt, retry] = useState(0),
    [forceRelay, useRelay] = useState("");
  callback.current = onProgress;
  resumeRef.current = resume;
  seekRef.current = seek;
  applied.current = onSeekApplied;
  useEffect(() => {
    onElement?.(ref.current);
    return () => onElement?.(null);
  }, [onElement]);
  useEffect(() => {
    const direct = safeMedia(url),
      fallback = safeMedia(relay);
    const src =
      fallback &&
      (forceRelay === url ||
        (location.protocol === "https:" && direct.startsWith("http:")))
        ? fallback
        : direct;
    const el = ref.current;
    if (!el || !src) {
      setFailed(true);
      return;
    }
    let active = true,
      engine: Hls | undefined;
    let transport:
      | ReturnType<(typeof import("mpegts.js"))["default"]["createPlayer"]>
      | undefined;
    let networkRetries = 0,
      recovered = false,
      ready = false,
      lastSave = 0;
    setFailed(false);
    function save(force = false) {
      if (
        !el ||
        !ready ||
        !Number.isFinite(el.duration) ||
        el.currentTime < 1 ||
        (!force && Date.now() - lastSave < 10_000)
      )
        return;
      lastSave = Date.now();
      callback.current?.(el.currentTime, el.duration);
    }
    function loaded() {
      if (!el || ready) return;
      const pos = relayTime.current ?? seekRef.current ?? resumeRef.current;
      const precise =
        seekRef.current !== undefined || relayTime.current !== undefined;
      if (
        Number.isFinite(el.duration) &&
        el.duration > 0 &&
        pos > 0 &&
        (precise || pos < el.duration - 2)
      )
        el.currentTime = Math.min(pos, Math.max(0, el.duration - 0.1));
      relayTime.current = undefined;
      ready = true;
      applied.current?.();
    }
    const timeUpdate = () => save();
    const pause = () => save(true);
    const error = () => {
      if (!active) return;
      if (fallback && src !== fallback) {
        relayTime.current =
          el.currentTime || seekRef.current || resumeRef.current;
        useRelay(url);
      } else setFailed(true);
    };
    const hide = () => {
      if (document.hidden) save(true);
    };
    el.addEventListener("timeupdate", timeUpdate);
    el.addEventListener("loadedmetadata", loaded);
    el.addEventListener("pause", pause);
    el.addEventListener("error", error);
    window.addEventListener("pagehide", pause);
    document.addEventListener("visibilitychange", hide);
    const isHls = /\.m3u8(?:$|[?#/])/i.test(src);
    if (isHls && !el.canPlayType("application/vnd.apple.mpegurl")) {
      void import("hls.js")
        .then(({ default: Hls }) => {
          if (!active) return;
          if (!Hls.isSupported()) {
            error();
            return;
          }
          engine = new Hls({
            capLevelToPlayerSize: true,
            startLevel: -1,
            abrEwmaDefaultEstimate: 500000,
            maxBufferLength: 30,
            backBufferLength: 30,
            lowLatencyMode: false,
          });
          engine.on(Hls.Events.ERROR, (_, data) => {
            if (!data.fatal) return;
            if (
              data.type === Hls.ErrorTypes.NETWORK_ERROR &&
              networkRetries++ < 1
            ) {
              engine?.startLoad();
            } else if (data.type === Hls.ErrorTypes.MEDIA_ERROR && !recovered) {
              recovered = true;
              engine?.recoverMediaError();
            } else error();
          });
          engine.loadSource(src);
          engine.attachMedia(el);
        })
        .catch(error);
    } else if (
      /\.flv(?:$|[?#/])/i.test(direct) ||
      (live && /\.(?:ts|m2ts)(?:$|[?#/])/i.test(direct))
    ) {
      void import("mpegts.js")
        .then(({ default: mpegts }) => {
          if (!active) return;
          if (!mpegts.isSupported()) {
            error();
            return;
          }
          transport = mpegts.createPlayer(
            {
              type: /\.flv(?:$|[?#/])/i.test(direct) ? "flv" : "mpegts",
              url: src,
              isLive: live,
            },
            { lazyLoad: !live, enableStashBuffer: true },
          );
          transport.on(mpegts.Events.ERROR, error);
          transport.attachMediaElement(el);
          transport.load();
        })
        .catch(error);
    } else el.src = src;
    return () => {
      save(true);
      active = false;
      el.removeEventListener("timeupdate", timeUpdate);
      el.removeEventListener("loadedmetadata", loaded);
      el.removeEventListener("pause", pause);
      el.removeEventListener("error", error);
      window.removeEventListener("pagehide", pause);
      document.removeEventListener("visibilitychange", hide);
      engine?.destroy();
      transport?.destroy();
      el.removeAttribute("src");
      el.load();
    };
  }, [url, relay, forceRelay, attempt, live]);
  useEffect(() => {
    if (ref.current) ref.current.playbackRate = speed;
  }, [speed, url]);
  return (
    <div className="media-block">
      <video
        ref={ref}
        aria-label={title}
        controls
        autoPlay={autoplay}
        playsInline
        preload={live ? "none" : "metadata"}
        poster={safeMedia(poster) || undefined}
        onEnded={onEnd}
      />
      {failed && (
        <Problem retry={() => retry((n) => n + 1)}>
          {t(
            "当前视频无法播放。请重试或选择其他来源。",
            "Cannot play this stream. Retry or choose another source.",
          )}
        </Problem>
      )}
    </div>
  );
}
