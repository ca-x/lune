import { useCallback, useEffect, useId, useRef, useState, type Ref } from "react";
import { createPortal } from "react-dom";
import { Maximize, MessageSquareText, Minimize, Monitor, Settings2, X } from "lucide-react";
import { useApi } from "./api";
import { useText } from "./preferences";
import { usePluginEnabled } from "./plugins";
import type { ArtControls } from "./player-tools/ArtMedia";
import { DanmuPanel } from "./player-tools/DanmuPanel";
import { SkipPanel } from "./player-tools/SkipPanel";
import { OfflinePanel } from "./player-tools/OfflinePanel";
import { PlaybackPanel } from "./player-tools/PlaybackPanel";
import { savedValue, storeValue } from "./player-tools/playback";
import "./player-tools/tools.css";

export type PlayerToolsProps = {
  video: HTMLVideoElement | null;
  source: string;
  id: string;
  title: string;
  episode: number;
  url: string;
  mirror?: {
    url: string;
    playbackAvailable: boolean;
    enabled: boolean;
    setEnabled: (value: boolean) => void;
    reset?: () => void;
  };
};
export type Text = (zh: string, en: string) => string;
type SettingsPage = "playback" | "skip" | "offline" | "danmu";
type Props = PlayerToolsProps & {
  account: string;
  controls: ArtControls;
  togglePlayback: (video: HTMLVideoElement) => void;
  webToggle: Ref<HTMLButtonElement>;
  webFullscreen: boolean;
  nativeFullscreen: boolean;
  changeWebFullscreen: () => void;
  changeNativeFullscreen: () => void;
  speed: number;
  changeSpeed: (value: number) => void;
};

