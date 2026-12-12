import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import {
  Link,
  useLocation,
  useNavigate,
  useSearchParams,
} from "react-router-dom";
import {
  Bell,
  BellRing,
  Bookmark,
  BookmarkCheck,
  ChevronLeft,
  PanelTop,
  SkipForward,
  UsersRound,
} from "lucide-react";
import {
  api,
  client,
  message,
  post,
  query,
  useApi,
  deleteMedia,
  versionPath,
  type MediaVersion,
  type Film,
  type Saved,
  type Session,
  type Site,
  type Source,
} from "./api";
import { remember, unsent } from "./progress";
import { useChildContent } from "./childContent";
import { usePlaybackPoster } from "./catalogPosters";
import { Button, Empty, Problem, Waiting } from "./ui";
import { useEnabledSourceKeys, usePluginEnabled, usePlugins } from "./plugins";
import { cachedMediaUrl, canPlayCache, type CacheJob, matchesCacheAdFilter, useCacheAdFilter, usePlaybackCache, usePlaybackJobs } from "./player-tools/videoCache";
import { matchesCachedEpisode } from "./cacheAffinity";
import { markSourceFailed, markSourceHealthy } from "./player-tools/sourceHealth";
import { useText } from "./preferences";
import { useViewPreferences } from "./viewPreferences";
import Media from "./media";
import PlayerTools from "./PlayerTools";
import { signedRelayUrl, useMirrorSupport } from "./smartSources";
import { useEpisodeMirror, useStreamStrategy } from "./player-tools/parallel";
import type { BufferStatus } from "./player-tools/streamPolicy";
import { storeValue } from "./player-tools/playback";
import PlayerStage from "./player-tools/PlayerStage";
import { NextEpisodePrompt } from "./player-tools/NextEpisodePrompt";
import { localVideoKey } from "./player-tools/localVideo";
import AggregatePlayer, {
  type PlaybackSelection,
} from "./AggregatePlayer";
import { episodeIdentity, type PlaybackPosition } from "./sourceEpisodes";
import { CachedSourceSuggestion } from "./CachedSourceSuggestion";
import { SwitchSource } from "./SourceChoice";
import { EpisodePicker, episodeName } from "./player-tools/EpisodePicker";
import { personPagePath, type PersonRole } from "./personCredits";
import { useSeriesFollow } from "./Tracking";

