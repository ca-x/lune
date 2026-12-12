import { useProviderPoster } from "./useProviderPoster";
import { useCallback, useEffect, useRef, useState } from "react";
import type Hls from "hls.js";
import { Check } from "lucide-react";
import { useQuery } from "@tanstack/react-query";
import { api, message, query, safeMedia } from "./api";
import { signedRelayUrl } from "./smartSources";
import { useText } from "./preferences";
import { Problem, Waiting } from "./ui";
import { usePluginEnabled } from "./plugins";
import { bindHlsChoices, type PlayerAudioTracks } from "./player-tools/mediaChoices";
import { pausePlayback } from "./player-tools/playbackAudio";
import ArtMedia, { type AdjacentEpisode, type LocalPlaybackInfo, type RenderPlayerTools, type TogglePlayback } from "./player-tools/ArtMedia";
import { ChildPlaybackStatus, useChildPlayback } from "./player-tools/childPlayback";
import { readLocalVideo, type LocalVideo } from "./player-tools/localVideo";
import { canResumeAt, type PlaybackPosition } from "./sourceEpisodes";
import {
  bufferWindow, playbackRate, streamDelivery,
  type BufferStatus, type StreamStrategy,
} from "./player-tools/streamPolicy";
import { rememberStream, streamObservation, type StreamIdentity } from "./player-tools/streamHistory";

type Props = {
  url: string;
  serverCached?: boolean;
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
  strategy?: StreamStrategy;
  streamId?: StreamIdentity;
  episodeLabel?: string;
  verifiedStream?: boolean;
  onBufferStatus?: (status: BufferStatus | undefined) => void;
  live?: boolean;
  autoplay?: boolean;
  onProgress?: (position: number, duration: number) => void;
  audioTracks?: PlayerAudioTracks;
  onElement?: (el: HTMLVideoElement | null) => void;
  onStarted?: () => void;
  onFailure?: () => void;
  onEnd?: () => void;
  onInterruption?: (position: PlaybackPosition) => void;
  startup?: { onReady: () => void; onFailure: () => void };
  renderTools?: RenderPlayerTools;
  adjacent?: AdjacentEpisode;
};
const resolveEndpoint = "/api/plugins/content-source/play";

export default function Media(props: Props) {
  // Only content episodes returned by the host may request a playback grant.
  if (props.streamId?.source.startsWith("content-source:") && !props.childUsername && !props.serverCached) {
    const path = safeMedia(props.url);
    const url = path ? new URL(path) : undefined;
    if (url?.origin === location.origin && url.pathname === resolveEndpoint)
      return <ContentMedia key={JSON.stringify([props.streamId.account, path])} media={props} marker={url} />;
  }
  return <MediaStream {...props} />;
}

function ContentMedia({media, marker}: {media: Props; marker: URL}) {
  const t = useText();
  const {account, source, id} = media.streamId!;
  const provider = marker.searchParams.get("provider"), rawId = marker.searchParams.get("id");
  const playlistId = marker.searchParams.get("playlistId"), episodeId = marker.searchParams.get("episodeId");
  const play = useQuery({
    queryKey: ["content-play", account, source, id, rawId, playlistId, episodeId],
    queryFn: async ({signal}) => {
      if (!provider || `content-source:${provider}` !== source || !rawId || !playlistId || !episodeId)
        throw new Error(t("剧集地址无效。", "Invalid episode address."));
      const result = await api<{url: string; format: string}>(query(resolveEndpoint, {expectedUser: account}), {
        method: "POST", body: JSON.stringify({provider, id: rawId, playlistId, episodeId}), signal, cache: "no-store",
      });
      const url = signedRelayUrl(result.url);
      if (!url) throw new Error(t("播放地址不可用。", "The stream is unavailable."));
      return {url, format: result.format};
    },
    retry: false, gcTime: 0, refetchOnWindowFocus: false, refetchOnReconnect: false,
  });
  const failed = useRef(media.startup?.onFailure ?? media.onFailure);
  failed.current = media.startup?.onFailure ?? media.onFailure;
  useEffect(() => { if (play.isError) failed.current?.(); }, [play.isError, play.errorUpdatedAt]);
  if (play.isFetching) return <Waiting>{t("正在解析播放地址…", "Resolving stream…")}</Waiting>;
  if (play.isError) return <Problem retry={play.refetch}>{message(play.error)}</Problem>;
  if (!play.data) return <Waiting />;
  return <MediaStream {...media} url={play.data.url} relay={undefined} format={play.data.format} renew={() => void play.refetch()} />;
}

