import { useId, useState } from "react";
import {
  ChevronDown,
  Download,
  FastForward,
  MessageSquareText,
  SlidersHorizontal,
} from "lucide-react";
import { useApi } from "./api";
import { useLang } from "./preferences";
import { DanmuPanel } from "./player-tools/DanmuPanel";
import { SkipPanel } from "./player-tools/SkipPanel";
import { OfflinePanel } from "./player-tools/OfflinePanel";
import { PlaybackPanel } from "./player-tools/PlaybackPanel";
import "./player-tools/tools.css";

export type PlayerToolsProps = {
  video: HTMLVideoElement | null;
  source: string;
  id: string;
  title: string;
  episode: number;
  url: string;
  mirror?: { enabled: boolean; setEnabled: (value: boolean) => void };
};
export type Text = (zh: string, en: string) => string;
function EpisodeTools(props: PlayerToolsProps) {
  const lang = useLang(),
    t: Text = (zh, en) => (lang === "zh" ? zh : en);
  const [open, setOpen] = useState("");
  const id = useId();
  const capabilities = useApi<{ danmu: boolean; download: boolean }>(
    "/api/player-tools/capabilities",
    open === "offline" || open === "danmu",
  );
  const tools = [
    {
      key: "playback",
      name: t("播放控制", "Playback"),
      short: t("控制", "Playback"),
      icon: SlidersHorizontal,
    },
    {
      key: "danmu",
      name: t("弹幕", "Danmu"),
      short: t("弹幕", "Danmu"),
      icon: MessageSquareText,
    },
    {
      key: "skip",
      name: t("跳过片头片尾", "Skip intro & outro"),
      short: t("跳过", "Skip"),
      icon: FastForward,
    },
    {
      key: "offline",
      name: t("离线保存", "Save offline"),
      short: t("离线", "Offline"),
      icon: Download,
    },
  ];
  const unavailable = capabilities.isError ? (
    <p className="pt-body" role="status">
      {t("未能读取站点设置。", "Could not load site settings.")}{" "}
      <button onClick={() => void capabilities.refetch()}>
        {t("重试", "Retry")}
      </button>
    </p>
  ) : (
    <p className="pt-body" role="status">
      {t("正在读取设置…", "Loading settings…")}
    </p>
  );
  return (
    <section
      className="player-tools"
      aria-label={t("播放工具", "Player tools")}
    >
      <div className="pt-bar">
        {tools.map(({ key, name, short, icon: Icon }) => (
          <button
            key={key}
            type="button"
            id={`${id}-${key}-button`}
            aria-label={name}
            aria-controls={`${id}-${key}`}
            aria-expanded={open === key}
            onClick={() => setOpen(open === key ? "" : key)}
          >
            <Icon size={17} aria-hidden="true" />
            <span className="pt-label">{name}</span>
            <span className="pt-short">{short}</span>
            <ChevronDown className="pt-chevron" size={13} aria-hidden="true" />
          </button>
        ))}
      </div>
      <div
        id={`${id}-playback`}
        hidden={open !== "playback"}
        aria-labelledby={`${id}-playback-button`}
      >
        <PlaybackPanel {...props} t={t} open={open === "playback"} />
      </div>
      <div
        id={`${id}-skip`}
        hidden={open !== "skip"}
        aria-labelledby={`${id}-skip-button`}
      >
        <SkipPanel {...props} t={t} open={open === "skip"} />
      </div>
      <div
        id={`${id}-danmu`}
        hidden={open !== "danmu"}
        aria-labelledby={`${id}-danmu-button`}
      >
        {capabilities.data?.danmu ? (
          <DanmuPanel {...props} t={t} open={open === "danmu"} />
        ) : (
          open === "danmu" &&
          (capabilities.data ? (
            <p className="pt-body">
              {t(
                "本站尚未启用弹幕服务。",
                "The comment service is disabled for this site.",
              )}
            </p>
          ) : (
            unavailable
          ))
        )}
      </div>
      <div
        id={`${id}-offline`}
        hidden={open !== "offline"}
        aria-labelledby={`${id}-offline-button`}
      >
        {capabilities.data?.download ? (
          <OfflinePanel {...props} t={t} open={open === "offline"} />
        ) : (
          open === "offline" &&
          (capabilities.data ? (
            <p className="pt-body">
              {t(
                "本站已关闭离线保存。",
                "Offline saving is disabled for this site.",
              )}
            </p>
          ) : (
            unavailable
          ))
        )}
      </div>
    </section>
  );
}
export default function PlayerTools(props: PlayerToolsProps) {
  return (
    <EpisodeTools
      key={JSON.stringify([props.source, props.id, props.episode, props.url])}
      {...props}
    />
  );
}
