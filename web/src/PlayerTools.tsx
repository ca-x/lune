import { useCallback, useEffect, useId, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Bookmark, Clapperboard, Download, Gauge, MessageSquareText, Pin, Settings2, X } from "lucide-react";
import { useQuery } from "@tanstack/react-query";
import { api } from "./api";
import { useText } from "./preferences";
import type { ArtControls } from "./player-tools/ArtMedia";
import { DanmuPanel } from "./player-tools/DanmuPanel";
import { SkipPanel } from "./player-tools/SkipPanel";
import { OfflinePanel } from "./player-tools/OfflinePanel";
import { PlaybackPanel } from "./player-tools/PlaybackPanel";
import { BookmarkPanel } from "./player-tools/BookmarkPanel";
import { savedValue, storeValue } from "./player-tools/playback";
import type { BufferStatus, StreamStrategy } from "./player-tools/streamPolicy";
import "./player-tools/tools.css";

export type PlayerToolsProps = {
  video: HTMLVideoElement | null;
  source: string;
  id: string;
  title: string;
  episode: number;
  url: string;
  episodes?: string[];
  episodeTitles?: string[];
  mirror?: {
    url: string;
    playbackAvailable: boolean;
    enabled: boolean;
    setEnabled: (value: boolean) => void;
    reset?: () => void;
  };
};
export type Text = (zh: string, en: string) => string;
type SettingsPage = "playback" | "skip" | "bookmarks" | "offline" | "danmu";
type Props = PlayerToolsProps & {
  account: string;
  nas?: boolean;
  controls: ArtControls;
  bookmarkEpisode?: string;
  togglePlayback: (video: HTMLVideoElement) => void;
  speed: number;
  strategy: StreamStrategy;
  systemSaving: boolean;
  bufferStatus?: BufferStatus;
  changeSpeed: (value: number) => void;
};