function searchReturnPath(value: unknown) {
  if (
    typeof value !== "string" ||
    !value.startsWith("/search?") ||
    /[\s\\#\u0000-\u001f]/u.test(value)
  )
    return undefined;
  const url = new URL(value, window.location.origin);
  return url.origin === window.location.origin &&
    url.pathname === "/search" &&
    url.search
    ? value
    : undefined;
}

function PlayerBackLink({ child = false }: { child?: boolean }) {
  const t = useText(),
    navigate = useNavigate();
  const origin = useLocation().state?.searchFrom;
  const searchFrom = child ? undefined : searchReturnPath(origin);
  return (
    <Link
      to={child ? "/kids" : searchFrom || "/"}
      className="back"
      onClick={(event) => {
        if (
          searchFrom &&
          window.history.state?.idx > 0 &&
          event.button === 0 &&
          !event.ctrlKey &&
          !event.metaKey &&
          !event.shiftKey &&
          !event.altKey
        ) {
          event.preventDefault();
          navigate(-1);
        }
      }}
    >
      <ChevronLeft size={17} aria-hidden="true" />
      {searchFrom ? t("返回搜索", "Back to search") : t("片库", "Library")}
    </Link>
  );
}

function WatchTogether({ film, episode }: { film: Film; episode: number }) {
  const t = useText();
  if (!usePluginEnabled("watch-together")) return null;
  return (
    <Link
      className="text-action"
      aria-label={t("一起看", "Watch together")}
      to={query("/watch-room", {
        media: new URL(query("/play", { source: film.source, id: film.id, episode }), location.origin).href,
        title: film.title,
      })}
    >
      <UsersRound size={16} aria-hidden="true" />
      <span className="cinema-action-label">{t("一起看", "Watch together")}</span>
    </Link>
  );
}

function numberParam(value: string | null) {
  const n = Number(value);
  return value?.trim() && Number.isFinite(n) && n >= 0 ? n : undefined;
}

/** Split a CMS credit list and open each person's own credit page. */
function CreditLinks({ value, role, t }: {
  value: string;
  role: PersonRole;
  t: (zh: string, en: string) => string;
}) {
  const names = value
    .split(/[\/,、|;]+/)
    .map((name) => name.trim())
    .filter((name) => name && name !== "unknown")
    .slice(0, 12);
  if (!names.length) return null;
  return (
    <span className="cinema-credit-list">
      {names.map((name) => (
        <Link key={name} to={personPagePath(name, role)}>
          {name}
          <span className="sr-only">{t(`搜索 ${name}`, `Search for ${name}`)}</span>
        </Link>
      ))}
    </span>
  );
}
function explicitEpisode(params: URLSearchParams) {
  const episode = numberParam(params.get("episode"));
  if (episode && Number.isSafeInteger(episode)) return episode;
  const index = numberParam(params.get("index"));
  return index !== undefined && Number.isSafeInteger(index)
    ? index + 1
    : undefined;
}
function explicitTime(params: URLSearchParams) {
  return numberParam(params.get("t")) ?? numberParam(params.get("time"));
}
function Watch({
  film,
  record,
  initial,
  user,
  revision,
  startup,
  matches,
  target,
  paused,
  preferredCache,
  failedCache,
  onInterruption,
  child = false,
}: {
  film: Film;
  record?: Saved;
  initial: number;
  user: string;
  revision?: string;
  startup?: PlaybackSelection["startup"];
  matches?: PlaybackSelection["matches"];
  target?: PlaybackSelection["target"];
  paused?: boolean;
  preferredCache?: PlaybackSelection["preferredCache"];
  failedCache?: PlaybackSelection["failedCache"];
  onInterruption?: PlaybackSelection["onInterruption"];
  child?: boolean;
}) {
  const [video, setVideo] = useState<HTMLVideoElement | null>(null);
  const [choosingSource, setChoosingSource] = useState(false);
  const startedRevision = useRef(revision);
  if (!startedRevision.current && revision) startedRevision.current = revision;
  const canSave = revision && startedRevision.current === revision;
  const t = useText(),
    [params, setParams] = useSearchParams(),
    episodes = film.episodes || [],
    key = `${film.source}+${film.id}`;
  const [autoNext, setAutoNext] = useState(() => {
    try {
      return localStorage.getItem("lune.autoNext") !== "false";
    } catch {
      return true;
    }
  });
  const [stayOnEpisode, setStayOnEpisode] = useState(false);
  const explicit = explicitEpisode(params),
    seek = explicitTime(params),
    loc = useLocation();
  const provisional = !!target && !!startup;
  const trackable = !child && !provisional && episodes.length > 0;
  const follow = useSeriesFollow(film.source, film.id, user, trackable);
  const followLabel = follow.needsRetry
    ? t("重试加载追更", "Retry loading follows")
    : t("追踪新集", "Follow episodes");
  const continuing = target && (provisional || target.locationKey === loc.key ||
    params.get("source") !== film.source || params.get("id") !== film.id);
  const startingCachedEpisode = preferredCache && (startup || params.get('source') !== film.source || params.get('id') !== film.id)
    ? preferredCache.episode : undefined;
  const episode = Math.max(1, Math.min(episodes.length, continuing ? target.episode : startingCachedEpisode ?? explicit ?? initial));
  const canonical = signedRelayUrl(film.playback_urls?.[episode - 1]) ||
    (child ? signedRelayUrl(episodes[episode - 1]) : undefined);
  const mirrorUrl =
    !child && canonical && signedRelayUrl(film.verified_mirror_urls?.[episode - 1]);
  const episodeUrl = child ? canonical : episodes[episode - 1];
  const cacheEnabled = usePluginEnabled("server-video-download") === true && !child;
  const cacheConfig = useApi<Site>("/api/server-config").data?.videoCache;
  const replaying = loc.state?.replayKey === key && loc.state?.replayEpisode === episode;
  const automaticCache = cacheConfig?.autoCache === true && !replaying;
  const cache = usePlaybackJobs(user, cacheEnabled, {
    matchTitle: film.title, matchSource: film.source, matchVideoId: film.id,
  });
  const { enabled: filterAds, fingerprint } = useCacheAdFilter();
  const identity = episodeIdentity(film, episode);
  const matchingJobs = cacheEnabled ? cache.data?.jobs.filter(job => 'bytes' in job &&
    matchesCachedEpisode(job, film, episode, identity) &&
    job.quality === cache.data?.quality && matchesCacheAdFilter(job, filterAds, fingerprint)) : undefined;
  const cached = matchingJobs?.find(job => job.status === "ready");
  const accepted = matchingJobs?.find(job => job.id === loc.state?.preferredCacheJobId && 'playableRanges' in job &&
    job.playableRanges?.length && job.episodeIdentity === identity);
  const preferCanonical = preferredCache?.partial && preferredCache.episode === episode || !!accepted;
  const partialRelay = cacheConfig?.playbackEligible && preferCanonical ? canonical : undefined;
  const cachedUrl = cached && cached.status === "ready" ? cachedMediaUrl(cached, user) : undefined;
  // Only the signed relay consults the server cache.
  usePlaybackCache(user, cacheEnabled && automaticCache && !!canonical && !startup && !paused, video,
    { source: film.source, videoId: film.id, episode }, episodes.length, failedCache?.episode === episode ? failedCache.id : undefined,
    accepted?.id ?? (preferredCache?.episode === episode ? preferredCache.id : undefined));
  const mirrorSupport = useMirrorSupport();
  const strategy = useStreamStrategy(user);
  const systemSaving = mirrorSupport === "low-data";
  const effectiveStrategy = systemSaving ? "saving" : strategy;
  const [bufferStatus, setBufferStatus] = useState<BufferStatus>();
  const mirrorChoice = useEpisodeMirror(user, film.source, film.id, episode);
  const mirror = mirrorUrl && mirrorUrl !== canonical && effectiveStrategy !== "saving"
    ? { url: mirrorUrl, playbackAvailable: mirrorSupport === "available", ...mirrorChoice }
    : undefined;
  const [autoplayEpisode, setAutoplayEpisode] = useState(
    (startup?.autoplay ?? (!paused && loc.state?.autoplay)) ? episode : 0,
  );
  const [speed, setSpeed] = useState(() => {
      try {
        return Number(localStorage.getItem("lune.speed")) || 1;
      } catch {
        return 1;
      }
    }),
    [busy, setBusy] = useState(false),
    [error, setError] = useState("");
  const favs = useApi<MediaVersion>(versionPath("/api/favorites", key)),
    saved = !!favs.data?.record;
  const artwork = usePlaybackPoster(
    film,
    record,
    favs.data?.record ?? undefined,
  );
  const base = {
    title: film.title,
    source_name: film.source_name,
    cover: artwork?.url || "",
    cover_source: artwork?.source,
    year: film.year || "",
    search_title: film.title,
    total_episodes: episodes.length,
  };
  function savePosition(seconds: number, duration: number) {
    if (!canSave || provisional) return;
    remember(user, key, {
      ...base,
      revision,
      save_time: Date.now(),
      index: episode,
      episode_label: film.episodes_titles?.[episode - 1]?.trim().slice(0, 256),
      play_time: Math.floor(seconds),
      total_time: Math.floor(duration),
    });
  }
  function recover(position: PlaybackPosition) {
    if (position.seconds >= 1) savePosition(position.seconds, position.duration);
    const preferredId = accepted?.id ?? (preferredCache?.episode === episode ? preferredCache.id : undefined);
    onInterruption?.(film, episode, position, preferredId ?? cached?.id ?? matchingJobs?.[0]?.id);
  }
  async function favorite() {
    setBusy(true);
    setError("");
    try {
      if (saved) await deleteMedia("/api/favorites", key);
      else
        await post("/api/favorites", {
          key,
          revision: favs.data?.revision,
          expectedUser: user,
          favorite: { ...base, save_time: Date.now() },
        });
      await Promise.all([
        client.invalidateQueries({ queryKey: ["/api/favorites"] }),
        favs.refetch(),
      ]);
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  }
  function choose(n: number) {
    if (n !== episode) setStayOnEpisode(false);
    const updated = new URLSearchParams(params);
    for (const key of ["index", "t", "time"]) updated.delete(key);
    updated.set("episode", String(n));
    setParams(updated, {
      replace: true,
      preventScrollReset: true,
      state: loc.state,
    });
  }
  const episodeTitle = episodeName(
    film.episodes_titles?.[episode - 1],
    episode,
    t,
  );
  const currentName = episodeTitle === film.title ? "" : episodeTitle;
  const currentLabel =
    episodes.length > 1
      ? [t(`第 ${episode} 集`, `Episode ${episode}`), currentName]
          .filter(Boolean)
          .join(" · ")
      : currentName;
  function selectEpisode(n: number) {
    if (n === episode) return;
    setAutoplayEpisode(video && !video.paused ? n : 0);
    choose(n);
  }
  const selectRef = useRef(selectEpisode);
  selectRef.current = selectEpisode;
  const hasNext = episode < episodes.length;
  const shouldAdvance = autoNext && hasNext && !stayOnEpisode;
  function playNext() {
    setAutoplayEpisode(episode + 1);
    choose(episode + 1);
  }
  const views = useViewPreferences();
  const compact = !child && views?.views.playerView === "compact";
  const compactLabel = t("简洁播放", "Compact playback");
  const favoriteLabel = saved ? t("已收藏", "Saved") : t("收藏", "Save");
  const nextNumber = String(episode + 1).padStart(2, "0");
  const aboutLabel = t("影片信息", "About this title");
  const about = (film.desc || film.type_name || film.remarks || film.directors || film.actors) && (
    <>
      {(film.type_name || film.remarks) && (
        <p>{[film.type_name, film.remarks].filter(Boolean).join(" · ")}</p>
      )}
      {film.directors && (
        <p className="cinema-credits">
          <span>{t("导演", "Director")}</span>
          <CreditLinks value={film.directors} role="director" t={t} />
        </p>
      )}
      {film.actors && (
        <p className="cinema-credits">
          <span>{t("演员", "Cast")}</span>
          <CreditLinks value={film.actors} role="actor" t={t} />
        </p>
      )}
      {film.desc && <p>{film.desc.replace(/<[^>]+>/g, " ")}</p>}
    </>
  );
  return (
    <article className="cinema" data-player-view={compact ? "compact" : undefined}>
      <nav className="cinema-nav" aria-label={t("影片操作", "Title actions")}>
        <PlayerBackLink child={child} />
        <div className="cinema-actions">
          {!child && !provisional && (
            <>
              <SwitchSource film={film} episode={episode} video={video} matches={matches}
                onOpenChange={setChoosingSource} />
              <WatchTogether film={film} episode={episode} />
            </>
          )}
          {!child && views && (
            <button type="button" className="icon-btn cinema-view-button" aria-label={compactLabel}
              aria-pressed={compact} title={compactLabel} disabled={views.disabled}
              onClick={() => views.choose({ setting: "playerView", mode: compact ? "standard" : "compact" })}>
              <PanelTop size={18} aria-hidden />
            </button>
          )}
          {trackable && (
            <button
              type="button"
              className="text-action cinema-follow"
              aria-label={followLabel}
              aria-pressed={follow.followed}
              aria-disabled={follow.saving || follow.loading}
              title={follow.followed ? t("已追更，点击取消", "Following episodes. Click to unfollow.") : followLabel}
              onClick={follow.toggle}
            >
              {follow.followed ? <BellRing size={17} aria-hidden /> : <Bell size={17} aria-hidden />}
              <span className="cinema-action-label">{followLabel}</span>
            </button>
          )}
          <Button
            className="cinema-favorite"
            aria-label={favoriteLabel}
            onClick={favorite}
            aria-pressed={saved}
            disabled={busy || !favs.data}
          >
            {saved ? <BookmarkCheck size={17} aria-hidden /> : <Bookmark size={17} aria-hidden />}
            <span className="cinema-action-label">{favoriteLabel}</span>
          </Button>
        </div>
      </nav>
      {cacheEnabled && cache.data && !provisional && <CachedSourceSuggestion key={JSON.stringify([user, key, episode])}
        film={film} episode={episode} video={video} cache={cache.data} user={user} candidates={matches?.candidates}
        resume={seek ?? (record?.index === episode ? record.play_time ?? 0 : 0)} filterAds={filterAds} fingerprint={fingerprint} />}
      {trackable && (
        <span className="sr-only" role="status">
          {follow.saving
            ? t("正在保存追更状态…", "Saving follow status…")
            : follow.success && (follow.followed
              ? t("已追更", "Following episodes")
              : t("已取消追更", "Unfollowed episodes"))}
        </span>
      )}
      {trackable && follow.error && (
        <Problem>{t("未能保存追更状态，请重试。", "Could not save follow status. Try again.")}</Problem>
      )}
      {error && <Problem>{error}</Problem>}
      {revision && !canSave && (
        <Problem>
          {t(
            "观看记录已重置。重新打开影片后可继续保存进度。",
            "Watch history was reset. Reopen this title to save progress again.",
          )}
        </Problem>
      )}
      {favs.isError && (
        <Problem retry={() => favs.refetch()}>{message(favs.error)}</Problem>
      )}
      <PlayerStage title={film.title} viewModes={!child} overlay={
        !child && !provisional && !choosingSource && shouldAdvance && (
          <NextEpisodePrompt key={episode} video={video} next={episode + 1}
            play={playNext} stay={() => setStayOnEpisode(true)} />
        )
      } heading={
        <header className="cinema-heading">
          <div>
            <h1>{film.title}</h1>
            <div className="cinema-context" aria-live="polite">
              {currentLabel && <strong>{currentLabel}</strong>}
              {(film.year || film.source_name) && (
                <span>
                  {[film.year, film.source_name].filter(Boolean).join(" · ")}
                </span>
              )}
            </div>
          </div>
          {!provisional && episode < episodes.length && (
            <button
              className="cinema-next"
              type="button"
              aria-label={t(`下一集 ${nextNumber}`, `Next episode ${nextNumber}`)}
              title={t(`下一集 ${nextNumber}`, `Next episode ${nextNumber}`)}
              onClick={() => selectEpisode(episode + 1)}
            >
              <SkipForward size={16} fill="currentColor" aria-hidden="true" />
              <span className="cinema-next-label">{t("下一集", "Next episode")}</span>
              <span className="cinema-next-number">{nextNumber}</span>
            </button>
          )}
        </header>
      }>
          {child && episodes.length > 0 && !episodeUrl ? (
            <Problem>{t("当前剧集暂时无法播放。", "This episode is unavailable right now.")}</Problem>
          ) : episodes.length ? (
            <Media
              key={`${key}:${episode}`}
              title={[film.title, currentLabel].filter(Boolean).join(" · ")}
              childUsername={child ? user : undefined}
              onElement={setVideo}
              renderTools={child ? undefined : (controls, togglePlayback) => (
                <PlayerTools
                  account={user}
                  controls={controls}
                  video={controls.art.video}
                  togglePlayback={togglePlayback}
                  mirror={mirror}
                  source={film.source}
                  id={film.id}
                  title={film.title}
                  episode={episode}
                  bookmarkEpisode={identity}
                  episodes={film.playback_urls?.length ? film.playback_urls : episodes}
                  episodeTitles={film.episodes_titles}
                  url={film.playback_urls?.[episode - 1] || episodes[episode - 1]}
                  speed={speed}
                  strategy={strategy}
                  systemSaving={systemSaving}
                  bufferStatus={bufferStatus}
                  changeSpeed={(value) => {
                    storeValue("lune.speed", String(value));
                    setSpeed(value);
                  }}
                />
              )}
              autoplay={autoplayEpisode === episode}
              startup={
                startup && {
                  onReady: () => startup.onReady(episode),
                  onFailure: startup.onFailure,
                }
              }
              onInterruption={onInterruption && !choosingSource ? recover : undefined}
              onStarted={child ? undefined : () => markSourceHealthy(user, film.source)}
              onFailure={child || startup ? undefined : () => markSourceFailed(user, film.source)}
              onEnd={() => { if (shouldAdvance) playNext(); }}
              url={
                partialRelay || cachedUrl ||
                (mirrorUrl && (mirror?.playbackAvailable && mirror.enabled ? mirror.url : canonical)) ||
                canonical ||
                episodeUrl ||
                ""
              }
              serverCached={!partialRelay && !!cachedUrl}
              preferMse={mirror?.playbackAvailable}
              relay={child ? undefined : canonical}
              localKey={child ? undefined : localVideoKey(user, film.source, film.id, episode)}
              poster={artwork?.url}
              seek={continuing ? undefined : !startingCachedEpisode && explicit && explicit !== episode ? 0 : seek}
              onSeekApplied={
                !startup && !continuing &&
                (seek !== undefined ||
                  (explicit !== undefined && explicit !== episode))
                  ? () => choose(episode)
                  : undefined
              }
              resumeFrom={continuing ? target.position : undefined}
              resume={record?.index === episode ? record.play_time : 0}
              speed={child ? 1 : speed}
              strategy={child ? undefined : effectiveStrategy}
              streamId={child ? undefined : { account: user, source: film.source, id: film.id, episode }}
              episodeLabel={child ? undefined : identity}
              adjacent={child ? undefined : Object.assign((delta: number) => {
                const next = episode + delta;
                if (next < 1 || next > episodes.length) return false;
                selectRef.current(next);
                return true;
              }, { available: { previous: episode > 1, next: hasNext } })}
              verifiedStream={!partialRelay && !!(mirror?.playbackAvailable && mirror.enabled)}
              onBufferStatus={child ? undefined : setBufferStatus}
              onProgress={savePosition}
            />
          ) : (
            <Empty figure="playback" title={t("暂无可播放的剧集", "No playable episodes")} />
          )}
      </PlayerStage>
      {!provisional && episodes.length > 1 && (
        <EpisodePicker
          count={episodes.length}
          titles={film.episodes_titles}
          current={episode}
          choose={selectEpisode}
          t={t}
        >
          <label className="cinema-auto">
            <input
              type="checkbox"
              checked={autoNext}
              onChange={(e) => {
                const value = e.target.checked;
                setAutoNext(value);
                if (value) setStayOnEpisode(false);
                try {
                  localStorage.setItem("lune.autoNext", String(value));
                } catch {
                  /* private mode */
                }
              }}
            />
            {t("自动连播", "Play next episode")}
          </label>
        </EpisodePicker>
      )}
      {about && (compact ? (
        <details className="cinema-about">
          <summary>{aboutLabel}</summary>
          {about}
        </details>
      ) : (
        <section className="cinema-about"><h2>{aboutLabel}</h2>{about}</section>
      ))}
    </article>
  );
}
function useSourceRecord(user: string, key: string) {
  const history = useApi<MediaVersion>(versionPath("/api/playrecords", key)),
    stored = history.data?.record || undefined,
    queued = unsent(user, key),
    local =
      history.data && queued?.revision !== history.data.revision
        ? undefined
        : queued,
    record =
      local && (!stored || local.save_time > stored.save_time) ? local : stored;
  return { history, local, record };
}

// Cache-list playback addresses one authorized job. It can open while its
// catalogue is offline and cannot switch to another source or start a download.
function CacheJobPlayer({ jobId, user }: { jobId: string; user: string }) {
  const t = useText();
  const [params] = useSearchParams();
  const enabled = usePluginEnabled("server-video-download");
  const filter = useCacheAdFilter();
  const cache = usePlaybackJobs(user, enabled === true, { jobId });
  if (enabled === undefined || enabled && cache.isPending) return <Waiting />;
  if (enabled && cache.isError) return <Problem retry={cache.refetch}>{message(cache.error)}</Problem>;
  const job = cache.data?.jobs.find(item => item.id === jobId);
  if (!enabled || !job || !('bytes' in job) || !canPlayCache(job, cache.data?.quality, filter) ||
    job.source !== params.get('source') || job.videoId !== params.get('id') || job.episode !== explicitEpisode(params)) {
    return <Problem>{t('此缓存暂时无法播放。', 'This cache is unavailable for playback.')} <Link to="/downloads?tab=cache">{t('返回缓存列表', 'Back to cache')}</Link></Problem>;
  }
  return <CacheJobMedia key={job.id} job={job} user={user} />;
}

function CacheJobMedia({ job, user }: { job: Extract<CacheJob, { bytes: number }>; user: string }) {
  const t = useText();
  const loc = useLocation();
  const [params] = useSearchParams();
  const key = `${job.source}+${job.videoId}`;
  const { history, local, record } = useSourceRecord(user, key);
  const revision = history.data?.revision ?? local?.revision;
  const firstRevision = useRef(revision);
  firstRevision.current ??= revision;
  // A partial playlist keeps its URL when its last segment finishes downloading.
  const [url] = useState(() => cachedMediaUrl(job, user));
  function save(seconds: number, duration: number) {
    if (!revision || firstRevision.current !== revision) return;
    remember(user, key, {
      ...record, title: job.title, year: job.year || record?.year || '',
      cover: record?.cover || '', source_name: job.sourceName || job.source,
      total_episodes: Math.max(record?.total_episodes ?? 1, job.episode), index: job.episode,
      episode_label: record?.index === job.episode ? record.episode_label : undefined,
      revision, save_time: Date.now(), play_time: Math.floor(seconds), total_time: Math.floor(duration),
    });
  }
  return <article className="cinema">
    <nav className="cinema-nav"><Link className="back" to="/downloads?tab=cache"><ChevronLeft size={17} aria-hidden />{t('返回缓存列表', 'Back to cache')}</Link></nav>
    {history.isError && <Problem retry={history.refetch}>{t('观看进度暂时无法同步', 'Watch progress is temporarily unavailable')}</Problem>}
    <PlayerStage title={job.title} viewModes heading={<header className="cinema-heading"><div>
      <h1>{job.title}</h1><div className="cinema-context">{job.sourceName || job.source} · {t(`第 ${job.episode} 集`, `Episode ${job.episode}`)}</div>
    </div></header>}>
      {history.isPending && !local ? <Waiting /> : <Media url={url} title={job.title} serverCached={job.status === 'ready'}
        seek={explicitTime(params)} resume={record?.index === job.episode ? record.play_time : 0}
        autoplay={loc.state?.autoplay === true} onProgress={save} />}
    </PlayerStage>
  </article>;
}

function SourcePlayer({
  source,
  id,
  verified,
  startup,
  matches,
  target,
  paused,
  preferredCache,
  failedCache,
  onInterruption,
  childUsername,
  childRevision,
}: PlaybackSelection & {
  childUsername?: string;
  childRevision?: string;
}) {
  const [params] = useSearchParams();
  const t = useText();
  const user = childUsername ?? client.getQueryData<Session>(["/api/session"])!.username;
  const detailUrl = query("/api/detail", { source, id, expectedUser: childUsername });
  const detail = useQuery({
    queryKey: childUsername ? [detailUrl, "child", childRevision] : [detailUrl],
    enabled: !verified,
    queryFn: ({ signal }) => api<Film>(detailUrl, { signal, cache: childUsername ? "no-store" : undefined }),
  });
  const film = verified ?? detail.data;
  const key = `${source}+${id}`;
  const { history, local, record } = useSourceRecord(user, key);
  // Keep the initial episode stable while this player's own saves update the query cache.
  const [start, setStart] = useState<{ key: string; index: number }>();
  const requested = explicitEpisode(params),
    time = explicitTime(params);
  useEffect(() => {
    if (
      (target || !history.isPending || (requested !== undefined && time !== undefined)) &&
      start?.key !== key
    )
      setStart({ key, index: requested || target?.episode || record?.index || 1 });
  }, [history.isPending, key, record, start, requested, target, time]);
  useEffect(() => {
    if (!startup || !history.isPending || start?.key === key) return;
    // A slow history service must not exhaust otherwise playable sources.
    const timer = window.setTimeout(
      () => setStart({ key, index: requested || local?.index || 1 }),
      2500,
    );
    return () => window.clearTimeout(timer);
  }, [!!startup, history.isPending, key, requested, local?.index, start]);
  if (!verified && detail.isError)
    return (
      <Problem retry={() => detail.refetch()}>{message(detail.error)}</Problem>
    );
  if (!film || !start || start.key !== key) return <Waiting />;
  return (
    <>
      {history.isError && !local?.revision && (
        <Problem retry={() => history.refetch()}>
          {t(
            "观看进度暂时无法同步",
            "Watch progress is temporarily unavailable",
          )}
        </Problem>
      )}
      <Watch
        key={key}
        film={film}
        startup={startup}
        matches={matches}
        target={target}
        paused={paused}
        preferredCache={preferredCache}
        failedCache={failedCache}
        onInterruption={onInterruption}
        record={record}
        initial={start.index}
        user={user}
        revision={history.data?.revision ?? local?.revision}
        child={!!childUsername}
      />
    </>
  );
}

function ChildPlayer({ username }: { username: string }) {
  const [params] = useSearchParams();
  const t = useText();
  const source = params.get("source");
  const id = params.get("id");
  const content = useChildContent(username);
  const sources = useQuery({
    queryKey: ["/api/sources", username, "child-player", content.data?.revision],
    enabled: !!source && !!id,
    queryFn: ({ signal }) => api<Source[]>(query("/api/sources", { expectedUser: username }), { signal, cache: "no-store" }),
  });
  if (!source || !id) return <Problem>{t("播放链接不完整。", "This playback link is incomplete.")}</Problem>;
  if (sources.isError) return <Problem retry={() => sources.refetch()}>{message(sources.error)}</Problem>;
  if (!sources.data) return <Waiting>{t("正在读取片源…", "Loading sources…")}</Waiting>;
  if (!sources.data.some((item) => item.key === source)) {
    return <Problem>{t("当前片源不可用。", "This source is unavailable.")}</Problem>;
  }
  return <SourcePlayer childUsername={username} childRevision={content.data?.revision} source={source} id={id} />;
}

export default function Player() {
  const viewer = client.getQueryData<Session>(["/api/session"]);
  return viewer?.role === "child" ? <ChildPlayer key={viewer.username} username={viewer.username} /> : <AdultPlayer />;
}

function AdultPlayer() {
  const allowed = useEnabledSourceKeys("playback");
  const { list } = usePlugins();
  const t = useText(),
    loc = useLocation(),
    [params] = useSearchParams();
  const cacheJob = params.get("cacheJob");
  if (cacheJob !== null) {
    const user = client.getQueryData<Session>(["/api/session"])!.username;
    return <CacheJobPlayer key={JSON.stringify([user, cacheJob])} user={user} jobId={cacheJob} />;
  }
  const title = params.get("title") || params.get("stitle") || "";
  const source = params.get("source"),
    id = params.get("id");
  // A reload of a resolved aggregate entry can recover if its last source is gone.
  // A pasted source/id URL still opens the explicitly requested source.
  if (!allowed && list.isError)
    return (
      <Problem retry={() => list.refetch()}>
        {t("暂时无法读取片源设置。", "Source settings could not be loaded.")}
      </Problem>
    );
  const resolved = loc.state?.resolvedSource;
  const term = params.get("stitle")?.trim() || title;
  const year = params.get("year") || undefined;
  if (
    title.trim() &&
    (!source ||
      !id ||
      (source === resolved?.source &&
        id === resolved?.id &&
        title === resolved?.title))
  ) {
    return (
      <AggregatePlayer
        key={JSON.stringify([title, term, year])}
        title={title}
        term={term}
        year={year}
        back={<PlayerBackLink />}
      >
        {renderSelection}
      </AggregatePlayer>
    );
  }
  if (!source || !id)
    return (
      <Problem>
        {t(
          "播放链接缺少片源或影片编号",
          "The playback URL is missing a source or title ID.",
        )}
      </Problem>
    );
  if (!allowed)
    return (
      <Waiting>{t("正在读取片源设置…", "Loading source settings…")}</Waiting>
    );
  if (!allowed.has(source))
    return (
      <Problem>
        {t(
          "此片源不可用，请选择其他片源。",
          "This source is unavailable. Choose another source.",
        )}
      </Problem>
    );
  const directKey = typeof loc.state?.directPlaybackKey === "string"
    ? loc.state.directPlaybackKey
    : JSON.stringify([source, id]);
  return (
    <AggregatePlayer
      key={directKey}
      direct={{ source, id }}
      directKey={directKey}
      title={title}
      term={term}
      year={year}
      back={<PlayerBackLink />}
    >
      {renderSelection}
    </AggregatePlayer>
  );
}

function renderSelection(selection: PlaybackSelection) {
  return <SourcePlayer key={JSON.stringify([selection.source, selection.id])} {...selection} />;
}
