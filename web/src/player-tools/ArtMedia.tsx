import { useContext, useEffect, useRef, useState, type ReactNode } from "react";
import Artplayer from "artplayer";
import { createPortal } from "react-dom";
import { useText } from "../preferences";
import LoadingMascot from "../LoadingMascot";
import { FullscreenActions, TogglePlayerFullscreen } from "./PlayerStage";
import { AudioTrackControl } from "./AudioTrackControl";
import type { PlayerAudioTracks } from "./mediaChoices";
import PictureInPicture from "./PictureInPicture";
import { ScreenLock } from "./ScreenLock";
import { touchPlayback } from "./touchPlayback";
import { useMediaSession } from "./useMediaSession";
import { changeVolume, playerKeys } from "./playback";
import { playbackAudio } from "./playbackAudio";
import { playbackClock, scrubPlayback } from "./scrubPlayback";
import "./picture-in-picture.css";

export type ArtControls = {
  art: Artplayer;
  buttons: HTMLDivElement;
  panel: HTMLDivElement;
  loading: HTMLDivElement;
};
export type TogglePlayback = (video: HTMLVideoElement, intent?: "play" | "pause") => void;
export type LocalPlaybackInfo = {
  cached: boolean;
  usingLocal: boolean;
  useNetwork: () => void;
};
export type RenderPlayerTools = (
  controls: ArtControls,
  togglePlayback: TogglePlayback,
  local: LocalPlaybackInfo,
) => ReactNode;
/** Episode navigation for keyboard and system controls. */
export type AdjacentEpisode = ((delta: number) => boolean) & {
  available?: { previous: boolean; next: boolean };
};

// Media owns the transport and saves progress before releasing the video element.
Artplayer.REMOVE_SRC_WHEN_DESTROY = false;
Artplayer.CONTEXTMENU = false;
Artplayer.DBCLICK_FULLSCREEN = false;

