import { Fragment, useEffect, useLayoutEffect, useState, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { Button, Card, Form, Image, Input, NoData } from "animal-island-ui";
import { Link, NavLink, Route, Routes, useLocation, useNavigate, useSearchParams } from "react-router-dom";
import { ArrowLeftIcon, ArrowRightIcon, BookmarkIcon, ClockIcon, FilmIcon, LogoutIcon, SearchIcon } from "naive-icons";
import { api, ApiError, message, query, safeMedia, savedFilms, type Collection, type Film, type Session, type Site } from "./api";
import { groupTitles, useCatalogPages } from "./aggregateLibrary";
import { mediaLabels, mediaTypes, useChildContent, type MediaType } from "./childContent";
import KidsScene from "./KidsScene";
import { KidsEntryNotice } from "./KidsLogin";
import { KidsBrand, KidsFeedback, KidsGridSkeleton } from "./KidsUI";
import { useEnabledSourceKeys, usePluginSources } from "./plugins";
import { useText } from "./preferences";
import { flush } from "./progress";
import type { Subject } from "./providerData";
import { signOut } from "./sessionScope";
import { useProviderPoster } from "./useProviderPoster";
import "./kids.css";

function KidsSearchForm({ initial = "", mediaType }: { initial?: string; mediaType?: MediaType }) {
  const t = useText();
  const navigate = useNavigate();
  function submit(fields: Record<string, unknown>) {
    const term = String(fields.q ?? "").trim();
    if (term) navigate(query("/kids/search", { q: term, mediaType }));
  }
  return (
    <search className="kids-search" aria-label={t("影视搜索", "Title search")}>
      <Form onFinish={submit} initialValues={{ q: initial }} method="get" action="/kids/search">
        <Form.Item name="q" noStyle>
          <Input className="kids-input" size="large" type="search" name="q" aria-label={t("影片名称", "Title to search")}
            placeholder={t("搜索影片…", "Find a title…")} required maxLength={150}
            autoCapitalize="none" autoCorrect="off" enterKeyHint="search" />
        </Form.Item>
        <Button type="primary" size="large" htmlType="submit" icon={<SearchIcon size={21} aria-hidden />}>{t("搜索", "Search")}</Button>
      </Form>
    </search>
  );
}

function KidsPoster({ film, image }: { film?: Film; image?: string }) {
  const [failed, setFailed] = useState("");
  const allowed = useEnabledSourceKeys("playback");
  const visible = film && allowed?.has(film.source) && (!film.poster_source || allowed.has(film.poster_source));
  const proxy = useProviderPoster(visible ? safeMedia(film.poster) : "");
  const src = film ? proxy : safeMedia(image);
  return <div className="kids-poster" aria-hidden="true">
    {src && src !== failed ? (
      <Image className="kids-poster-image" key={src} src={src} alt="" color="default" variant="bordered"
        width="100%" height="100%" lazy preview={false} referrerPolicy="no-referrer" decoding="async" onError={() => setFailed(src)} />
    ) : <NoData size="small" variant="simple" title={null} icon={<FilmIcon size={30} />} />}
  </div>;
}

function KidsGrid({ films }: { films: Film[] }) {
  return (
    <ul className="kids-poster-grid" role="list">
      {films.map((film) => (
        <li key={JSON.stringify([film.source, film.id])}>
          <Link to={query("/kids/play", { source: film.source, id: film.id })}>
            <Card className="kids-film-card">
              <KidsPoster film={film} />
              <strong className="kids-film-title" dir="auto">{film.title}</strong>
            </Card>
          </Link>
        </li>
      ))}
    </ul>
  );
}

function KidsSourceNotice({ failures, retry }: { failures: number; retry: () => void }) {
  const t = useText();
  if (!failures) return null;
  return <KidsFeedback role="status" retry={retry}>
    {t(`${failures} 个片源暂时不可用`, `${failures} ${failures === 1 ? "source" : "sources"} unavailable`)}
  </KidsFeedback>;
}

function KidsPagination({ page, hasNext, change }: { page: number; hasNext: boolean; change: (page: number) => void }) {
  const t = useText();
  if (page === 1 && !hasNext) return null;
  return (
    <nav className="kids-pagination" aria-label={t("片库翻页", "Library pages")}>
      <Button size="large" disabled={page < 2} onClick={() => change(page - 1)} icon={<ArrowLeftIcon size={20} aria-hidden />}>
        {t("上一页", "Previous")}
      </Button>
      <Button size="large" disabled={!hasNext} onClick={() => change(page + 1)}>
        <span className="kids-button-label">{t("下一页", "Next")}<ArrowRightIcon size={20} aria-hidden /></span>
      </Button>
    </nav>
  );
}

function KidsSourceCatalog({ page, kind, revision, change }: {
  page: number;
  kind: MediaType;
  revision: string;
  change: (page: number) => void;
}) {
  const t = useText();
  const sources = usePluginSources("playback");
  const catalog = useCatalogPages(sources.data ?? [], page, "", "", false, "source", { mediaType: kind, revision });
  const films = groupTitles(catalog.films);
  if (sources.isError) return <KidsFeedback retry={() => void sources.refetch()}>{message(sources.error)}</KidsFeedback>;
  return (
    <>
      <KidsSourceNotice failures={catalog.failures} retry={catalog.retry} />
      {films.length ? <KidsGrid films={films} />
        : sources.isPending || catalog.pending ? <KidsGridSkeleton />
          : !catalog.failures && <NoData title={t("片库暂时没有影片", "The library is empty")} bordered />}
      <KidsPagination page={page} hasNext={catalog.pageCount > page} change={change} />
    </>
  );
}

function KidsCatalog({ user }: { user: string }) {
  const t = useText();
  const content = useChildContent(user);
  const [params, setParams] = useSearchParams();
  const location = useLocation();
  const allowed = mediaTypes.filter((kind) => content.data?.allowedTypes.includes(kind));
  const kind = allowed.find((kind) => params.get("type") === kind) ?? allowed[0];
  const pageValue = Number(params.get("page"));
  const page = Number.isSafeInteger(pageValue) && pageValue > 0 ? pageValue : 1;
  const sourceMovies = kind === "movie" && params.get("list") === "sources";
  const fromDouban = kind === "movie" && !sourceMovies;
  const movies = useQuery({
    queryKey: ["kids-douban", user, content.data?.revision, page],
    queryFn: ({ signal }) => api<{ items: Subject[]; next?: string }>(query("/api/parental-control/movies", { page, expectedUser: user }), { cache: "no-store", signal }),
    enabled: fromDouban && !content.isError,
    staleTime: 60_000,
    retry: false,
  });
  const suggestions = content.isError ? [] : content.data?.suggestedKeywords ?? [];
  const doubanUnusable = fromDouban && (movies.isError || movies.data?.items.length === 0 && page === 1 && !movies.data.next);
  function goToPage(next: number, sources = sourceMovies) {
    const target = new URLSearchParams();
    if (kind) target.set("type", kind);
    if (sources) target.set("list", "sources");
    if (next !== 1) target.set("page", String(next));
    setParams(target);
    window.scrollTo({ top: 0, behavior: "instant" });
  }
  return (
    <>
      <header className="kids-welcome">
        <div>
          <h1>{t("今天想看什么？", "What shall we watch?")}</h1>
          <KidsSearchForm />
          {suggestions.length > 0 && (
            <nav className="kids-suggestions" aria-label={t("推荐搜索", "Suggested searches")}>
              <h2>{t("试着搜搜看", "Try searching for")}</h2>
              <ul role="list">{suggestions.map((word) => (
                <li key={word}><Link className="kids-quiet" to={query("/kids/search", { q: word })} dir="auto">{word}</Link></li>
              ))}</ul>
            </nav>
          )}
        </div>
        <KidsScene welcome={location.state?.kidsWelcome === true} />
      </header>
      <section className="kids-catalog" aria-labelledby="kids-catalog-heading">
        <div className="kids-catalog-head">
          <h2 id="kids-catalog-heading">{fromDouban && !doubanUnusable ? t("豆瓣电影推荐", "Movies from Douban") : kind ? t(...mediaLabels[kind]) : t("儿童片库", "Kids library")}</h2>
          {!content.isError && !doubanUnusable && kind === "movie" && <Link className="kids-quiet" to={query("/kids", { type: kind, list: fromDouban ? "sources" : undefined })}>
            {fromDouban ? t("更多电影", "More movies") : t("豆瓣电影", "Douban movies")}
          </Link>}
        </div>
        {!content.isError && allowed.length > 1 && (
          <nav className="kids-types" aria-label={t("影片类型", "Video types")}>
            {allowed.map((type) => <Link className="kids-quiet" key={type} to={query("/kids", { type })} aria-current={type === kind ? "page" : undefined}>{t(...mediaLabels[type])}</Link>)}
          </nav>
        )}
        {content.isError ? <KidsFeedback retry={() => void content.refetch()}>{message(content.error)}</KidsFeedback>
          : content.isPending ? <KidsGridSkeleton />
          : !kind ? <NoData title={t("还没有开启的影视类型", "No video types are available yet")} bordered />
          : !fromDouban ? <KidsSourceCatalog page={page} kind={kind} revision={content.data.revision} change={goToPage} />
          : doubanUnusable ? <>
            <KidsFeedback role="status" retry={() => void movies.refetch()}>{t("豆瓣暂时没有可显示的电影。", "Douban has no movies to display right now.")}</KidsFeedback>
            <KidsSourceCatalog page={1} kind={kind} revision={content.data.revision} change={(next) => goToPage(next, true)} />
          </>
          : !movies.data ? <KidsGridSkeleton /> : (
            <>
              {movies.data.items.length > 0 ? <ul className="kids-poster-grid" role="list">
                {movies.data.items.map((item) => (
                  <li key={item.id}>
                    <Link to={query("/kids/search", { q: item.title, mediaType: "movie" })}>
                      <Card className="kids-film-card">
                        <KidsPoster image={item.image} />
                        <strong className="kids-film-title" dir="auto">{item.title}</strong>
                      </Card>
                    </Link>
                  </li>
                ))}
              </ul> : <NoData title={t("这里暂时没有电影", "No movies here yet")} bordered />}
              <KidsPagination page={page} hasNext={!!movies.data.next} change={goToPage} />
            </>
          )}
      </section>
    </>
  );
}

function KidsSearch({ user }: { user: string }) {
  const t = useText();
  const location = useLocation();
  const [params] = useSearchParams();
  const term = params.get("q")?.trim() ?? "";
  const content = useChildContent(user);
  const requested = params.get("mediaType");
  const mediaType = content.data?.allowedTypes.find((kind) => kind === requested);
  const kindDenied = !!requested && content.isSuccess && !mediaType;
  const result = useQuery({
    queryKey: ["kids-search", user, term, mediaType, content.data?.revision, location.key],
    queryFn: ({ signal }) => api<{ results: Film[]; failures?: number }>(query("/api/search", { q: term, mediaType, expectedUser: user }), { cache: "no-store", signal }),
    enabled: !!term && content.isSuccess && !kindDenied,
    staleTime: 0,
    gcTime: 0,
    retry: false,
    refetchOnWindowFocus: "always",
    refetchOnMount: "always",
  });
  const blocked = result.error instanceof ApiError && result.error.status === 403;
  const films = groupTitles(result.data?.results ?? []);
  const failures = result.data?.failures ?? 0;
  return (
    <>
      <header className="kids-page-heading">
        <h1>{t("找一找", "Find a title")}</h1>
        <KidsSearchForm initial={term} mediaType={mediaType} key={term} />
      </header>
      {term && <section className="kids-catalog" aria-labelledby="kids-results-heading">
        <h2 id="kids-results-heading">{t("搜索结果", "Search results")}</h2>
        {content.isError ? <KidsFeedback retry={() => void content.refetch()}>{message(content.error)}</KidsFeedback>
          : kindDenied ? <KidsFeedback>{t("这个影视类型尚未开启。", "This video type is turned off.")}</KidsFeedback>
          : result.isPending ? <KidsGridSkeleton label={t("正在找影片…", "Looking for titles…")} />
          : blocked ? <KidsFeedback>{t("这个关键词暂时不能搜索。", "This search term isn’t available right now.")}</KidsFeedback>
            : result.isError ? <KidsFeedback retry={() => void result.refetch()}>{message(result.error)}</KidsFeedback>
              : <>
                <KidsSourceNotice failures={failures} retry={() => void result.refetch()} />
                {films.length > 0 ? <KidsGrid films={films} /> : failures === 0 && (
                  <NoData variant="search" title={t("没找到这部影片", "We couldn’t find that title")} role="status" bordered />
                )}
              </>}
      </section>}
    </>
  );
}

function KidsSaved({ user, history = false }: { user: string; history?: boolean }) {
  const t = useText();
  const sources = usePluginSources("playback");
  const content = useChildContent(user);
  const url = history ? "/api/playrecords" : "/api/favorites";
  const saved = useQuery({
    queryKey: [url, user, "child", content.data?.revision],
    queryFn: ({ signal }) => api<Collection>(query(url, { expectedUser: user }), { signal, cache: "no-store" }),
    enabled: content.isSuccess,
    staleTime: 0,
  });
  const films = savedFilms(saved.data).filter((film) => sources.data?.some(({ key }) => key === film.source));
  return (
    <>
      <header className="kids-page-heading">
        <h1>{history ? t("看过的影片", "Watch history") : t("我的收藏", "My favorites")}</h1>
      </header>
      {content.isError ? <KidsFeedback retry={() => void content.refetch()}>{message(content.error)}</KidsFeedback>
        : saved.isError ? <KidsFeedback retry={() => void saved.refetch()}>{message(saved.error)}</KidsFeedback>
        : sources.isError ? <KidsFeedback retry={() => void sources.refetch()}>{message(sources.error)}</KidsFeedback>
          : films.length ? <KidsGrid films={films} />
            : saved.isFetching || saved.isPending || sources.isPending ? <KidsGridSkeleton />
              : <NoData title={history ? t("你还没有看过影片", "You haven’t watched any titles yet") : t("你还没有收藏影片", "You haven’t saved any titles yet")} bordered />}
    </>
  );
}

export default function KidsArea({ user, site, player }: { user: Session; site: Site; player: ReactNode }) {
  const t = useText();
  const navigate = useNavigate();
  const { pathname } = useLocation();
  const content = useChildContent(user.username);
  const time = useQuery({
    queryKey: ["/api/parental-control/time", user.username],
    queryFn: ({ signal }) => api<{ remainingSeconds: number }>(
      query("/api/parental-control/time", { expectedUser: user.username }), { cache: "no-store", signal }),
    staleTime: 0,
    refetchOnWindowFocus: "always",
    refetchInterval: state => state.state.data?.remainingSeconds === 0 ? 8_000 : 30_000,
    retry: false,
  });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useLayoutEffect(() => {
    window.scrollTo({ top: 0, behavior: "instant" });
  }, [pathname]);
  useEffect(() => {
    const sync = () => { void flush(user.username, true); };
    sync();
    window.addEventListener("online", sync);
    return () => window.removeEventListener("online", sync);
  }, [user.username]);
  const playbackSources = usePluginSources("playback");
  const refreshSources = playbackSources.refetch;
  const revision = content.data?.revision;
  useEffect(() => {
    if (revision !== undefined) void refreshSources();
  }, [revision, refreshSources]);

  async function logout() {
    setBusy(true);
    setError("");
    try {
      await signOut();
      navigate("/kids?method=local", { replace: true });
    } catch (error) {
      setError(message(error));
      setBusy(false);
    }
  }

  if (time.data?.remainingSeconds === 0) {
    return <KidsEntryNotice site={site} interactive busy={busy} error={error || (time.isError ? message(time.error) : "")}
      title={t("和小螃蟹一起休息吧！", "Take a break with Little Crab!")}
      detail={t("今天的观看时间用完啦。伸伸懒腰，喝口水，再去看看窗外吧。", "That’s all for today. Stretch, have a drink of water and see what’s outside!")}
      exit={() => void logout()}
      action={<Button size="large" disabled={busy || time.isFetching} onClick={() => void time.refetch()}>
        {t("看看还有没有时间", "Check viewing time")}
      </Button>} />;
  }
  const links = [
    ["/kids", t("片库", "Library"), FilmIcon],
    ["/kids/search", t("搜索", "Search"), SearchIcon],
    ["/kids/favorites", t("收藏", "Favorites"), BookmarkIcon],
    ["/kids/history", t("历史", "History"), ClockIcon],
  ] as const;
  return (
    <div className="kids-space">
      <a className="skip" href="#kids-content">{t("跳至内容", "Skip to content")}</a>
      <header className="kids-top kids-frame">
        <Link to="/kids" className="kids-brand" aria-label={t("儿童片库首页", "Kids library home")}><KidsBrand name={site.SiteName} /></Link>
        <nav className="kids-nav" aria-label={t("儿童导航", "Kids navigation")}>
          {links.map(([href, label, Icon]) => <NavLink key={href} to={href} end><Icon size={21} aria-hidden />{label}</NavLink>)}
        </nav>
        <Button className="kids-logout" size="large" disabled={busy} onClick={() => void logout()} icon={<LogoutIcon size={20} aria-hidden />}>
          {busy ? t("正在退出…", "Signing out…") : t("退出", "Sign out")}
        </Button>
      </header>
      <main id="kids-content" tabIndex={-1} className={`kids-frame kids-main${pathname === "/kids/play" ? " kids-play" : ""}`}>
        {error && <KidsFeedback>{error}</KidsFeedback>}
        <Routes>
          <Route path="/kids" element={<KidsCatalog user={user.username} />} />
          <Route path="/kids/search" element={<KidsSearch user={user.username} />} />
          <Route path="/kids/favorites" element={<KidsSaved key="favorites" user={user.username} />} />
          <Route path="/kids/history" element={<KidsSaved key="history" user={user.username} history />} />
          <Route path="/kids/play" element={content.isError ? <KidsFeedback retry={() => void content.refetch()}>{message(content.error)}</KidsFeedback>
            : time.isError && !time.data ? <KidsFeedback retry={() => void time.refetch()}>{message(time.error)}</KidsFeedback>
            : content.isPending || time.isPending ? <KidsGridSkeleton /> : <Fragment key={revision}>{player}</Fragment>} />
        </Routes>
      </main>
    </div>
  );
}
