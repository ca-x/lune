import {
  useCallback,
  useEffect,
  useMemo,
  useReducer,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { Link, useLocation, useSearchParams } from "react-router-dom";
import { ChevronDown } from "lucide-react";
import { api, client, query, safeMedia, useApi, type Collection, type Site, type Session, type Film } from "./api";
import { usePluginEnabled, useEnabledSourceKeys } from "./plugins";
import {
  preferredSources,
  probeBudget,
  rememberSource,
  sampleLabel,
  selectSmart,
  signedRelayUrl,
  useProbeMode,
  type Probe,
} from "./smartSources";
import {
  setParallelSources,
  useParallelSources,
  useStreamStrategy,
} from "./player-tools/parallel";
import { useText } from "./preferences";
import {
  candidateHints,
  candidateKey,
  matchesTitle,
  matchingCandidates,
  type SourceCandidate,
} from "./sourceCandidates";
import { useSourceSearch } from "./useSourceSearch";
import { compatibleDoubanIds, rankCachedSources, type CachedSource } from "./cacheAffinity";
import { useCacheAdFilter, usePlaybackJobs } from "./player-tools/videoCache";
import { episodeIdentity, matchingEpisode, type PlaybackPosition } from "./sourceEpisodes";
import { Button, Problem } from "./ui";
import LoadingMascot from "./LoadingMascot";
import { markSourceFailed, markSourceHealthy, recentlyFailed } from "./player-tools/sourceHealth";

const MAX_ATTEMPTS = 8;
type SourceRef = Pick<Film, "source" | "id">;
type Recovery = {
  film: Film;
  episode: number;
  position: PlaybackPosition;
  locationKey: string;
};
type Round = {
  cache?: CachedSource;
  failedCacheId?: string;
  tried: string[];
  current?: SourceCandidate;
  film?: Film;
  ready?: number;
  manual?: boolean;
  recovery?: Recovery;
  episode?: number;
  paused?: boolean;
};
type Action =
  | { type: "try"; candidate: SourceCandidate; manual?: boolean; cache?: CachedSource }
  | { type: "loaded"; candidate: SourceCandidate; film: Film; episode?: number }
  | { type: "failed"; candidate: SourceCandidate; cacheId?: string }
  | { type: "ready"; candidate: SourceCandidate; episode: number }
  | { type: "interrupted"; recovery: Recovery; cacheId?: string }
  | { type: "restore"; recovery: Recovery }
  | { type: "retry" }
  | { type: "revoked" };
function advance(round: Round, action: Action): Round {
  const recovery = round.ready ? undefined : round.recovery;
  if (action.type === "revoked") return { tried: round.tried, recovery, manual: round.paused };
  if (action.type === "retry") return { tried: [] };
  if (action.type === "interrupted") {
    if (recovery) return round;
    const { film, episode } = action.recovery;
    const tried = round.recovery && round.ready === episode ? round.tried : [];
    return {
      tried: [...new Set([...tried, candidateKey(film)])],
      recovery: action.recovery,
      failedCacheId: action.cacheId,
    };
  }
  if (action.type === "restore") {
    if (recovery !== action.recovery) return round;
    const { film, episode } = action.recovery;
    return { tried: [], current: film, film, ready: episode, episode, recovery, paused: true };
  }
  if (round.ready) return round;
  if (action.type === "try") {
    const key = candidateKey(action.candidate);
    return {
      current: action.candidate,
      cache: action.cache,
      failedCacheId: round.failedCacheId,
      manual: action.manual,
      tried: [...new Set([...round.tried, key])],
      recovery,
    };
  }
  // Ignore late network and media callbacks belonging to a previous attempt.
  if (round.current !== action.candidate) return round;
  if (action.type === "loaded") return { ...round, film: action.film, episode: action.episode };
  if (action.type === "ready") return { ...round, ready: action.episode };
  return { tried: round.tried, manual: round.manual, recovery, failedCacheId: round.failedCacheId ?? action.cacheId };
}
export type AggregatePlayback = {
  autoplay: boolean;
  onReady: (episode: number) => void;
  onFailure: () => void;
};
export type AggregateMatches = ReturnType<typeof useSourceSearch> & {
  candidates: SourceCandidate[];
  samples?: Map<string, Probe>;
  findMore?: () => void;
};
export type PlaybackSelection = SourceRef & {
  preferredCache?: { id: string; episode: number; partial: boolean };
  failedCache?: { id: string; episode: number };
  verified?: Film;
  matches?: AggregateMatches;
  startup?: AggregatePlayback;
  target?: { episode: number; position: PlaybackPosition; locationKey?: string };
  paused?: boolean;
  onInterruption?: (film: Film, episode: number, position: PlaybackPosition, cacheId?: string) => void;
};

type Props = {
  title: string;
  term: string;
  year?: string;
  back: ReactNode;
  direct?: SourceRef;
  directKey?: string;
  children: (selection: PlaybackSelection) => ReactNode;
};
export default function AggregatePlayer({
  title,
  term,
  year,
  back,
  direct,
  directKey,
  children,
}: Props) {
  const t = useText();
  const loc = useLocation();
  const [params, setParams] = useSearchParams();
  const mode = useProbeMode();
  const parallelPreference = useParallelSources();
  const smart = usePluginEnabled("smart-source") === true;
  const permitted = useEnabledSourceKeys("playback");
  const [manualSearch, setManualSearch] = useState(false);
  const findMore = useCallback(() => setManualSearch(true), []);
  const user = client.getQueryData<Session>(["/api/session"])!.username;
  const strategy = useStreamStrategy(user);
  const parallel = parallelPreference && mode === "desktop" && strategy !== "saving";
  const preferred = useMemo(() => preferredSources(user), [user]);
  const samples = useRef(new Map<string, Probe>());
  const budget = useRef({ remaining: probeBudget() });
  const [order, setOrder] = useState<string[]>([]);
  const [rankError, setRankError] = useState(false);
  const resolved = useMemo(
    () => candidateHints([loc.state?.resolvedSource])[0],
    [loc.state?.resolvedSource],
  );
  const hints = useMemo(() => candidateHints(loc.state?.candidates), [loc.state?.candidates]);
  const fromCatalog = !direct && loc.state?.fromCatalog === true && !!resolved;
  const [round, dispatch] = useReducer(advance, { tried: [] });
  const { current, film, ready, tried } = round;
  const recovery = ready ? undefined : round.recovery;
  const recovering = !!recovery && smart && permitted?.has(recovery.film.source) &&
    recovery.locationKey === loc.key;
  const matchTitle = recovery?.film.title || title;
  const matchTerm = term || matchTitle;
  const matchYear = recovery?.film.year || year;
  const known = useMemo(() => matchingCandidates(
    resolved ? [resolved, ...hints] : hints,
    matchTitle,
    matchTerm,
    matchYear,
  ).filter((c) => permitted?.has(c.source)), [resolved, hints, matchTitle, matchTerm, matchYear, permitted]);
  const nextKnown = fromCatalog
    ? known.find((candidate) => !tried.includes(candidateKey(candidate)))
    : undefined;
  const knownCurrent = fromCatalog && !!current && known.some(
    (candidate) => candidateKey(candidate) === candidateKey(current),
  );
  const original = knownCurrent && !!resolved && candidateKey(current) === candidateKey(resolved);
  const needFallbackSearch = fromCatalog && !recovery && smart && !!permitted?.size &&
    !current && !ready && !round.manual && !nextKnown && tried.length < MAX_ATTEMPTS;
  useEffect(() => {
    if (needFallbackSearch) findMore();
  }, [findMore, needFallbackSearch]);
  const searchActive = (recovering && (tried.length < MAX_ATTEMPTS || !!current)) ||
    (permitted && !recovery && !direct && (manualSearch || (smart && !fromCatalog)));
  const search = useSourceSearch(searchActive ? matchTerm : "", true);
  const { progress } = search;
  const candidates = useMemo(
    () =>
      matchingCandidates(
        [...known, ...preferred, ...progress.results],
        matchTitle,
        matchTerm,
        matchYear,
      ).filter((c) => permitted?.has(c.source)),
    [known, preferred, permitted, progress.results, matchTitle, matchTerm, matchYear],
  );
  const episode = Math.max(
    1,
    Number(params.get("episode") || Number(params.get("index") || 0) + 1) || 1,
  );
  const cachePlugin = usePluginEnabled("server-video-download");
  const cache = usePlaybackJobs(user, cachePlugin === true && !current && (!direct || !!recovering), {
    matchTitle: film?.title || matchTitle, matchSource: film?.source, matchVideoId: film?.id,
  });
  const filter = useCacheAdFilter();
  const site = useApi<Site>("/api/server-config");
  const useRecordEpisode = !params.has("episode") && !params.has("index");
  const useRecordTime = !params.has("t") && !params.has("time");
  const needRecords = !direct && !recovery && !current && !!cache.data?.jobs.length && (useRecordEpisode || useRecordTime);
  const records = useApi<Collection>("/api/playrecords", needRecords);
  const [lookupExpired, setLookupExpired] = useState(false);
  useEffect(() => {
    if (current || direct && !recovering) return;
    setLookupExpired(false);
    const timer = window.setTimeout(() => setLookupExpired(true), 800);
    return () => window.clearTimeout(timer);
  }, [current, directKey, recovering]);
  // An explicit episode number belongs to the catalogue source. An alternate
  // source can put the same labeled episode at a different index.
  const mapCatalogueEpisode = cachePlugin === true && !!resolved && fromCatalog && !useRecordEpisode && !recovery && !current &&
    !!permitted?.has(resolved.source) && !!cache.data?.jobs.some(job => 'bytes' in job &&
      (job.source !== resolved.source || job.videoId !== resolved.id) && job.episodeIdentity !== 'single');
  const catalogueDetail = useApi<Film>(query('/api/detail', { source: resolved?.source, id: resolved?.id }), mapCatalogueEpisode);
  const referenceIdentity = recovery ? episodeIdentity(recovery.film, recovery.episode)
    : mapCatalogueEpisode && catalogueDetail.data ? episodeIdentity(catalogueDetail.data, episode) : undefined;
  const waitingForCache = !lookupExpired && (cachePlugin == null || cachePlugin && (cache.isPending ||
    site.isPending || needRecords && records.isPending || mapCatalogueEpisode && catalogueDetail.isPending));
  const referenceDouban = recovery?.film.douban_id ?? catalogueDetail.data?.douban_id ?? resolved?.douban_id;
  const picks = !current && cachePlugin && cache.data && permitted ? rankCachedSources(cache.data.jobs, {
    title: matchTitle, year: matchYear, candidates, permitted, quality: cache.data.quality,
    doubanId: referenceDouban,
    partial: !!site.data?.videoCache?.playbackEligible, filterAds: filter.enabled, fingerprint: filter.fingerprint,
    episode: recovery?.episode ?? episode, episodeIdentity: referenceIdentity,
    seconds: recovery?.position.seconds ?? Math.max(0, Number(params.get("t") ?? params.get("time")) || 0),
    duration: recovery?.position.duration, records: records.data, useRecordEpisode: !recovery && useRecordEpisode,
    useRecordTime: !recovery && useRecordTime, excludeSource: recovery?.film.source,
  }) : [];
  const failedSources = picks.length ? recentlyFailed(user) : undefined;
  const cachePick = picks.find(pick => pick.covered && !failedSources?.has(pick.job.source) && !tried.includes(candidateKey(pick.candidate)) &&
    (!mapCatalogueEpisode || referenceIdentity || (pick.job.source === resolved?.source && pick.job.videoId === resolved?.id)));
  const pendingCache = useRef(cachePick);
  pendingCache.current = cachePick;
  const eligible = candidates.filter((c) =>
    !tried.includes(candidateKey(c)) && c.source !== recovery?.film.source,
  );
  const pending = useRef(eligible);
  pending.current = eligible;
  const hasNext = (!!cachePick || eligible.length > 0) && tried.length < MAX_ATTEMPTS;
  const allowed =
    current &&
    permitted?.has(current.source) &&
    (ready || (recovery ? recovering : smart || round.manual || knownCurrent || fromCatalog && round.cache));
  const startKnown = !!nextKnown && (!tried.length || !!round.failedCacheId);
  // Search reports matches one source at a time. Wait for a second source or
  // the end of the search before choosing from a single early result.
  const canCompare = mode === "weight" || strategy === "saving" || progress.finished ||
    permitted?.size === 1 || new Set(eligible.map((candidate) => candidate.source)).size >= 2;
  const automatic = !waitingForCache && (recovery ? recovering : !direct && (startKnown || smart && (canCompare || !!cachePick)) && !rankError && !round.manual) && !current && hasNext;
  useEffect(() => {
    if (current && !allowed) dispatch({ type: "revoked" });
  }, [current, allowed]);
  useEffect(() => {
    if (recovery && !recovering) dispatch({ type: "restore", recovery });
  }, [recovery, recovering]);
  useEffect(() => {
    samples.current.clear();
    budget.current.remaining = probeBudget();
    if (!smart) {
      setOrder([]);
    }
  }, [smart, episode, user]);
  useEffect(() => {
    if (!automatic) return;
    if (pendingCache.current) {
      dispatch({ type: "try", candidate: pendingCache.current.candidate, cache: pendingCache.current });
      return;
    }
    if (!recovering && nextKnown) {
      dispatch({ type: "try", candidate: nextKnown });
      return;
    }
    const controller = new AbortController();
    const recoverFirst = () => {
      const candidate = pending.current[0];
      if (candidate) dispatch({ type: "try", candidate });
    };
    const timer = window.setTimeout(
      () => {
        controller.abort();
        if (recovering) recoverFirst();
        else setRankError(true);
      },
      recovering ? 1500 : parallel ? 9000 : 14500,
    );
    async function choose() {
      const options = pending.current;
      const pinned = (recovering ? [] : resolved ? [resolved, ...preferred] : preferred)
        .map((c) => options.find((o) => candidateKey(o) === candidateKey(c)))
        .find(Boolean);
      try {
        const ranked = pinned
          ? [pinned]
          : await selectSmart(
              options,
              recovery?.episode ?? episode,
              samples.current,
              budget.current,
              controller.signal,
              { account: user, parallel, strategy, rankOnly: recovering, reference: recovery?.film },
            );
        if (controller.signal.aborted) return;
        const selected = ranked[0];
        if (selected) {
          setOrder(ranked.map(candidateKey));
          dispatch({ type: "try", candidate: selected });
        } else if (recovering) recoverFirst();
        else setRankError(true);
      } catch {
        if (!controller.signal.aborted) {
          if (recovering) recoverFirst();
          else setRankError(true);
        }
      } finally {
        window.clearTimeout(timer);
      }
    }
    void choose();
    return () => {
      controller.abort();
      window.clearTimeout(timer);
    };
  }, [
    automatic,
    cachePick?.job.id,
    recovering,
    parallel,
    strategy,
    mode,
    permitted,
    episode,
    recovery,
    user,
    preferred,
    resolved,
    nextKnown,
    tried,
  ]);
  useEffect(() => {
    if (!current || !allowed || ready) return;
    const candidate = current;
    const controller = new AbortController();
    // The catalogue's first choice can use the CMS HTML lookup and its API fallback.
    const deadline = window.setTimeout(() => {
      controller.abort();
      markSourceFailed(user, candidate.source);
      dispatch({ type: "failed", candidate });
    }, original ? 22_000 : 6500);
    const identifier = { source: candidate.source, id: candidate.id };
    const url = query("/api/detail", identifier);
    const request = recovery ? query("/api/detail", { ...identifier, expectedUser: user }) : url;
    const tested = !recovery && samples.current.get(candidateKey(candidate))?.film;
    void (
      tested
        ? Promise.resolve(tested)
        : api<Film>(request, { signal: controller.signal })
    )
      .then((film) => {
        if (controller.signal.aborted || client.getQueryData<Session>(["/api/session"])?.username !== user) return;
        if (
          film.source !== candidate.source ||
          film.id !== candidate.id ||
          !(
            (!recovery && knownCurrent) || matchesTitle(film, matchTitle, matchYear) || matchesTitle(film, matchTerm, matchYear)
          ) ||
          !film.episodes?.some((url) => safeMedia(url))
        ) {
          dispatch({ type: "failed", candidate });
          return;
        }
        const episode = recovery && matchingEpisode(recovery.film, recovery.episode, film);
        if (recovery && (!episode || !safeMedia(film.episodes?.[episode - 1]))) {
          dispatch({ type: "failed", candidate });
          return;
        }
        const job = round.cache?.job;
        if (job && (!compatibleDoubanIds(referenceDouban, candidate.douban_id, film.douban_id, job.doubanId) ||
          (episode && episode !== job.episode) || !film.episodes?.[job.episode - 1] ||
          (job.episodeIdentity && episodeIdentity(film, job.episode) !== job.episodeIdentity) ||
          (job.status !== "ready" && !signedRelayUrl(film.playback_urls?.[job.episode - 1])))) {
          dispatch({ type: "failed", candidate });
          return;
        }
        client.setQueryData([url], film);
        dispatch({
          type: "loaded",
          candidate,
          film: knownCurrent && !film.title.trim() ? { ...film, title: candidate.title } : film,
          episode,
        });
      })
      .catch(() => {
        if (controller.signal.aborted) return;
        markSourceFailed(user, candidate.source);
        dispatch({ type: "failed", candidate });
      })
      .finally(() => window.clearTimeout(deadline));
    return () => {
      window.clearTimeout(deadline);
      controller.abort();
    };
  }, [current, !!allowed, ready, original, knownCurrent, matchTitle, matchTerm, matchYear, recovery, user]);
  useEffect(() => {
    if (!current || !film || ready) return;
    // Give the catalogue origin time to load through the signed relay after a direct attempt.
    const timer = window.setTimeout(() => {
      markSourceFailed(user, current.source);
      dispatch({ type: "failed", candidate: current, cacheId: round.cache?.job.id });
    }, original ? 30_000 : 12_000);
    return () => window.clearTimeout(timer);
  }, [current, film, ready, original, user]);

  useEffect(() => {
    if (
      !ready ||
      !film ||
      (params.get("source") === film.source && params.get("id") === film.id)
    )
      return;
    const updated = new URLSearchParams(params);
    updated.set("source", film.source);
    updated.set("id", film.id);
    if (round.cache || round.recovery || ["index", "t", "time"].some((name) => updated.has(name))) {
      for (const name of ["index", "t", "time"]) updated.delete(name);
      updated.set("episode", String(ready));
    }
    setParams(updated, {
      replace: true,
      preventScrollReset: true,
      state: {
        ...loc.state,
        ...(directKey ? { directPlaybackKey: directKey } : { resolvedSource: {
          source: film.source,
          id: film.id,
          title,
          source_name: film.source_name,
          year: film.year,
        } }),
      },
    });
  }, [ready, film, params, setParams, loc.state, title, round.recovery, directKey]);
  const sourceCount = new Set(candidates.map((item) => item.source)).size;
  const exhausted =
    !current && !hasNext && (progress.finished || tried.length >= MAX_ATTEMPTS);
  const phase = film ? "buffering" : current ? "connecting" : "searching";
  const status = current && film
    ? t(`正在缓冲 ${current.source_name}`, `Buffering on ${current.source_name}`)
    : current
      ? t(`正在连接 ${current.source_name}`, `Connecting to ${current.source_name}`)
      : t("正在查找可播放的片源", "Finding a playable source");
  const startingKnown = fromCatalog && (!permitted || knownCurrent || startKnown);
  const manual = rankError || !!round.manual || (!smart && !startingKnown);
  const loading = !exhausted && (!manual || !!current);
  const showSearchProgress = !current && progress.total > 0;
  const presented = order.length
    ? [...candidates].sort((a, b) => {
        const index = (c: SourceCandidate) => {
          const n = order.indexOf(candidateKey(c));
          return n < 0 ? order.length : n;
        };
        return index(a) - index(b);
      })
    : candidates;
  function retry() {
    setRankError(false);
    if (fromCatalog) setManualSearch(false);
    samples.current.clear();
    budget.current.remaining = probeBudget();
    dispatch({ type: "retry" });
    search.retry();
  }
  const showParallel = smart && !manual && mode === "desktop" && strategy !== "saving";
  const matches = !direct ? {
    ...search,
    candidates: presented,
    samples: smart ? samples.current : undefined,
    findMore: fromCatalog ? findMore : undefined,
  } : undefined;
  function onInterruption(film: Film, episode: number, position: PlaybackPosition, cacheId?: string) {
    if (!smart || !film.title.trim() || !permitted?.has(film.source)) return;
    dispatch({ type: "interrupted", cacheId, recovery: { film, episode, position, locationKey: loc.key } });
  }
  const stopped = recovery && exhausted && permitted?.has(recovery.film.source);
  let selection: PlaybackSelection | undefined;
  if (film && allowed && current) {
    selection = {
      source: film.source,
      id: film.id,
      verified: film,
      preferredCache: round.cache && { id: round.cache.job.id, episode: round.cache.job.episode, partial: round.cache.job.status !== "ready" },
      failedCache: round.failedCacheId && ready ? { id: round.failedCacheId, episode: ready } : undefined,
      matches,
      paused: round.paused,
      target: round.recovery && round.episode
        ? {
            episode: round.episode,
            position: round.recovery.position,
            locationKey: round.paused ? round.recovery.locationKey : undefined,
          }
        : undefined,
      onInterruption: ready && smart ? onInterruption : undefined,
      startup: ready ? undefined : {
        autoplay: !!recovery || loc.state?.autoplay !== false,
        onFailure: () => {
          markSourceFailed(user, current.source);
          dispatch({ type: "failed", candidate: current, cacheId: round.cache?.job.id });
        },
        onReady: (episode) => {
          markSourceHealthy(user, current.source);
          dispatch({ type: "ready", candidate: current, episode });
        },
      },
    };
  } else if (stopped) {
    const { film, episode, position } = recovery;
    selection = {
      source: film.source,
      id: film.id,
      verified: film,
      matches,
      paused: true,
      target: { episode, position, locationKey: recovery.locationKey },
    };
  } else if (direct && !recovery) {
    selection = { ...direct, onInterruption: smart ? onInterruption : undefined };
  }
  return (
    <>
      {recovery && (
        <div className="aggregate-lookup">
          {!selection && back}
          {!selection && <h1>{recovery.film.title}</h1>}
          <p className="aggregate-status" role="status">
            {exhausted
              ? t("暂时没有其他片源能续播本集。", "No other source could resume this episode.")
              : current
                ? t(`正在尝试从 ${current.source_name} 续播`, `Trying to resume on ${current.source_name}`)
                : t("播放中断，正在查找可续播的片源。", "Playback interrupted. Looking for a source that can resume it.")}
          </p>
          {!exhausted && (
            <Button className="text-action" onPress={() => dispatch({ type: "restore", recovery })}>
              {t("返回原片源", "Return to original source")}
            </Button>
          )}
        </div>
      )}
      {!ready && !direct && !recovery && (
        <section
          className={`aggregate-lookup${loading ? " aggregate-lookup-loading" : ""}`}
          aria-label={t("片源匹配", "Source matching")}
        >
          {!film && (
            <>
              {back}
              {!loading && <h1>{title}</h1>}
            </>
          )}
          {manual && !current ? (
            <div className="aggregate-status" role="status">
              <strong>{t("请选择播放片源", "Choose a source to play")}</strong>
              {(!manualSearch || progress.finished) && (
                <Button
                  className="text-action"
                  onPress={() => {
                    findMore();
                    if (manualSearch) search.retry();
                  }}
                >
                  {t("查找片源", "Find sources")}
                </Button>
              )}
              {manualSearch && progress.finished && !candidates.length && (
                <span>{t("没有匹配的片源", "No matching sources")}</span>
              )}
            </div>
          ) : exhausted ? (
            <Problem retry={retry}>
              {t(
                "未能连接可播放的片源。",
                "No playable source could be reached.",
              )}
            </Problem>
          ) : (
            <div
              className="aggregate-loading"
              data-compact={film ? "" : undefined}
            >
              <LoadingMascot key={phase} size={film ? "medium" : "large"} />
              <div className="aggregate-loading-copy">
                {!film && <h1>{title}</h1>}
                <div className="aggregate-status" role="status">
                  {status}
                </div>
              </div>
              {!film && (
                <div className="aggregate-loading-progress">
                  {showSearchProgress ? (
                    <progress
                      aria-label={t("搜索片源进度", "Source search progress")}
                      value={progress.done}
                      max={progress.total}
                    />
                  ) : <progress className="sr-only" aria-label={status} />}
                  <div className="aggregate-loading-counts">
                    {progress.total > 0 && (
                      <span>
                        {t(
                          `已搜索 ${progress.done}/${progress.total}`,
                          `Searched ${progress.done}/${progress.total}`,
                        )}
                      </span>
                    )}
                    <span>
                      {t(
                        `已匹配 ${sourceCount} 个片源`,
                        `${sourceCount} matching ${sourceCount === 1 ? "source" : "sources"}`,
                      )}
                    </span>
                  </div>
                </div>
              )}
            </div>
          )}
          {candidates.length > 0 && (
            <details className="aggregate-options" open={manual || undefined}>
              <summary>
                {t("选择片源", "Choose a source")}
                <ChevronDown size={16} aria-hidden="true" />
              </summary>
              <div>
                {presented.map((item) => {
                  const key = candidateKey(item),
                    selected = current && key === candidateKey(current);
                  return (
                    <Button
                      key={key}
                      disabled={!!selected}
                      onPress={() => {
                        rememberSource(user, item);
                        dispatch({
                          type: "try",
                          candidate: item,
                          manual: true,
                        });
                      }}
                    >
                      {item.source_name}
                      {smart && samples.current.has(key) && (
                        <small>
                          {sampleLabel(samples.current.get(key)!.sample, t)}
                        </small>
                      )}
                      {tried.includes(key) && !selected && (
                        <small>{t("再试一次", "Try again")}</small>
                      )}
                    </Button>
                  );
                })}
              </div>
            </details>
          )}
          {(showParallel || exhausted) && (
            <div className="aggregate-recovery">
              {showParallel && (
                <label className="aggregate-parallel">
                  <input
                    type="checkbox"
                    checked={parallel}
                    onChange={(e) => setParallelSources(e.target.checked)}
                  />
                  {t("并行选源", "Prepare sources in parallel")}
                </label>
              )}
              {exhausted && (
                <Link
                  className="text-action"
                  to={query("/search", { q: term })}
                >
                  {t("查看全部搜索结果", "See all search results")}
                </Link>
              )}
            </div>
          )}
        </section>
      )}
      {selection && children(selection)}
    </>
  );
}
