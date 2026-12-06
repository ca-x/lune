import { useCallback, useEffect, useId, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Clapperboard, Download, Gauge, MessageSquareText, MoreHorizontal, Pin, X } from "lucide-react";
import { useQuery } from "@tanstack/react-query";
import { api } from "./api";
import { useText } from "./preferences";
import { usePluginEnabled } from "./plugins";
import type { ArtControls } from "./player-tools/ArtMedia";
import { DanmuPanel } from "./player-tools/DanmuPanel";
import { SkipPanel } from "./player-tools/SkipPanel";
import { OfflinePanel } from "./player-tools/OfflinePanel";
import { PlaybackPanel } from "./player-tools/PlaybackPanel";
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
  speed: number;
  strategy: StreamStrategy;
  systemSaving: boolean;
  bufferStatus?: BufferStatus;
  changeSpeed: (value: number) => void;
};

export default function PlayerTools({ account, controls, speed, changeSpeed, togglePlayback,
  strategy, systemSaving, bufferStatus, ...props }: Props) {
  const t = useText();
  const id = useId();
  const [open, setOpen] = useState<SettingsPage>();
  const [pinned, setPinned] = useState(() => savedValue("lune.autoHidePlayerTools") === "false");
  const [moreOpen, setMoreOpen] = useState(false);
  const capabilitiesPath = "/api/player-tools/capabilities";
  const capabilities = useQuery({
    queryKey: [capabilitiesPath],
    queryFn: ({ signal }) => api<{ danmu: boolean; download: boolean }>(capabilitiesPath, { signal }),
    refetchOnWindowFocus: "always",
    refetchOnMount: "always",
  });
  const serverDownload = usePluginEnabled("server-video-download") === true;
  const lastTrigger = useRef<HTMLButtonElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const danmuEnabled = capabilities.data?.danmu === true;
  const panelOpen = open !== undefined && (open !== "danmu" || danmuEnabled);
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
    setMoreOpen(false);
    if (open === page) close();
    else setOpen(page);
  }
  const togglePin = () => {
    setPinned(!pinned);
    storeValue("lune.autoHidePlayerTools", String(pinned));
  };
  const nav: { id: SettingsPage; label: string; Icon: typeof Gauge }[] = [
    { id: "playback", label: t("播放与缓冲", "Playback and buffering"), Icon: Gauge },
    { id: "skip", label: t("片头片尾", "Intro & outro"), Icon: Clapperboard },
    ...(capabilities.data?.download ? [{ id: "offline" as const, label: t("视频下载", "Video downloads"), Icon: Download }] : []),
  ];
  const pageLabel = (page?: SettingsPage) =>
    page === "danmu" ? t("弹幕", "Danmu") : nav.find((item) => item.id === page)?.label ?? t("播放器设置", "Player settings");
  useEffect(() => {
    if (open === "danmu" && !danmuEnabled) setOpen(undefined);
  }, [danmuEnabled, open]);
  return (
    <>
        {nav.map(({ id: page, label, Icon }) => (
          <button key={page} type="button" title={label} aria-label={label}
            aria-expanded={open === page} aria-controls={id}
            onClick={(event) => toggle(page, event.currentTarget)}>
            <Icon size={18} aria-hidden="true" />
          </button>
        ))}
        <button type="button" className="pt-more" aria-label={t("更多播放设置", "More playback options")}
          title={t("更多播放设置", "More playback options")} aria-expanded={moreOpen} aria-haspopup="menu"
          onClick={(event) => {
            lastTrigger.current = event.currentTarget;
            setMoreOpen((value) => !value);
          }}>
          <MoreHorizontal size={18} aria-hidden="true" />
        </button>
        {moreOpen && (
          <div className="pt-more-menu" role="menu" aria-label={t("更多播放设置", "More playback options")}>
            <button type="button" role="menuitemcheckbox" aria-checked={pinned} onClick={togglePin}>
              <Pin size={16} aria-hidden="true" />{t("固定播放控件", "Keep controls visible")}
            </button>
            {danmuEnabled && (
              <button type="button" role="menuitemcheckbox" aria-checked={open === "danmu"}
                onClick={(event) => toggle("danmu", event.currentTarget)}>
                <MessageSquareText size={16} aria-hidden="true" />{t("弹幕", "Danmu")}
              </button>
            )}
          </div>
        )}
      {createPortal(
        <section className="art-lune-panel player-tools" hidden={!panelOpen} id={id} aria-labelledby={`${id}-title`}
          onClick={(event) => event.stopPropagation()}>
          <div className="art-lune-panel-header">
            <h2 id={`${id}-title`} ref={heading} tabIndex={-1}>
              {pageLabel(open)}
            </h2>
            <button type="button" aria-label={t("关闭设置", "Close settings")} onClick={close}>
              <X size={17} aria-hidden />
            </button>
          </div>
          <PlaybackPanel {...props} account={account} strategy={strategy} systemSaving={systemSaving}
            bufferStatus={bufferStatus} t={t} open={open === "playback"}
            general={open === "playback" && (
              <div className="pt-fields pt-fields-row">
                <label>
                  {t("播放速度", "Playback speed")}
                  <select value={speed} onChange={(event) => changeSpeed(Number(event.target.value))}>
                    {[0.5, 0.75, 1, 1.25, 1.5, 1.75, 2].map((s) => <option key={s} value={s}>{s}×</option>)}
                  </select>
                </label>
              </div>
            )} />
          <SkipPanel {...props} t={t} open={open === "skip"} />
          {danmuEnabled && <DanmuPanel key={account} {...props} account={account} t={t} art={controls.art} open={open === "danmu"} />}
          {capabilities.data?.download && <OfflinePanel key={JSON.stringify([props.url, props.mirror?.url])}
            {...props} account={account} t={t} open={open === "offline"} serverDownload={serverDownload} />}
        </section>, controls.panel,
      )}
    </>
  );
}