export default function PlayerTools({
  account, controls, webToggle, webFullscreen, nativeFullscreen, changeWebFullscreen,
  changeNativeFullscreen, speed, changeSpeed, togglePlayback, ...props
}: Props) {
  const t = useText();
  const id = useId();
  const [open, setOpen] = useState<SettingsPage>();
  const [pinned, setPinned] = useState(() => savedValue("lune.autoHidePlayerTools") === "false");
  const capabilities = useApi<{ danmu: boolean; download: boolean }>("/api/player-tools/capabilities");
  const serverDownload = usePluginEnabled("server-video-download") === true;
  const lastTrigger = useRef<HTMLButtonElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const panelOpen = open !== undefined;
  const close = useCallback(() => {
    setOpen(undefined);
    lastTrigger.current?.focus();
  }, []);
  useEffect(() => {
    controls.art.template.$player.toggleAttribute("data-pinned", pinned);
  }, [controls, pinned]);
  useEffect(() => {
    controls.art.template.$player.toggleAttribute("data-settings-open", panelOpen);
    if (!panelOpen) return;
    heading.current?.focus();
    function outside(event: PointerEvent) {
      if (event.target instanceof Node && !controls.panel.contains(event.target) && !controls.buttons.contains(event.target)) {
        setOpen(undefined);
      }
    }
    function escape(event: KeyboardEvent) {
      if (event.key === "Escape" && !event.defaultPrevented) {
        event.preventDefault();
        event.stopPropagation();
        close();
      }
    }
    document.addEventListener("pointerdown", outside);
    document.addEventListener("keydown", escape, true);
    return () => {
      document.removeEventListener("pointerdown", outside);
      document.removeEventListener("keydown", escape, true);
    };
  }, [controls, panelOpen, close]);
  function toggle(page: SettingsPage, button: HTMLButtonElement) {
    lastTrigger.current = button;
    if (open === page) close();
    else setOpen(page);
  }
  const nav: { id: SettingsPage; label: string }[] = [
    { id: "playback", label: t("播放", "Playback") },
    { id: "skip", label: t("片头片尾", "Intro & outro") },
    ...(capabilities.data?.download ? [{ id: "offline" as const, label: t("视频下载", "Video downloads") }] : []),
  ];
  const danmuEnabled = capabilities.data?.danmu === true;
  const showFullscreen = document.fullscreenEnabled || props.video && "webkitEnterFullscreen" in props.video;
  return (
    <>
      {createPortal(<>
        {danmuEnabled && (
          <button type="button" title={t("弹幕", "Danmu")} aria-label={t("弹幕", "Danmu")} aria-expanded={open === "danmu"}
            aria-controls={id} onClick={(event) => toggle("danmu", event.currentTarget)}>
            <MessageSquareText size={18} aria-hidden />
          </button>
        )}
        <button type="button" title={t("播放器设置", "Player settings")} aria-label={t("播放器设置", "Player settings")}
          aria-expanded={!!open && open !== "danmu"} aria-controls={id}
          onClick={(event) => {
            if (open && open !== "danmu") close();
            else toggle("playback", event.currentTarget);
          }}>
          <Settings2 size={18} aria-hidden />
        </button>
        <button type="button" ref={webToggle} aria-pressed={webFullscreen} aria-label={t("网页全屏", "Web fullscreen")}
          title={t("网页全屏", "Web fullscreen")} onClick={changeWebFullscreen}>
          <Monitor size={18} aria-hidden />
        </button>
        {showFullscreen && (
          <button type="button" aria-pressed={nativeFullscreen} aria-label={t("全屏", "Fullscreen")}
            title={t("全屏", "Fullscreen")} onClick={changeNativeFullscreen}>
            {nativeFullscreen ? <Minimize size={18} aria-hidden /> : <Maximize size={18} aria-hidden />}
          </button>
        )}
      </>, controls.buttons)}
      {createPortal(
        <section className="art-lune-panel player-tools" hidden={!panelOpen} id={id} aria-labelledby={`${id}-title`}
          onClick={(event) => event.stopPropagation()}>
          <div className="art-lune-panel-header">
            <h2 id={`${id}-title`} ref={heading} tabIndex={-1}>
              {open === "danmu" ? t("弹幕", "Danmu") : t("播放器设置", "Player settings")}
            </h2>
            <button type="button" aria-label={t("关闭设置", "Close settings")} onClick={close}>
              <X size={17} aria-hidden />
            </button>
          </div>
          {open && open !== "danmu" && (
            <div className="art-lune-settings-nav" role="group" aria-label={t("设置分类", "Settings sections")}>
              {nav.map(({ id, label }) => (
                <button key={id} type="button" aria-pressed={open === id} onClick={() => setOpen(id)}>{label}</button>
              ))}
            </div>
          )}
          {open === "playback" && (
            <div className="art-lune-preferences">
              <label>
                {t("播放速度", "Playback speed")}
                <select value={speed} onChange={(event) => changeSpeed(Number(event.target.value))}>
                  {[0.5, 0.75, 1, 1.25, 1.5, 1.75, 2].map((s) => <option key={s} value={s}>{s}×</option>)}
                </select>
              </label>
              <label className="pt-check">
                <input type="checkbox" checked={pinned} onChange={(event) => {
                  setPinned(event.target.checked);
                  storeValue("lune.autoHidePlayerTools", String(!event.target.checked));
                }} />
                {t("固定播放控件", "Keep controls visible")}
              </label>
            </div>
          )}
          <PlaybackPanel {...props} t={t} open={open === "playback"} togglePlayback={togglePlayback} />
          <SkipPanel {...props} t={t} open={open === "skip"} />
          {danmuEnabled && <DanmuPanel key={account} {...props} account={account} t={t} art={controls.art} open={open === "danmu"} />}
          {capabilities.data?.download && <OfflinePanel key={JSON.stringify([props.url, props.mirror?.url])}
            {...props} account={account} t={t} open={open === "offline"} serverDownload={serverDownload} />}
        </section>, controls.panel,
      )}
    </>
  );
}