export default function PlayerTools({ account, nas = false, controls, bookmarkEpisode, speed, changeSpeed, togglePlayback,
  strategy, systemSaving, bufferStatus, ...props }: Props) {
  const t = useText();
  const id = useId();
  const [open, setOpen] = useState<SettingsPage>();
  const [pinned, setPinned] = useState(() => savedValue("lune.autoHidePlayerTools") === "false");
  const capabilitiesPath = "/api/player-tools/capabilities";
  const capabilities = useQuery({
    queryKey: [capabilitiesPath],
    queryFn: ({ signal }) => api<{ danmu: boolean; download: boolean }>(capabilitiesPath, { signal }),
    enabled: !nas,
    refetchOnWindowFocus: "always",
    refetchOnMount: "always",
  });
  const lastTrigger = useRef<HTMLButtonElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const content = useRef<HTMLDivElement>(null);
  const danmuEnabled = !nas && capabilities.data?.danmu === true;
  const downloadEnabled = !nas && capabilities.data?.download === true;
  const panelOpen = open !== undefined && (open !== "danmu" || danmuEnabled) && (open !== "offline" || downloadEnabled);
  const close = useCallback(() => {
    setOpen(undefined);
    lastTrigger.current?.focus({ preventScroll: true });
  }, []);
  useEffect(() => {
    controls.art.template.$player.toggleAttribute("data-pinned", pinned);
  }, [controls, pinned]);
  useEffect(() => {
    controls.art.template.$player.toggleAttribute("data-settings-open", panelOpen);
    if (!panelOpen) return;
    heading.current?.focus({ preventScroll: true });
    function outside(event: PointerEvent) {
      if (event.target instanceof Node && !controls.panel.contains(event.target) && !controls.buttons.contains(event.target)) {
        setOpen(undefined);
      }
    }
    function escape(event: KeyboardEvent) {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      const dialog = event.target instanceof Element && event.target.closest('dialog, [role="dialog"]');
      if (dialog && !dialog.contains(controls.panel)) {
        setOpen(undefined);
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      close();
    }
    const audioOpened = () => setOpen(undefined);
    controls.art.template.$player.addEventListener("lune-audio-open", audioOpened);
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("keydown", escape, true);
    return () => {
      controls.art.template.$player.removeEventListener("lune-audio-open", audioOpened);
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("keydown", escape, true);
    };
  }, [controls, panelOpen, close]);
  function toggle(page: SettingsPage, button: HTMLButtonElement) {
    lastTrigger.current = button;
    if (open === page) close();
    else setOpen(page);
  }
  const togglePin = () => {
    setPinned(!pinned);
    storeValue("lune.autoHidePlayerTools", String(pinned));
  };
  const nav: { id: SettingsPage; label: string; short: string; Icon: typeof Gauge }[] = [
    { id: "playback", label: t("播放与缓冲", "Playback and buffering"), short: t("播放设置", "Playback"), Icon: Gauge },
    ...(!nas ? [{ id: "skip" as const, label: t("片头片尾", "Intro & outro"), short: t("片头片尾", "Skip"), Icon: Clapperboard }] : []),
    { id: "bookmarks", label: t("时间书签", "Playback bookmarks"), short: t("书签", "Bookmarks"), Icon: Bookmark },
    ...(downloadEnabled ? [{ id: "offline" as const, label: t("视频下载", "Video downloads"), short: t("下载", "Downloads"), Icon: Download }] : []),
    ...(danmuEnabled ? [{ id: "danmu" as const, label: t("弹幕", "Danmu"), short: t("弹幕", "Comments"), Icon: MessageSquareText }] : []),
  ];
  const settingsLabel = t("播放器设置", "Player settings");
  const bookmarkKey = `lune.playbackBookmarks:${JSON.stringify([account, props.source, props.id, bookmarkEpisode ?? props.episode])}`;
  const pinLabel = t("始终显示控制栏", "Always show controls");
  useEffect(() => {
    if (open !== undefined && !panelOpen) close();
  }, [close, open, panelOpen]);
  useEffect(() => {
    if (content.current) content.current.scrollTop = 0;
    if (open) controls.panel.querySelector<HTMLElement>('.art-lune-settings-nav [aria-pressed="true"]')?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [controls, open]);
  return (
    <>
      <div className="art-lune-tool-shortcuts" role="group" aria-label={t("播放工具", "Playback tools")}>
        {nav.filter(({ id: page }) => page !== "bookmarks").map(({ id: page, label, Icon }) => (
          <button key={page} type="button" title={label} aria-label={label}
            aria-expanded={open === page} aria-controls={id}
            onClick={(event) => toggle(page, event.currentTarget)}>
            {page === "playback" ? <Settings2 size={19} aria-hidden /> : <Icon size={18} aria-hidden />}
          </button>
        ))}
      </div>
      <button type="button" className="art-lune-compact-settings" title={settingsLabel} aria-label={settingsLabel}
        aria-expanded={panelOpen} aria-controls={id}
        onClick={(event) => panelOpen ? close() : toggle("playback", event.currentTarget)}>
        <Settings2 size={18} aria-hidden />
      </button>
      {createPortal(
        <section className="art-lune-panel player-tools" hidden={!panelOpen} id={id} aria-labelledby={`${id}-title`}
          onClick={(event) => event.stopPropagation()}>
          <div className="art-lune-panel-header">
            <h2 id={`${id}-title`} ref={heading} tabIndex={-1} className="sr-only">
              {nav.find((item) => item.id === open)?.label ?? settingsLabel}
            </h2>
            <div className="art-lune-settings-nav" role="group" aria-label={settingsLabel}>
              {nav.map(({ id: page, short, label, Icon }) => (
                <button key={page} type="button" title={label} aria-pressed={open === page} onClick={() => setOpen(page)}>
                  <Icon size={16} aria-hidden />
                  <span>{short}</span>
                </button>
              ))}
            </div>
            <button className="art-lune-panel-pin" type="button" aria-pressed={pinned} title={pinLabel} aria-label={pinLabel} onClick={togglePin}>
              <Pin size={17} aria-hidden />
            </button>
            <button type="button" title={t("关闭设置", "Close settings")} aria-label={t("关闭设置", "Close settings")} onClick={close}>
              <X size={17} aria-hidden />
            </button>
          </div>
          <div className="art-lune-panel-content" ref={content}>
            <PlaybackPanel {...props} nas={nas} account={account} strategy={strategy} systemSaving={systemSaving}
              bufferStatus={bufferStatus} t={t} open={open === "playback"}
              general={open === "playback" && (
                <div className="pt-speed" role="group" aria-label={t("播放速度", "Playback speed")}>
                  <h3 className="pt-group-title">{t("播放速度", "Playback speed")}</h3>
                  <div className="pt-speed-options">
                    {[0.5, 0.75, 1, 1.25, 1.5, 1.75, 2].map(rate => (
                      <button key={rate} type="button" aria-pressed={speed === rate} onClick={() => changeSpeed(rate)}>{rate}×</button>
                    ))}
                  </div>
                </div>
              )} />
            {!nas && <SkipPanel {...props} t={t} art={controls.art} open={open === "skip"} />}
            {open === "bookmarks" && <BookmarkPanel key={bookmarkKey} storageKey={bookmarkKey} video={props.video} t={t} onJump={close} />}
            {danmuEnabled && <DanmuPanel key={account} {...props} account={account} t={t} art={controls.art} open={open === "danmu"} />}
            {downloadEnabled && <OfflinePanel key={JSON.stringify([account, props.source, props.id, props.episodes?.length])}
              {...props} account={account} t={t} open={open === "offline"} />}
          </div>
        </section>, controls.panel,
      )}
    </>
  );
}
