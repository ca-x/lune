import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import {
  Link,
  useLocation,
  useNavigate,
  useSearchParams,
} from "react-router-dom";
import {
  Bookmark,
  BookmarkCheck,
  ChevronLeft,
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
  type Source,
} from "./api";
import { remember, unsent } from "./progress";
import { useChildContent } from "./childContent";
import { usePlaybackPoster } from "./catalogPosters";
import { Button, Empty, Problem, Waiting } from "./ui";
import { useEnabledSourceKeys, usePluginEnabled, usePlugins } from "./plugins";
import { useText } from "./preferences";
import Media from "./media";
import ArtMedia from "./player-tools/ArtMedia";
import PlayerTools from "./PlayerTools";
import { canReadMirrors, signedRelayUrl } from "./smartSources";
import { savedValue, storeValue } from "./player-tools/playback";
import { localVideoKey } from "./player-tools/localVideo";
import AggregatePlayer, {
  type AggregateMatches,
  type AggregatePlayback,
} from "./AggregatePlayer";
import { SwitchSource } from "./SourceChoice";
import { EpisodePicker, episodeName } from "./player-tools/EpisodePicker";
import "./player-tools/cinema.css";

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
      to={query("/watch-room", {
        media: new URL(query("/play", { source: film.source, id: film.id, episode }), location.origin).href,
        title: film.title,
      })}
    >
      <UsersRound size={16} aria-hidden="true" />
      {t("一起看", "Watch together")}
    </Link>
  );
}