function keyboardControls(art: Artplayer, t: ReturnType<typeof useText>, togglePlayback: TogglePlayback) {
  const { video, controls } = art;
  const play = controls.playAndPause;
  const volume = controls.volume;
  const progress = controls.progress;
  for (const control of [play, volume]) {
    if (!control) continue;
    control.setAttribute("role", "button");
    control.tabIndex = 0;
    art.proxy(control, "keydown", (event) => {
      if (!(event instanceof KeyboardEvent) || art.isLock) return;
      if (event.key !== "Enter" && event.key !== " ") return;
      event.preventDefault();
      if (control === play) togglePlayback(video);
      else video.muted = !video.muted;
    });
  }
  function update() {
    play?.setAttribute("aria-label", video.paused ? t("播放", "Play") : t("暂停", "Pause"));
    volume?.setAttribute("aria-label", video.muted ? t("取消静音", "Unmute") : t("静音", "Mute"));
    if (progress) {
      const duration = Number.isFinite(video.duration) ? Math.floor(video.duration) : 0;
      progress.tabIndex = duration ? 0 : -1;
      progress.setAttribute("aria-valuemax", String(duration));
      progress.setAttribute("aria-valuenow", String(Math.min(duration, Math.floor(video.currentTime))));
    }
  }
  if (progress) {
    progress.setAttribute("role", "slider");
    progress.setAttribute("aria-label", t("播放进度", "Playback position"));
    progress.setAttribute("aria-valuemin", "0");
    art.proxy(progress, "keydown", (event) => {
      if (!(event instanceof KeyboardEvent) || art.isLock) return;
      const { duration, currentTime } = video;
      if (!Number.isFinite(duration) || !duration) return;
      const step = event.key === "ArrowLeft" || event.key === "ArrowDown" ? -5 : 5;
      if (["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].includes(event.key)) {
        video.currentTime = Math.max(0, Math.min(duration, currentTime + step));
      } else if (event.key === "Home" || event.key === "End") {
        video.currentTime = event.key === "Home" ? 0 : duration;
      } else return;
      event.preventDefault();
    });
  }
  for (const event of ["play", "pause", "volumechange", "durationchange", "timeupdate", "emptied"]) {
    art.proxy(video, event, update);
  }
  update();
}

function volumeWheel(art: Artplayer, t: ReturnType<typeof useText>) {
  const volume = art.controls.volume;
  if (!volume) return;
  const finePointer = matchMedia("(hover: hover) and (pointer: fine)");
  let travel = 0;
  let lastWheel = 0;
  art.proxy(volume, "wheel", (event) => {
    if (!(event instanceof WheelEvent) || !finePointer.matches || art.isLock ||
        event.ctrlKey || event.metaKey || event.altKey || event.shiftKey ||
        !event.deltaY || Math.abs(event.deltaX) > Math.abs(event.deltaY)) return;
    event.preventDefault();
    const direction = Math.sign(event.deltaY);
    if (event.timeStamp - lastWheel > 180 || Math.sign(travel) !== direction) travel = 0;
    lastWheel = event.timeStamp;
    travel += event.deltaMode === WheelEvent.DOM_DELTA_PIXEL ? event.deltaY : direction * 60;
    if (Math.abs(travel) < 60) return;
    travel = 0;
    const percent = changeVolume(art.video, -direction * 5);
    art.notice.show = t(`音量 ${percent}%`, `Volume ${percent}%`);
  }, { passive: false });
}

export default function ArtMedia({ onVideo, togglePlayback, title, cover, preload, childStatus, live, renderTools, audioTracks, adjacent, localPlayback, serverCached }: {
  onVideo: (element: HTMLVideoElement | null) => void;
  togglePlayback: TogglePlayback;
  title: string;
  cover: string;
  preload: "none" | "auto" | "metadata";
  childStatus?: ReactNode;
  live: boolean;
  renderTools?: RenderPlayerTools;
  audioTracks?: PlayerAudioTracks;
  adjacent?: AdjacentEpisode;
  localPlayback: LocalPlaybackInfo;
  serverCached: boolean;
}) {
  const container = useRef<HTMLDivElement>(null);
  const [controls, setControls] = useState<ArtControls>();
  const fullscreen = useContext(FullscreenActions);
  const toggleFullscreen = useContext(TogglePlayerFullscreen);
  const t = useText();
  const lang = t("zh-cn", "en");
  const child = !!childStatus;
  const adjacentRef = useRef(adjacent);
  adjacentRef.current = adjacent;
  const fullscreenRef = useRef(toggleFullscreen);
  fullscreenRef.current = toggleFullscreen;
  useMediaSession(child || live ? undefined : controls?.art.video, title, cover, togglePlayback, adjacent);
  useEffect(() => {
    if (!container.current) return;
    const buttons = document.createElement("div");
    buttons.className = "art-lune-buttons";
    const panel = document.createElement("div");
    panel.className = "art-lune-panel-host";
    const loading = document.createElement("div");
    const art = new Artplayer({
      container: container.current,
      url: "",
      lang,
      volume: 1,
      theme: "var(--focus)",
      hotkey: false,
      mutex: false,
      fastForward: false,
      gesture: false,
      isLive: live,
      icons: { loading },
      moreVideoAttr: { playsInline: true },
      controls: [{ name: "lune", position: "right", index: 10, html: buttons }],
    });
    if (child) {
      art.video.disablePictureInPicture = true;
      art.video.disableRemotePlayback = true;
      art.video.setAttribute("controlslist", "nodownload noremoteplayback");
    }
    // Let Media handle recovery and the signed relay. ArtPlayer does not own the URL.
    art.off("video:error");
    art.on("video:error", () => { art.loading.show = false; });
    art.template.$player.append(panel);
    const label: ReturnType<typeof useText> = (zh, en) => lang === "zh-cn" ? zh : en;
    keyboardControls(art, label, togglePlayback);
    volumeWheel(art, label);
    scrubPlayback(art);
    playbackClock(art, label);
    if (!child && !live) touchPlayback(art, togglePlayback, label, () => {
      const fullscreen = fullscreenRef.current;
      if (!fullscreen) return false;
      fullscreen();
      return true;
    });
    const { video, template, controls: artControls } = art;
    const audioCleanup = child || live ? undefined : playbackAudio(video);
    let pointer = "mouse";
    let clickTimer = 0;
    const clearClick = () => { clearTimeout(clickTimer); clickTimer = 0; };
    function rememberPointer(event: Event) {
      if (event instanceof PointerEvent && event.isTrusted) pointer = event.pointerType;
    }
    function clickPicture(event: Event) {
      if (art.isLock) { event.stopImmediatePropagation(); return; }
      if (!(event instanceof MouseEvent) || !event.isTrusted || !event.detail || event.button !== 0 || pointer !== "mouse" ||
          !video.currentSrc || video.error) return;
      event.stopImmediatePropagation();
      art.controls.show = true;
      const fullscreen = fullscreenRef.current;
      if (!fullscreen) { togglePlayback(video); return; }
      if (clickTimer) {
        clearClick();
        fullscreen();
        return;
      }
      clickTimer = window.setTimeout(() => {
        clearClick();
        if (!art.isLock) togglePlayback(video);
      }, 240);
    }
    for (const surface of [video, template.$state]) {
      art.proxy(surface, "pointerdown", rememberPointer);
      art.proxy(surface, "click", clickPicture, { capture: true });
    }
    art.proxy(template.$player, "click", (event) => {
      const available = !!video.currentSrc && !video.error;
      const target = event.target;
      if (!(target instanceof Node)) return;
      const playButton = artControls.playAndPause?.contains(target);
      if (!playButton && (available || (target !== video && !template.$state.contains(target)))) return;
      event.stopPropagation();
      clearClick();
      if (!art.isLock) togglePlayback(video);
    }, { capture: true });
    art.proxy(video, "emptied", clearClick);
    art.on("lock", clearClick);
    setControls({ art, buttons, panel, loading });
    onVideo(art.video);
    return () => {
      clearClick();
      audioCleanup?.();
      onVideo(null);
      art.destroy();
    };
  }, [child, lang, live, onVideo, togglePlayback]);
  useEffect(() => {
    if (!controls || controls.art.isDestroy) return;
    const { video } = controls.art;
    video.setAttribute("aria-label", title);
    video.preload = preload;
    if (cover) video.poster = cover;
    else video.removeAttribute("poster");
  }, [controls, cover, preload, title]);
  const cacheDescription = t("当前视频已完整缓存到服务器", "This video is fully cached on the server");
  useEffect(() => {
    if (!controls || controls.art.isDestroy) return;
    const progress = controls.art.controls.progress;
    if (serverCached) progress?.setAttribute("aria-description", cacheDescription);
    else progress?.removeAttribute("aria-description");
  }, [controls, serverCached, cacheDescription]);
  useEffect(() => {
    if (!controls || controls.art.isDestroy) return;
    const { art } = controls;
    const label: ReturnType<typeof useText> = (zh, en) =>
      lang === "zh-cn" ? zh : en;
    return playerKeys(art.video, togglePlayback, {
      adjacent: (delta) => adjacentRef.current?.(delta) ?? false,
      fullscreen: toggleFullscreen ?? undefined,
      notice: (text) => { art.notice.show = text; },
      locked: () => art.isLock,
      t: label,
    });
  }, [controls, lang, toggleFullscreen, togglePlayback]);
  return (
    <>
      <div className="art-media" ref={container} data-server-cached={serverCached || undefined} onContextMenuCapture={child ? (event) => {
        event.preventDefault();
        event.stopPropagation();
      } : undefined} />
      {controls && createPortal(<LoadingMascot size="large" />, controls.loading)}
      {controls && childStatus && createPortal(childStatus, controls.art.template.$player)}
      {controls && !child && !live && <ScreenLock art={controls.art} />}
      {controls && createPortal(<>
        <AudioTrackControl controls={controls} fallback={audioTracks} />
        {renderTools?.(controls, togglePlayback, localPlayback)}
        {!child && !live && <PictureInPicture art={controls.art} />}
        {fullscreen}
      </>, controls.buttons)}
    </>
  );
}
