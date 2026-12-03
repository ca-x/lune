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
import { api, client, query, safeMedia, type Session, type Film } from "./api";
import { usePluginEnabled, useEnabledSourceKeys } from "./plugins";
import {
  preferredSources,
  probeBudget,
  rememberSource,
  sampleLabel,
  selectSmart,
  useProbeMode,
  type Probe,
} from "./smartSources";
import {
  setParallelSources,
  useParallelSources,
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
import { Button, Problem } from "./ui";
import LoadingMascot from "./LoadingMascot";

const MAX_ATTEMPTS = 8;
type Round = {
  tried: string[];
  current?: SourceCandidate;
  film?: Film;
  ready?: number;
  manual?: boolean;
};
type Action =
  | { type: "try"; candidate: SourceCandidate; manual?: boolean }
  | { type: "loaded"; candidate: SourceCandidate; film: Film }
  | { type: "failed"; candidate: SourceCandidate }
  | { type: "ready"; candidate: SourceCandidate; episode: number }
  | { type: "retry" }
  | { type: "revoked" };
function advance(round: Round, action: Action): Round {
  if (action.type === "revoked") return { tried: round.tried };
  if (action.type === "retry") return { tried: [] };
  if (round.ready) return round;
  if (action.type === "try") {
    const key = candidateKey(action.candidate);
    return {
      current: action.candidate,
      manual: action.manual,
      tried: [...new Set([...round.tried, key])],
    };
  }
  // Ignore late network and media callbacks belonging to a previous attempt.
  if (round.current !== action.candidate) return round;
  if (action.type === "loaded") return { ...round, film: action.film };
  if (action.type === "ready") return { ...round, ready: action.episode };
  return { tried: round.tried, manual: round.manual };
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

type Props = {
  title: string;
  term: string;
  year?: string;
  back: ReactNode;
  children: (
    film: Film,
    matches: AggregateMatches,
    startup?: AggregatePlayback,
  ) => ReactNode;
};
export default function AggregatePlayer({
  title,
  term,
  year,
  back,
  children,
}: Props) {
  const t = useText();
  const loc = useLocation();
  const [params, setParams] = useSearchParams();
  const mode = useProbeMode();
  const parallel = useParallelSources() && mode === "desktop";
  const smart = usePluginEnabled("smart-source") === true;
  const permitted = useEnabledSourceKeys("playback");
  const [manualSearch, setManualSearch] = useState(false);
  const findMore = useCallback(() => setManualSearch(true), []);
  const user = client.getQueryData<Session>(["/api/session"])!.username;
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
  const fromCatalog = loc.state?.fromCatalog === true && !!resolved;
  const known = useMemo(() => matchingCandidates(
    resolved ? [resolved, ...hints] : hints,
    title,
    term,
    year,
  ).filter((c) => permitted?.has(c.source)), [resolved, hints, title, term, year, permitted]);
  const [round, dispatch] = useReducer(advance, { tried: [] });
  const { current, film, ready, tried } = round;
  const nextKnown = fromCatalog
    ? known.find((candidate) => !tried.includes(candidateKey(candidate)))
    : undefined;
  const knownCurrent = fromCatalog && !!current && known.some(
    (candidate) => candidateKey(candidate) === candidateKey(current),
  );
  const original = knownCurrent && !!resolved && candidateKey(current) === candidateKey(resolved);
  const needFallbackSearch = fromCatalog && smart && !!permitted?.size &&
    !current && !ready && !round.manual && !nextKnown && tried.length < MAX_ATTEMPTS;
  useEffect(() => {
    if (needFallbackSearch) findMore();
  }, [findMore, needFallbackSearch]);
  const search = useSourceSearch(
    permitted && (manualSearch || (smart && !fromCatalog)) ? term : "",
    true,
  );
  const { progress } = search;
  const candidates = useMemo(
    () =>
      matchingCandidates(
        [...known, ...preferred, ...progress.results],
        title,
        term,
        year,
      ).filter((c) => permitted?.has(c.source)),
    [known, preferred, permitted, progress.results, title, term, year],
  );
  const eligible = candidates.filter((c) => !tried.includes(candidateKey(c)));
  const pending = useRef(eligible);
  pending.current = eligible;
  const hasNext = eligible.length > 0 && tried.length < MAX_ATTEMPTS;
  const allowed =
    current &&
    permitted?.has(current.source) &&
    (ready || smart || round.manual || knownCurrent);
  const startKnown = !!nextKnown && !tried.length;
  const automatic = (smart || startKnown) && !rankError && !round.manual && !current && hasNext;
  const episode = Math.max(
    1,
    Number(params.get("episode") || Number(params.get("index") || 0) + 1) || 1,
  );
  useEffect(() => {
    if (current && !allowed) dispatch({ type: "revoked" });
  }, [current, allowed]);
  useEffect(() => {
    if (!smart) {
      samples.current.clear();
      setOrder([]);
      budget.current.remaining = probeBudget();
    }
  }, [smart]);
  useEffect(() => {
    if (!automatic) return;
    if (nextKnown) {
      dispatch({ type: "try", candidate: nextKnown });
      return;
    }
    const controller = new AbortController();
    const timer = window.setTimeout(
      () => {
        controller.abort();
        setRankError(true);
      },
      parallel ? 5000 : 14500,
    );
    async function choose() {
      const options = pending.current;
      const pinned = (resolved ? [resolved, ...preferred] : preferred)
        .map((c) => options.find((o) => candidateKey(o) === candidateKey(c)))
        .find(Boolean);
      try {
        const ranked = pinned
          ? [pinned]
          : await selectSmart(
              options,
              episode,
              samples.current,
              budget.current,
              controller.signal,
              parallel,
            );
        if (controller.signal.aborted) return;
        const selected = ranked[0];
        if (selected) {
          setOrder(ranked.map(candidateKey));
          dispatch({ type: "try", candidate: selected });
        } else setRankError(true);
      } catch {
        if (!controller.signal.aborted) setRankError(true);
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
    parallel,
    permitted,
    episode,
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
      dispatch({ type: "failed", candidate });
    }, original ? 22_000 : 6500);
    const url = query("/api/detail", {
      source: candidate.source,
      id: candidate.id,
    });
    const tested = samples.current.get(candidateKey(candidate))?.film;
    void (
      tested
        ? Promise.resolve(tested)
        : api<Film>(url, { signal: controller.signal })
    )
      .then((film) => {
        if (controller.signal.aborted) return;
        if (
          film.source !== candidate.source ||
          film.id !== candidate.id ||
          !(
            knownCurrent || matchesTitle(film, title, year) || matchesTitle(film, term, year)
          ) ||
          !film.episodes?.some((url) => safeMedia(url))
        ) {
          dispatch({ type: "failed", candidate });
          return;
        }
        client.setQueryData([url], film);
        dispatch({
          type: "loaded",
          candidate,
          film: knownCurrent && !film.title.trim() ? { ...film, title: candidate.title } : film,
        });
      })
      .catch(() => {
        if (!controller.signal.aborted) dispatch({ type: "failed", candidate });
      })
      .finally(() => window.clearTimeout(deadline));
    return () => {
      window.clearTimeout(deadline);
      controller.abort();
    };
  }, [current, !!allowed, ready, original, knownCurrent, title, term, year]);
  useEffect(() => {
    if (!current || !film || ready) return;
    // Give the catalogue origin time to load through the signed relay after a direct attempt.
    const timer = window.setTimeout(
      () => dispatch({ type: "failed", candidate: current }),
      original ? 30_000 : 12_000,
    );
    return () => window.clearTimeout(timer);
  }, [current, film, ready, original]);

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
    if (["index", "t", "time"].some((name) => updated.has(name))) {
      for (const name of ["index", "t", "time"]) updated.delete(name);
      updated.set("episode", String(ready));
    }
    setParams(updated, {
      replace: true,
      preventScrollReset: true,
      state: {
        ...loc.state,
        resolvedSource: {
          source: film.source,
          id: film.id,
          title,
          source_name: film.source_name,
          year: film.year,
        },
      },
    });
  }, [ready, film, params, setParams, loc.state, title]);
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
  const showParallel = smart && !manual && mode === "desktop";
  return (
    <>
      {!ready && (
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
      {film &&
        allowed &&
        current &&
        children(
          film,
          {
            ...search,
            candidates: presented,
            samples: smart ? samples.current : undefined,
            findMore: fromCatalog ? findMore : undefined,
          },
          ready
            ? undefined
            : {
                autoplay: loc.state?.autoplay !== false,
                onFailure: () =>
                  dispatch({ type: "failed", candidate: current }),
                onReady: (episode) => {
                  dispatch({ type: "ready", candidate: current, episode });
                },
              },
        )}
    </>
  );
}
