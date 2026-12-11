import { useCallback, useState } from "react";
import { ChevronLeft, Download, PanelTop, SkipForward } from "lucide-react";
import { Link, useLocation, useNavigate, useSearchParams } from "react-router-dom";
import { client, query, useApi, type Session } from "../api";
import Media from "../media";
import NasMetadata, { useNasMetadata } from "../NasMetadata";
import PlayerTools from "../PlayerTools";
import { usePluginEnabled, usePlugins } from "../plugins";
import { useText } from "../preferences";
import { Empty, Problem, Waiting } from "../ui";
import { useViewPreferences } from "../viewPreferences";
import { EpisodePicker } from "../player-tools/EpisodePicker";
import { NextEpisodePrompt } from "../player-tools/NextEpisodePrompt";
import { savedValue, storeValue } from "../player-tools/playback";
import PlayerStage from "../player-tools/PlayerStage";
import { useNasError, useNasRead, type Item } from "./api";
import { useNasAudio } from "./useNasAudio";

type Episode = { id: string; name: string; season: number; number: number };
type Playback = { item: Item; series: { id: string; title: string; metadataId: string; episodes: Episode[] } | null };

function BackToNas({ source, parent }: { source: string; parent?: string | null }) {
  const t = useText(), navigate = useNavigate();
  const from: unknown = useLocation().state?.nasFrom;
  const prior = typeof from === "string" && /^\/nas(?:\?[^#]*)?$/.test(from) ? from : undefined;
  return (
    <Link to={prior || query("/nas", { source, parent: parent ?? undefined })} className="back"
      onClick={(event) => {
        if (!prior || !(window.history.state?.idx > 0) || event.button !== 0 ||
            event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        navigate(-1);
      }}>
      <ChevronLeft size={17} aria-hidden />
      {t("返回本地片库", "Back to local library")}
    </Link>
  );
}

function streamUrl(item: Pick<Item, "id" | "sourceId">) {
  return query(`/api/nas/items/${encodeURIComponent(item.id)}/stream`, { source: item.sourceId });
}

function NasMedia({ item, title, poster, autoplay, speed, changeSpeed, onElement, adjacent, onEnd }: {
  item: Item;
  title: string;
  poster?: string;
  autoplay: boolean;
  speed: number;
  changeSpeed: (speed: number) => void;
  onElement: (video: HTMLVideoElement | null) => void;
  adjacent?: (delta: number) => boolean;
  onEnd?: () => void;
}) {
  const { user } = usePlugins();
  const [video, setVideo] = useState<HTMLVideoElement | null>(null);
  const tracks = useNasAudio(item, video);
  const url = streamUrl(item);
  // Media calls this after mounting its video and again on teardown.
  const receive = useCallback((element: HTMLVideoElement | null) => {
    setVideo(element);
    onElement(element);
  }, [onElement]);
  return <Media url={url} title={title} poster={poster} autoplay={autoplay} speed={speed}
    audioTracks={tracks} onElement={receive} adjacent={adjacent} onEnd={onEnd}
    renderTools={(controls, togglePlayback) => (
      <PlayerTools nas account={user} controls={controls} video={controls.art.video}
        source={`nas:${item.sourceId}`} id={item.id} title={title} episode={1} url={url}
        togglePlayback={togglePlayback} speed={speed} changeSpeed={changeSpeed} strategy="auto" systemSaving={false} />
    )} />;
}

function Watch({ playback, owner, changed }: { playback: Playback; owner: boolean; changed: () => void }) {
  const t = useText(), location = useLocation();
  const [params, setParams] = useSearchParams();
  const [autoplay, setAutoplay] = useState<string>();
  const [autoNext, setAutoNext] = useState(() => savedValue("lune.autoNext") !== "false");
  const [stay, setStay] = useState(false);
  const [speed, setSpeed] = useState(() => Number(savedValue("lune.speed")) || 1);
  const [video, setVideo] = useState<HTMLVideoElement | null>(null);
  const views = useViewPreferences();
  const douban = usePluginEnabled("douban-catalog") === true;
  const { item: baseItem, series } = playback;
  const episodes = series?.episodes ?? [];
  const requested = params.get("ep") ?? baseItem.id;
  const index = Math.max(0, episodes.findIndex(({ id }) => id === requested));
  const episode = episodes[index];
  const item = episode && episode.id !== baseItem.id
    ? { ...baseItem, id: episode.id, name: episode.name, displayTitle: undefined, metadata: undefined }
    : baseItem;
  const work = series && series.metadataId !== baseItem.id
    ? { ...baseItem, id: series.metadataId, metadata: undefined }
    : baseItem;
  const { detail, hit } = useNasMetadata(work, douban);
  const title = series?.title || detail.data?.title || item.displayTitle || item.name;
  const compact = views?.views.playerView === "compact";
  const viewLabel = t("简洁播放", "Compact playback");
  const hasNext = index + 1 < episodes.length;
  const advance = hasNext && autoNext && !stay;

  function selectEpisode(n: number) {
    const next = episodes[n - 1];
    if (!series || !next || next.id === item.id) return false;
    setStay(false);
    setAutoplay(next.id);
    setParams({ source: item.sourceId, id: series.id, ep: next.id }, { replace: true, state: location.state });
    return true;
  }

  const seasonLabels = episodes.some(({ season }) => season !== episodes[0]?.season);
  function episodeLabel(episode: Episode) {
    return seasonLabels
      ? t(`第 ${episode.season} 季第 ${episode.number} 集`, `Season ${episode.season}, episode ${episode.number}`)
      : t(`第 ${episode.number} 集`, `Episode ${episode.number}`);
  }
  const label = episode ? episodeLabel(episode) : undefined;
  return (
    <article className="cinema" data-player-view={compact ? "compact" : undefined}>
      <nav className="cinema-nav" aria-label={t("影片操作", "Title actions")}>
        <BackToNas source={item.sourceId} parent={series?.id ?? item.parentId} />
        <div className="cinema-actions">
          <a className="text-action" href={streamUrl(item)} download={item.name}
            aria-label={t("下载原文件", "Download file")} title={t("下载原文件", "Download file")}>
            <Download size={17} aria-hidden />
          </a>
          {views && <button type="button" className="icon-btn cinema-view-button" aria-label={viewLabel}
            aria-pressed={compact} title={viewLabel} disabled={views.disabled}
            onClick={() => views.choose({ setting: "playerView", mode: compact ? "standard" : "compact" })}>
            <PanelTop size={18} aria-hidden />
          </button>}
        </div>
      </nav>
      <PlayerStage title={title} viewModes heading={
        <header className="cinema-heading">
          <div>
            <h1>{title}</h1>
            {label && <div className="cinema-context" aria-live="polite"><strong>{label}</strong></div>}
          </div>
          {hasNext && <button type="button" className="cinema-next" onClick={() => selectEpisode(index + 2)}>
            <SkipForward size={16} fill="currentColor" aria-hidden />
            <span className="cinema-next-label">{t("下一集", "Next episode")}</span>
            <span className="cinema-next-number">{String(episodes[index + 1].number).padStart(2, "0")}</span>
          </button>}
        </header>
      } overlay={advance && <NextEpisodePrompt key={item.id} video={video} next={episodes[index + 1].number}
        play={() => selectEpisode(index + 2)} stay={() => setStay(true)} />}>
        <NasMedia key={item.id} item={item} title={[title, label].filter(Boolean).join(" · ")}
          poster={item.poster || detail.data?.image || hit?.image} autoplay={autoplay === item.id} speed={speed} onElement={setVideo}
          changeSpeed={(value) => { storeValue("lune.speed", String(value)); setSpeed(value); }}
          adjacent={episodes.length > 1 ? Object.assign((delta: number) => selectEpisode(index + 1 + delta), {
            available: { previous: index > 0, next: hasNext },
          }) : undefined}
          onEnd={advance ? () => selectEpisode(index + 2) : undefined} />
      </PlayerStage>
      {episodes.length > 1 && <EpisodePicker count={episodes.length} current={index + 1} choose={selectEpisode} t={t}
        labels={episodes.map((entry) => ({ number: entry.number, name: episodeLabel(entry),
          display: seasonLabels ? `S${entry.season}E${String(entry.number).padStart(2, "0")}` : undefined,
        }))}>
        <label className="cinema-auto">
          <input type="checkbox" checked={autoNext} onChange={(event) => {
            const value = event.target.checked;
            setAutoNext(value);
            setStay(false);
            storeValue("lune.autoNext", String(value));
          }} />
          {t("自动连播", "Autoplay next")}
        </label>
      </EpisodePicker>}
      <NasMetadata item={item} owner={owner} onMatchChanged={changed} />
    </article>
  );
}

export default function NasPlayback() {
  const t = useText(), explain = useNasError();
  const { user } = usePlugins();
  const session = useApi<Session>("/api/session");
  const [params] = useSearchParams();
  const id = params.get("id"), source = params.get("source") || "";
  const metadata = usePluginEnabled("douban-catalog") === true;
  const enabled = usePluginEnabled("nas-library");
  const canonical = id && source ? query(`/api/nas/items/${encodeURIComponent(id)}`, { source }) : "";
  const playback = useNasRead<Playback>("items", enabled === true ? canonical : "", metadata);
  if (enabled === undefined || (enabled && canonical && playback.isPending)) return <Waiting />;
  if (!enabled || !canonical) return <Empty figure="playback" title={t("没有可播放的视频", "No video to play")}
    action={<BackToNas source={source} />} />;
  if (playback.isError) return <><BackToNas source={source} /><Problem retry={playback.refetch}>{explain(playback.error)}</Problem></>;
  if (!playback.data) return null;
  return <Watch key={JSON.stringify([user, source, playback.data.series?.id ?? id])} playback={playback.data}
    owner={session.data?.username === user && session.data.role === "owner"}
    changed={() => void client.invalidateQueries({ queryKey: ["nas-library", user, "items"] })} />;
}