function numberParam(value: string | null) {
  const n = Number(value);
  return value?.trim() && Number.isFinite(n) && n >= 0 ? n : undefined;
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
  child = false,
}: {
  film: Film;
  record?: Saved;
  initial: number;
  user: string;
  revision?: string;
  startup?: AggregatePlayback;
  matches?: AggregateMatches;
  child?: boolean;
}) {
  const [video, setVideo] = useState<HTMLVideoElement | null>(null);
  const stage = useRef<HTMLDivElement>(null);
  const webToggle = useRef<HTMLButtonElement>(null);
  const [webFullscreen, setWebFullscreen] = useState(false);
  const [nativeFullscreen, setNativeFullscreen] = useState(false);
  const [fullscreenError, setFullscreenError] = useState(false);
  useEffect(() => {
    function sync() {
      setNativeFullscreen(stage.current === document.fullscreenElement);
    }
    document.addEventListener("fullscreenchange", sync);
    return () => document.removeEventListener("fullscreenchange", sync);
  }, []);
  useEffect(() => {
    if (!webFullscreen || !stage.current) return;
    const player = stage.current;
    const siblings: HTMLElement[] = [];
    // Keep the underlying page outside the tab order while the player fills the viewport.
    for (
      let node: HTMLElement | null = player;
      node?.parentElement;
      node = node.parentElement
    ) {
      for (const sibling of node.parentElement.children) {
        if (
          sibling !== node &&
          sibling instanceof HTMLElement &&
          !sibling.inert
        ) {
          sibling.inert = true;
          siblings.push(sibling);
        }
      }
      if (node.parentElement === document.body) break;
    }
    function escape(event: KeyboardEvent) {
      if (
        event.key === "Escape" &&
        !document.fullscreenElement &&
        !event.defaultPrevented
      ) {
        setWebFullscreen(false);
        webToggle.current?.focus();
      }
    }
    player.addEventListener("keydown", escape);
    return () => {
      player.removeEventListener("keydown", escape);
      siblings.forEach((sibling) => {
        sibling.inert = false;
      });
    };
  }, [webFullscreen]);
  async function toggleNativeFullscreen() {
    const el = stage.current;
    if (!el) return;
    setFullscreenError(false);
    try {
      if (document.fullscreenElement === el) await document.exitFullscreen();
      else if (document.fullscreenEnabled) await el.requestFullscreen();
      else
        (
          video as
            (HTMLVideoElement & { webkitEnterFullscreen?: () => void }) | null
        )?.webkitEnterFullscreen?.();
    } catch {
      setFullscreenError(true);
    }
  }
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
  const explicit = explicitEpisode(params),
    seek = explicitTime(params),
    loc = useLocation(),
    episode = Math.max(1, Math.min(episodes.length, explicit ?? initial));
  const canonical = signedRelayUrl(film.playback_urls?.[episode - 1]) ||
    (child ? signedRelayUrl(episodes[episode - 1]) : undefined);
  const mirrorUrl =
    !child && canonical && signedRelayUrl(film.verified_mirror_urls?.[episode - 1]);
  const episodeUrl = child ? canonical : episodes[episode - 1];
  const canMirror = !!mirrorUrl && canReadMirrors();
  const mirrorKey = `lune.segmentMirrors:${JSON.stringify([user, film.source, film.id, episode])}`;
  const [choice, setChoice] = useState<{ key: string; enabled: boolean }>();
  const mirrorEnabled =
    choice?.key === mirrorKey
      ? choice.enabled
      : savedValue(mirrorKey) === "true";
  function setMirrorEnabled(enabled: boolean) {
    setChoice({ key: mirrorKey, enabled });
    storeValue(mirrorKey, String(enabled));
  }
  const [autoplayEpisode, setAutoplayEpisode] = useState(
    (startup?.autoplay ?? loc.state?.autoplay) ? episode : 0,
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
  return (
    <article className="cinema">
      <nav className="cinema-nav" aria-label={t("影片操作", "Title actions")}>
        <PlayerBackLink child={child} />
        <div className="cinema-actions">
          {!child && (
            <>
              <SwitchSource film={film} episode={episode} video={video} matches={matches} />
              <WatchTogether film={film} episode={episode} />
            </>
          )}
          <Button
            className="cinema-favorite"
            onClick={favorite}
            aria-pressed={saved}
            disabled={busy || !favs.data}
          >
            {saved ? <BookmarkCheck size={17} /> : <Bookmark size={17} />}{" "}
            {saved ? t("已收藏", "Saved") : t("收藏", "Save")}
          </Button>
        </div>
      </nav>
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
      <div
        className="cinema-stage"
        ref={stage}
        data-web-fullscreen={webFullscreen || undefined}
        role={webFullscreen ? "dialog" : undefined}
        aria-modal={webFullscreen || undefined}
        aria-label={webFullscreen ? film.title : undefined}
      >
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
          {episode < episodes.length && (
            <button
              className="cinema-next"
              onClick={() => selectEpisode(episode + 1)}
            >
              <SkipForward size={16} fill="currentColor" aria-hidden="true" />
              {t("下一集", "Next episode")}{" "}
              <span>{String(episode + 1).padStart(2, "0")}</span>
            </button>
          )}
        </header>
        <div className="cinema-playback">
          {child && episodes.length > 0 && !episodeUrl ? (
            <Problem>{t("当前剧集暂时无法播放。", "This episode is unavailable right now.")}</Problem>
          ) : episodes.length ? (
            <Media
              key={`${key}:${episode}`}
              title={[film.title, currentLabel].filter(Boolean).join(" · ")}
              childUsername={child ? user : undefined}
              onElement={setVideo}
              renderPlayer={(element) => (
                <ArtMedia {...element}>
                  {(controls) => child ? null : (
                    <PlayerTools
                      account={user}
                      controls={controls}
                      video={controls.art.video}
                      mirror={canMirror ? { enabled: mirrorEnabled, setEnabled: setMirrorEnabled } : undefined}
                      source={film.source}
                      id={film.id}
                      title={film.title}
                      episode={episode}
                      url={film.playback_urls?.[episode - 1] || episodes[episode - 1]}
                      webToggle={webToggle}
                      webFullscreen={webFullscreen}
                      nativeFullscreen={nativeFullscreen}
                      changeWebFullscreen={() => {
                        setWebFullscreen(!webFullscreen);
                        webToggle.current?.focus();
                      }}
                      changeNativeFullscreen={toggleNativeFullscreen}
                      speed={speed}
                      changeSpeed={(value) => {
                        storeValue("lune.speed", String(value));
                        setSpeed(value);
                      }}
                    />
                  )}
                </ArtMedia>
              )}
              autoplay={autoplayEpisode === episode}
              startup={
                startup && {
                  onReady: () => startup.onReady(episode),
                  onFailure: startup.onFailure,
                }
              }
              onEnd={() => {
                if (autoNext && episode < episodes.length) {
                  setAutoplayEpisode(episode + 1);
                  choose(episode + 1);
                }
              }}
              url={
                (mirrorUrl && (canMirror && mirrorEnabled ? mirrorUrl : canonical)) || episodeUrl || ""
              }
              preferMse={canMirror}
              relay={child ? undefined : canonical}
              localKey={child ? undefined : localVideoKey(user, film.source, film.id, episode)}
              poster={artwork?.url}
              seek={explicit && explicit !== episode ? 0 : seek}
              onSeekApplied={
                !startup &&
                (seek !== undefined ||
                  (explicit !== undefined && explicit !== episode))
                  ? () => choose(episode)
                  : undefined
              }
              resume={record?.index === episode ? record.play_time : 0}
              speed={child ? 1 : speed}
              onProgress={(seconds, duration) =>
                canSave &&
                remember(user, key, {
                  ...base,
                  revision,
                  save_time: Date.now(),
                  index: episode,
                  play_time: Math.floor(seconds),
                  total_time: Math.floor(duration),
                })
              }
            />
          ) : (
            <Empty title={t("暂无可播放的剧集", "No playable episodes")} />
          )}
          {fullscreenError && (
            <p className="cinema-fullscreen-error" role="status">
              {t("浏览器未能进入全屏。", "The browser could not enter fullscreen.")}
            </p>
          )}
        </div>
      </div>
      {episodes.length > 1 && (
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
      {(film.desc || film.type_name || film.remarks) && (
        <section className="cinema-about">
          <h2>{t("影片信息", "About this title")}</h2>
          {(film.type_name || film.remarks) && (
            <p>{[film.type_name, film.remarks].filter(Boolean).join(" · ")}</p>
          )}
          {film.desc && <p>{film.desc.replace(/<[^>]+>/g, " ")}</p>}
        </section>
      )}
    </article>
  );
}
function SourcePlayer({
  source,
  id,
  verified,
  startup,
  matches,
  childUsername,
  childRevision,
}: {
  source: string;
  id: string;
  verified?: Film;
  startup?: AggregatePlayback;
  matches?: AggregateMatches;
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
  const key = `${source}+${id}`,
    history = useApi<MediaVersion>(versionPath("/api/playrecords", key)),
    stored = history.data?.record || undefined,
    queued = unsent(user, key),
    local =
      history.data && queued?.revision !== history.data.revision
        ? undefined
        : queued,
    record =
      local && (!stored || local.save_time > stored.save_time) ? local : stored;
  // Keep the initial episode stable while this player's own saves update the query cache.
  const [start, setStart] = useState<{ key: string; index: number }>();
  const requested = explicitEpisode(params),
    time = explicitTime(params);
  useEffect(() => {
    if (
      (!history.isPending || (requested !== undefined && time !== undefined)) &&
      start?.key !== key
    )
      setStart({ key, index: requested || record?.index || 1 });
  }, [history.isPending, key, record, start, requested, time]);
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
  if (
    title.trim() &&
    (!source ||
      !id ||
      (source === resolved?.source &&
        id === resolved?.id &&
        title === resolved?.title))
  ) {
    const term = params.get("stitle")?.trim() || title,
      year = params.get("year") || undefined;
    return (
      <AggregatePlayer
        key={JSON.stringify([title, term, year])}
        title={title}
        term={term}
        year={year}
        back={<PlayerBackLink />}
      >
        {(film, matches, startup) => (
          <SourcePlayer
            key={JSON.stringify([film.source, film.id])}
            source={film.source}
            id={film.id}
            verified={film}
            matches={matches}
            startup={startup}
          />
        )}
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
  return <SourcePlayer source={source} id={id} />;
}
