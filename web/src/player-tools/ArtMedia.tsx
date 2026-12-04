import { useEffect, useRef, useState, type ReactNode } from "react";
import Artplayer from "artplayer";
import { createPortal } from "react-dom";
import type { MediaPlayerProps } from "../media";
import { useText } from "../preferences";
import LoadingMascot from "../LoadingMascot";
import { touchPlayback } from "./touchPlayback";

export type ArtControls = {
  art: Artplayer;
  buttons: HTMLDivElement;
  panel: HTMLDivElement;
  loading: HTMLDivElement;
};

// Media owns the transport and saves progress before releasing the video element.
Artplayer.REMOVE_SRC_WHEN_DESTROY = false;
Artplayer.CONTEXTMENU = false;

function keyboardControls(art: Artplayer, t: ReturnType<typeof useText>, togglePlayback: MediaPlayerProps["togglePlayback"]) {
  const { video, controls } = art;
  const play = controls.playAndPause;
  const volume = controls.volume;
  const progress = controls.progress;
  const fullscreen = controls.fullscreen;
  for (const control of [play, volume, fullscreen]) {
    if (!control) continue;
    control.setAttribute("role", "button");
    control.tabIndex = 0;
    art.proxy(control, "keydown", (event) => {
      if (!(event instanceof KeyboardEvent)) return;
      if (event.key !== "Enter" && event.key !== " ") return;
      event.preventDefault();
      if (control === play) togglePlayback(video);
      else if (control === volume) video.muted = !video.muted;
      else control.click();
    });
  }
  function update() {
    play?.setAttribute("aria-label", video.paused ? t("播放", "Play") : t("暂停", "Pause"));
    volume?.setAttribute("aria-label", video.muted ? t("取消静音", "Unmute") : t("静音", "Mute"));
    fullscreen?.setAttribute("aria-label", art.fullscreen ? t("退出全屏", "Exit fullscreen") : t("全屏", "Fullscreen"));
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
      if (!(event instanceof KeyboardEvent)) return;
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
  if (fullscreen) art.on("fullscreen", update);
  update();
}

export default function ArtMedia({ onVideo, togglePlayback, title, cover, preload, childStatus, children }: MediaPlayerProps & {
  children: (controls: ArtControls) => ReactNode;
}) {
  const container = useRef<HTMLDivElement>(null);
  const [controls, setControls] = useState<ArtControls>();
  const t = useText();
  const lang = t("zh-cn", "en");
  const child = !!childStatus;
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
      fullscreen: child,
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
    if (!child) touchPlayback(art, togglePlayback, label);
    const { video, template, controls: artControls } = art;
    art.proxy(template.$player, "click", (event) => {
      if (video.currentSrc && !video.error) return;
      const target = event.target;
      if (!(target instanceof Node) ||
          (target !== video && !template.$state.contains(target) && !artControls.playAndPause?.contains(target))) return;
      event.stopPropagation();
      togglePlayback(video);
    }, { capture: true });
    setControls({ art, buttons, panel, loading });
    onVideo(art.video);
    return () => {
      onVideo(null);
      art.destroy();
    };
  }, [child, lang, onVideo, togglePlayback]);
  useEffect(() => {
    if (!controls || controls.art.isDestroy) return;
    const { video } = controls.art;
    video.setAttribute("aria-label", title);
    video.preload = preload;
    if (cover) video.poster = cover;
    else video.removeAttribute("poster");
  }, [controls, cover, preload, title]);
  return (
    <>
      <div className="art-media" ref={container} onContextMenuCapture={child ? (event) => {
        event.preventDefault();
        event.stopPropagation();
      } : undefined} />
      {controls && createPortal(<LoadingMascot size="large" />, controls.loading)}
      {controls && childStatus && createPortal(childStatus, controls.art.template.$player)}
      {controls && children(controls)}
    </>
  );
}
