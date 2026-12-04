import { useProviderPoster } from "./useProviderPoster";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import type Hls from "hls.js";
import { safeMedia } from "./api";
import { useText } from "./preferences";
import { Problem } from "./ui";
import { bindHlsAudio } from "./player-tools/audio";
import { ChildPlaybackStatus, useChildPlayback } from "./player-tools/childPlayback";
import { readLocalVideo, type LocalVideo } from "./player-tools/localVideo";
import { canResumeAt, type PlaybackPosition } from "./sourceEpisodes";

type Props = {
  url: string;
  relay?: string;
  localKey?: string;
  preferMse?: boolean;
  poster?: string;
  title: string;
  childUsername?: string;
  resume?: number;
  resumeFrom?: PlaybackPosition;
  seek?: number;
  onSeekApplied?: () => void;
  speed?: number;
  live?: boolean;
  autoplay?: boolean;
  onProgress?: (position: number, duration: number) => void;
  onElement?: (el: HTMLVideoElement | null) => void;
  onStarted?: () => void;
  onEnd?: () => void;
  onInterruption?: (position: PlaybackPosition) => void;
  startup?: { onReady: () => void; onFailure: () => void };
  renderPlayer?: (props: MediaPlayerProps) => ReactNode;
};
export type MediaPlayerProps = {
  onVideo: (element: HTMLVideoElement | null) => void;
  togglePlayback: (video: HTMLVideoElement) => void;
  title: string;
  cover: string;
  preload: "none" | "auto" | "metadata";
  childStatus?: ReactNode;
};
export default function Media({
  url,
  relay,
  localKey,
  preferMse = false,
  poster,
  title,
  childUsername,
  resume = 0,
  resumeFrom,
  seek,
  onSeekApplied,
  speed = 1,
  live = false,
  autoplay = false,
  onProgress,
  onElement,
  onStarted,
  onEnd,
  onInterruption,
  startup,
  renderPlayer,
}: Props) {
  const t = useText(),
    [element, setElement] = useState<HTMLVideoElement | null>(null),
    probe = useRef(startup),
    resumeRef = useRef(resume),
    seekRef = useRef(seek),
    applied = useRef(onSeekApplied),
    relayTime = useRef<number | undefined>(undefined),
    playIntent = useRef(autoplay),
    relayPlay = useRef(false),
    callback = useRef(onProgress),
    playbackStarted = useRef(onStarted),
    interrupted = useRef(onInterruption),
    resumeFromRef = useRef(resumeFrom),
    hasPlayed = useRef(false),
    lastPosition = useRef<PlaybackPosition>(undefined),
    blocked = useRef(false),
    [failed, setFailed] = useState(false),
    [attempt, retry] = useState(0),
    [forceRelay, useRelay] = useState("");
  const [local, setLocal] = useState<{ key: string; video?: LocalVideo }>();
  const childTime = useChildPlayback(element, childUsername);
  const pendingLocal = !!localKey && local?.key !== localKey;
  const localFile = local?.key === localKey && local?.video ? local.video : undefined;
  const usingLocal = !!localFile && forceRelay !== localFile.url && forceRelay !== url;
  const cover = useProviderPoster(safeMedia(poster));
  probe.current = startup;
  callback.current = onProgress;
  playbackStarted.current = onStarted;
  interrupted.current = onInterruption;
  resumeRef.current = resume;
  seekRef.current = seek;
  applied.current = onSeekApplied;
  const togglePlayback = useCallback((video: HTMLVideoElement) => {
    if (!video.currentSrc || video.error) {
      // The local lookup or a relay switch may still be preparing the next source.
      playIntent.current = !playIntent.current;
      relayPlay.current = video.autoplay = playIntent.current;
      return;
    }
    if (video.paused) {
      playIntent.current = true;
      void video.play().catch(() => {});
    } else {
      playIntent.current = relayPlay.current = video.autoplay = false;
      video.pause();
    }
  }, []);
  useEffect(() => {
    if (!localKey) return;
    let active = true;
    let selected: LocalVideo | undefined;
    const timer = window.setTimeout(() => { active = false; setLocal({ key: localKey }); }, 1200);
    void readLocalVideo(localKey).then((video) => {
      if (!active) { video?.dispose(); return; }
      clearTimeout(timer);
      selected = video;
      setLocal({ key: localKey, video });
    });
    return () => { active = false; clearTimeout(timer); selected?.dispose(); };
  }, [localKey]);
  useEffect(() => {
    onElement?.(element);
    return () => onElement?.(null);
  }, [element, onElement]);
  useEffect(() => {
    if (!element || !onEnd) return;
    element.addEventListener("ended", onEnd);
    return () => element.removeEventListener("ended", onEnd);
  }, [element, onEnd]);
  useEffect(() => {
    const direct = safeMedia(url),
      fallback = safeMedia(relay);
    const remote =
      fallback &&
      (forceRelay === url ||
        (location.protocol === "https:" && direct.startsWith("http:")))
        ? fallback
        : direct;
    const src = usingLocal && localFile ? localFile.url : remote;
    const el = element;
    if (!el || pendingLocal) return;
    if (!src) {
      blocked.current = true;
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
      stopping = false,
      lastSave = 0;
    blocked.current = false;
    setFailed(false);
    el.autoplay = playIntent.current;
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
      if (!el || ready || stopping) return;
      const target = resumeFromRef.current;
      if (target && !canResumeAt(target, el.duration)) {
        stopping = blocked.current = true;
        el.autoplay = false;
        el.pause();
        setFailed(true);
        return;
      }
      const pos = relayTime.current ?? target?.seconds ?? seekRef.current ?? resumeRef.current;
      const precise =
        !!target || seekRef.current !== undefined || relayTime.current !== undefined;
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
      if (relayPlay.current && playIntent.current) {
        relayPlay.current = false;
        void el.play().catch((err: unknown) => {
          if (
            active &&
            err instanceof DOMException &&
            err.name === "NotAllowedError" &&
            playIntent.current
          ) {
            el.muted = true;
            void el.play().catch(() => {});
          }
        });
      }
    }
    function trackPosition() {
      if (
        el && ready && !el.error && !el.seeking &&
        el.readyState >= HTMLMediaElement.HAVE_CURRENT_DATA &&
        Number.isFinite(el.duration) && el.duration > 0 &&
        Number.isFinite(el.currentTime) && el.currentTime < el.duration
      ) lastPosition.current = { seconds: el.currentTime, duration: el.duration };
    }
    const timeUpdate = () => {
      trackPosition();
      save();
    };
    const playing = () => {
      playIntent.current = true;
    };
    const started = () => {
      if (stopping) return;
      if (!hasPlayed.current) {
        hasPlayed.current = true;
        playbackStarted.current?.();
      }
      resumeFromRef.current = undefined;
      trackPosition();
    };
    const pause = () => {
      if (
        !el.error &&
        el.paused &&
        (ready || !relayPlay.current)
      )
        playIntent.current = el.autoplay = false;
      save(true);
    };
    const pageHide = () => save(true);
    const error = () => {
      if (!active || stopping) return;
      stopping = true;
      trackPosition();
      if ((usingLocal && remote) || (fallback && src !== fallback)) {
        relayPlay.current = playIntent.current || !el.paused;
        relayTime.current =
          lastPosition.current?.seconds ?? resumeFromRef.current?.seconds ??
          seekRef.current ?? resumeRef.current;
        useRelay(usingLocal ? src : url);
      } else {
        blocked.current = true;
        setFailed(true);
        if (hasPlayed.current && playIntent.current && !el.ended && lastPosition.current) {
          interrupted.current?.(lastPosition.current);
        }
      }
    };
    const canRelay = usingLocal ? !!remote : !!fallback && src !== fallback;
    // A failed initial manifest can leave Hls without a level for startLoad() to resume.
    // Give the same source's signed transport a chance before the aggregate deadline.
    const directDeadline =
      canRelay && !live
        ? window.setTimeout(() => {
            if (el.readyState < HTMLMediaElement.HAVE_CURRENT_DATA) error();
          }, 4200)
        : undefined;
    const hide = () => {
      if (document.hidden) save(true);
    };
    el.addEventListener("timeupdate", timeUpdate);
    el.addEventListener("loadedmetadata", loaded);
    el.addEventListener("play", playing);
    el.addEventListener("playing", started);
    el.addEventListener("pause", pause);
    el.addEventListener("error", error);
    window.addEventListener("pagehide", pageHide);
    document.addEventListener("visibilitychange", hide);
    const isHls = usingLocal ? localFile?.playlist : /\.m3u8(?:$|[?#/])/i.test(src);
    if (isHls && (usingLocal || preferMse || !el.canPlayType("application/vnd.apple.mpegurl"))) {
      void import("hls.js")
        .then(({ default: Hls }) => {
          if (!active) return;
          if (!Hls.isSupported()) {
            if (!usingLocal && el.canPlayType("application/vnd.apple.mpegurl")) el.src = src;
            else error();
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
          bindHlsAudio(el, engine);
          engine.on(Hls.Events.ERROR, (_, data) => {
            if (!active || stopping) return;
            const status = data.response?.code;
            if (
              canRelay &&
              ((status !== undefined && status >= 400) ||
                (data.type === Hls.ErrorTypes.NETWORK_ERROR &&
                  (data.fatal ||
                    /(?:LoadError|ParsingError|LoadTimeOut)$/i.test(
                      data.details,
                    ))))
            ) {
              error();
              return;
            }
            if (!data.fatal) return;
            if (
              data.details === Hls.ErrorDetails.MANIFEST_LOAD_ERROR ||
              data.details === Hls.ErrorDetails.MANIFEST_PARSING_ERROR
            ) {
              error();
              return;
            }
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
      !usingLocal && (/\.flv(?:$|[?#/])/i.test(direct) ||
      (live && /\.(?:ts|m2ts)(?:$|[?#/])/i.test(direct))
      )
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
      window.clearTimeout(directDeadline);
      save(true);
      active = false;
      el.removeEventListener("timeupdate", timeUpdate);
      el.removeEventListener("loadedmetadata", loaded);
      el.removeEventListener("play", playing);
      el.removeEventListener("playing", started);
      el.removeEventListener("pause", pause);
      el.removeEventListener("error", error);
      window.removeEventListener("pagehide", pageHide);
      document.removeEventListener("visibilitychange", hide);
      if (!stopping && ready && el.currentTime > 0) relayTime.current = el.currentTime;
      relayPlay.current = playIntent.current;
      engine?.destroy();
      transport?.destroy();
      el.removeAttribute("src");
      el.load();
    };
  }, [element, url, relay, forceRelay, attempt, live, preferMse, localFile, pendingLocal, usingLocal]);
  useEffect(() => {
    if (failed) probe.current?.onFailure();
  }, [failed]);
  useEffect(() => {
    if (!startup || !element) return;
    const el = element;
    let active = true,
      requested = false;
    function ready() {
      if (!active || blocked.current) return;
      active = false;
      probe.current?.onReady();
    }
    async function playable() {
      if (!active || requested || blocked.current) return;
      if (!playIntent.current) {
        ready();
        return;
      }
      requested = true;
      try {
        await el.play();
      } catch (error) {
        if (!active) return;
        if (
          !(error instanceof DOMException) ||
          error.name !== "NotAllowedError"
        ) {
          requested = false; // A relay retry can interrupt the original play request.
          return;
        }
        // Browsers that require a gesture for sound can still start inline muted.
        el.muted = true;
        try {
          await el.play();
        } catch (again) {
          if (again instanceof DOMException && again.name === "NotAllowedError")
            ready();
          else requested = false;
        }
      }
    }
    function paused() {
      if (!el.error && el.readyState >= HTMLMediaElement.HAVE_FUTURE_DATA)
        ready();
    }
    el.addEventListener("canplay", playable);
    el.addEventListener("playing", ready);
    el.addEventListener("pause", paused);
    if (el.readyState >= HTMLMediaElement.HAVE_FUTURE_DATA) void playable();
    return () => {
      active = false;
      el.removeEventListener("canplay", playable);
      el.removeEventListener("playing", ready);
      el.removeEventListener("pause", paused);
    };
  }, [element, !!startup, autoplay]);
  useEffect(() => {
    if (element) element.playbackRate = speed;
  }, [element, speed, url]);
  const preload = live ? "none" : startup ? "auto" : "metadata";
  const childStatus = childUsername ? <ChildPlaybackStatus {...childTime} /> : undefined;
  return (
    <div className="media-block" data-local-video={usingLocal || undefined} data-child-playback={!!childUsername || undefined}>
      {renderPlayer ? renderPlayer({ onVideo: setElement, togglePlayback, title, cover, preload, childStatus }) : (
        <>
          <video ref={setElement} aria-label={title} controls playsInline preload={preload} poster={cover || undefined}
            controlsList={childUsername ? "nodownload noremoteplayback" : undefined}
            disablePictureInPicture={childUsername ? true : undefined}
            disableRemotePlayback={childUsername ? true : undefined}
            onContextMenu={childUsername ? (event) => event.preventDefault() : undefined} />
          {childStatus}
        </>
      )}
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