function MediaStream({
  url,
  serverCached = false,
  format,
  renew,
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
  strategy,
  streamId,
  episodeLabel,
  verifiedStream = false,
  onBufferStatus,
  live = false,
  autoplay = false,
  onProgress,
  audioTracks,
  onElement,
  onStarted,
  onFailure,
  onEnd,
  onInterruption,
  startup,
  renderTools,
  adjacent,
}: Props & {format?: string; renew?: () => void}) {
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
    playbackFailed = useRef(onFailure),
    resumeFromRef = useRef(resumeFrom),
    hasPlayed = useRef(false),
    lastPosition = useRef<PlaybackPosition>(undefined),
    blocked = useRef(false),
    [failed, setFailed] = useState(false),
    [attempt, retry] = useState(0),
    [forceRelay, useRelay] = useState("");
  const [paused, setPaused] = useState(false);
  const adFilter = usePluginEnabled("hls-ad-filter");
  const reportedAdSkip = useRef(false);
  const [adNoticeVisible, setAdNoticeVisible] = useState(false);
  useEffect(() => {
    if (!adNoticeVisible) return;
    const timer = window.setTimeout(() => setAdNoticeVisible(false), 4800);
    return () => window.clearTimeout(timer);
  }, [adNoticeVisible]);
  const strategyRef = useRef(strategy), reportBuffer = useRef(onBufferStatus);
  const identity = useRef({ streamId, episodeLabel });
  const applyBuffer = useRef<() => void>(undefined);
  strategyRef.current = strategy;
  identity.current = { streamId, episodeLabel };
  reportBuffer.current = onBufferStatus;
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
  playbackFailed.current = onFailure;
  resumeRef.current = resume;
  seekRef.current = seek;
  applied.current = onSeekApplied;
  const togglePlayback = useCallback<TogglePlayback>((video, intent) => {
    if (!video.currentSrc || video.error) {
      // The local lookup or a relay switch may still be preparing the next source.
      playIntent.current = intent ? intent === "play" : !playIntent.current;
      relayPlay.current = video.autoplay = playIntent.current;
      return;
    }
    if (intent === "play" || (!intent && video.paused)) {
      playIntent.current = true;
      void video.play().catch(() => {});
    } else {
      playIntent.current = relayPlay.current = video.autoplay = false;
      if (!pausePlayback(video, !intent)) playIntent.current = true;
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
    const relaySource = new URL(src, location.origin);
    const trackAds = !live && relaySource.origin === location.origin && (
      relaySource.pathname.startsWith("/api/media/relay/") ||
      /^\/api\/video-cache\/[^/]+\/index\.m3u8$/.test(relaySource.pathname)
    );
    const loadStarted = performance.now();
    let filtered = false;
    function adSkipped() {
      if (reportedAdSkip.current) return;
      reportedAdSkip.current = true;
      setAdNoticeVisible(true);
    }
    function confirmFilter(details: XMLHttpRequest | Response | null) {
      if (!trackAds || !active || stopping || !details) return;
      const marker = details instanceof Response
        ? details.headers.get("x-lune-hls-ad-skipped")
        : details.getResponseHeader("x-lune-hls-ad-skipped");
      if (marker !== "1") return;
      filtered = true;
      if (el && !el.paused && el.readyState >= HTMLMediaElement.HAVE_CURRENT_DATA) adSkipped();
    }
    let transport:
      | ReturnType<(typeof import("mpegts.js"))["default"]["createPlayer"]>
      | undefined;
    let networkRetries = 0,
      recovered = false,
      ready = false,
      stopping = false,
      lastSave = 0;
    let measured = false;
    const recentBitrates: number[] = [];
    const downloadRatios: number[] = [];
    let shownBuffer: BufferStatus | undefined;
    let stallTimer: number | undefined;
    const compact = matchMedia("(max-width: 700px), (pointer: coarse)");
    reportBuffer.current?.(undefined);
    function updateBuffer() {
      if (!el || !engine || !strategyRef.current || live || usingLocal) return;
      const rate = playbackRate(el.playbackRate);
      const bitrate = recentBitrates.length ? Math.max(...recentBitrates) : engine.loadLevelObj?.maxBitrate ?? 0;
      const delivery = measured ? streamDelivery(engine.bandwidthEstimate, bitrate * rate,
        engine.config.abrBandWidthFactor, engine.config.abrBandWidthUpFactor) : "unknown";
      const limits = bufferWindow(strategyRef.current, rate, compact.matches, hasPlayed.current,
        delivery, bitrate, el.paused);
      Object.assign(engine.config, limits);
      const mediaSeconds = limits.maxBufferLength;
      const playoutSeconds = Math.round(mediaSeconds / rate);
      if (shownBuffer?.delivery !== delivery || shownBuffer.mediaSeconds !== mediaSeconds ||
          shownBuffer.playoutSeconds !== playoutSeconds) {
        shownBuffer = { delivery, mediaSeconds, playoutSeconds };
        reportBuffer.current?.(shownBuffer);
      }
    }
    function clearStall() {
      window.clearTimeout(stallTimer);
      stallTimer = undefined;
    }
    function waiting() {
      if (!el || !strategyRef.current || usingLocal || !interrupted.current ||
          !hasPlayed.current || el.seeking || el.paused || document.hidden || stallTimer !== undefined) return;
      const position = el.currentTime;
      stallTimer = window.setTimeout(() => {
        stallTimer = undefined;
        if (active && el && !el.paused && !el.ended && !el.seeking && !document.hidden &&
            interrupted.current && Math.abs(el.currentTime - position) < 0.1 &&
            el.readyState < HTMLMediaElement.HAVE_FUTURE_DATA) error();
      }, 8000);
    }
    blocked.current = false;
    setFailed(false);
    setPaused(el.paused);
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
      setPaused(false);
    };
    const started = () => {
      if (stopping) return;
      if (trackAds && (filtered || (!engine && performance.getEntriesByName(src, "resource").some((entry) =>
        entry instanceof PerformanceResourceTiming && entry.startTime >= loadStarted &&
        entry.serverTiming?.some((timing) => timing.name === "lune-ad-skipped"),
      )))) adSkipped();
      clearStall();
      if (!hasPlayed.current) {
        hasPlayed.current = true;
        playbackStarted.current?.();
      }
      updateBuffer();
      resumeFromRef.current = undefined;
      trackPosition();
    };
    const pause = () => {
      clearStall();
      if (
        !el.error &&
        el.paused &&
        (ready || !relayPlay.current)
      )
        playIntent.current = el.autoplay = false;
      save(true);
      // Keep filling the buffer while paused so resuming does not stall.
      updateBuffer();
      setPaused(true);
    };
    const pageHide = () => save(true);
    const error = () => {
      if (!active || stopping) return;
      clearStall();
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
        playbackFailed.current?.();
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
      if (document.hidden) {
        clearStall();
        save(true);
      } else if (!el.paused && !el.seeking && el.readyState < HTMLMediaElement.HAVE_FUTURE_DATA) waiting();
    };
    el.addEventListener("timeupdate", timeUpdate);
    el.addEventListener("loadedmetadata", loaded);
    el.addEventListener("play", playing);
    el.addEventListener("playing", started);
    el.addEventListener("pause", pause);
    el.addEventListener("waiting", waiting);
    el.addEventListener("seeking", clearStall);
    el.addEventListener("ratechange", updateBuffer);
    el.addEventListener("error", error);
    window.addEventListener("pagehide", pageHide);
    document.addEventListener("visibilitychange", hide);
    const isHls = usingLocal ? localFile?.playlist : format === "hls" || /\.m3u8(?:$|[?#/])/i.test(src);
    // Chromium reports "maybe" for HLS without exposing it through MSE, so
    // canPlayType alone would skip hls.js and its buffering, track and relay
    // handling. Only WebKit (Safari, iOS browsers) plays HLS natively.
    const nativeHls = !/chrome|chromium|edg\//i.test(navigator.userAgent) &&
      el.canPlayType("application/vnd.apple.mpegurl") !== "";
    if (isHls && (usingLocal || preferMse || !nativeHls)) {
      void import("hls.js")
        .then(({ default: Hls }) => {
          if (!active) return;
          if (!Hls.isSupported()) {
            if (!usingLocal && nativeHls) el.src = src;
            else error();
            return;
          }
          const { streamId: currentId, episodeLabel: label } = identity.current;
          const viaRelay = new URL(src).origin === location.origin;
          const previous = currentId && !usingLocal && !verifiedStream
            ? streamObservation(currentId, el.playbackRate) : undefined;
          engine = new Hls({
            capLevelToPlayerSize: true,
            startLevel: -1,
            abrEwmaDefaultEstimate: previous?.viaRelay === viaRelay
              ? Math.min(previous.estimate, Hls.DefaultConfig.abrEwmaDefaultEstimateMax) : 500000,
            maxBufferLength: 30,
            backBufferLength: 30,
            lowLatencyMode: false,
          });
          engine.on(Hls.Events.MANIFEST_LOADED, (_, data) => confirmFilter(data.networkDetails));
          engine.on(Hls.Events.LEVEL_LOADED, (_, data) => confirmFilter(data.networkDetails));
          applyBuffer.current = updateBuffer;
          compact.addEventListener("change", updateBuffer);
          updateBuffer();
          engine.on(Hls.Events.LEVEL_SWITCHED, () => {
            recentBitrates.length = 0;
            downloadRatios.length = 0;
            updateBuffer();
          });
          engine.on(Hls.Events.FRAG_BUFFERED, (_, { frag, stats }) => {
            if (!strategyRef.current || live || usingLocal || frag.type !== "main" ||
                typeof frag.sn !== "number" || !(frag.duration > 0) ||
                !(stats.loaded > 0) || !engine) return;
            recentBitrates.push(stats.loaded * 8 / frag.duration);
            if (recentBitrates.length > 5) recentBitrates.shift();
            const { start, first, end } = stats.loading;
            if (end > first && first >= start && stats.loaded >= 16 * 1024) {
              measured = true;
              downloadRatios.push((end - start) / (1000 * frag.duration));
              if (downloadRatios.length > 8) downloadRatios.shift();
              if (currentId && !verifiedStream) rememberStream(currentId, label, {
                estimate: engine.bandwidthEstimate, viaRelay,
                bitrate: Math.max(...recentBitrates), downloadRatios: [...downloadRatios],
                sample: {
                  latencyMs: Math.max(1, Math.round(first - start)),
                  bytesPerSecond: Math.round(stats.loaded * 1000 / (end - first)),
                  width: el.videoWidth || undefined,
                  height: el.videoHeight || undefined,
                },
              });
            }
            updateBuffer();
          });
          bindHlsChoices(el, engine);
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
      clearStall();
      applyBuffer.current = undefined;
      compact.removeEventListener("change", updateBuffer);
      save(true);
      active = false;
      el.removeEventListener("timeupdate", timeUpdate);
      el.removeEventListener("loadedmetadata", loaded);
      el.removeEventListener("play", playing);
      el.removeEventListener("playing", started);
      el.removeEventListener("pause", pause);
      el.removeEventListener("waiting", waiting);
      el.removeEventListener("seeking", clearStall);
      el.removeEventListener("ratechange", updateBuffer);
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
  }, [element, url, relay, forceRelay, attempt, live, format, preferMse, localFile, pendingLocal, usingLocal, verifiedStream]);
  useEffect(() => { applyBuffer.current?.(); }, [strategy]);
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
  // Browsers stop reading a progressive or native HLS source once the
  // metadata arrives under preload=metadata. Lift it while paused so the
  // browser keeps downloading what it will need on resume.
  const preload = live ? "none" : startup || paused ? "auto" : "metadata";
  const childStatus = childUsername ? <ChildPlaybackStatus {...childTime} /> : undefined;
  const adMessage = t("已使用插件跳过视频内置广告", "Plugin skipped ads in this video");
  const showAdStatus = !live && !childUsername && !usingLocal &&
    (reportedAdSkip.current || !!adFilter && /\.m3u8(?:$|[?#/])/i.test(relay ?? url));
  return (
    <div className="media-block" data-local-video={usingLocal || undefined} data-child-playback={!!childUsername || undefined}>
      <ArtMedia onVideo={setElement} togglePlayback={togglePlayback} title={title} cover={cover}
        preload={preload} childStatus={childStatus} live={live} renderTools={renderTools} audioTracks={audioTracks}
        adjacent={adjacent} serverCached={serverCached && !failed && forceRelay !== url}
        localPlayback={{
          cached: !!localFile,
          usingLocal,
          useNetwork: () => useRelay(localFile?.url || url),
        }} />
      {showAdStatus && (
        <div className="cinema-ad-status" role="status" aria-atomic="true">
          <span className="sr-only">{adNoticeVisible && adMessage}</span>
          <span className="cinema-ad-message" aria-hidden="true" data-visible={adNoticeVisible || undefined}>
            <span className="cinema-ad-check"><Check size={12} strokeWidth={2.5} aria-hidden /></span>
            {adMessage}
          </span>
        </div>
      )}
      {failed && (
        <Problem retry={renew ?? (() => retry((n) => n + 1))}>
          {t(
            "当前视频无法播放。请重试或选择其他来源。",
            "Cannot play this stream. Retry or choose another source.",
          )}
        </Problem>
      )}
    </div>
  );
}
