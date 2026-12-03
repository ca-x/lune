import { useEffect, useLayoutEffect, useState, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { Button, Card, Form, Image, Input, NoData } from "animal-island-ui";
import { Link, NavLink, Route, Routes, useLocation, useNavigate, useSearchParams } from "react-router-dom";
import { ArrowLeftIcon, ArrowRightIcon, BookmarkIcon, ClockIcon, FilmIcon, LogoutIcon, SearchIcon } from "naive-icons";
import { api, ApiError, message, query, safeMedia, savedFilms, type Collection, type Film, type Session, type Site } from "./api";
import { groupTitles, useCatalogPages } from "./aggregateLibrary";
import KidsScene from "./KidsScene";
import { KidsBrand, KidsFeedback, KidsGridSkeleton } from "./KidsUI";
import { useEnabledSourceKeys, usePluginSources } from "./plugins";
import { useText } from "./preferences";
import { flush } from "./progress";
import { signOut } from "./sessionScope";
import { useProviderPoster } from "./useProviderPoster";
import "./kids.css";

function KidsSearchForm({ initial = "" }: { initial?: string }) {
  const t = useText();
  const navigate = useNavigate();
  function submit(fields: Record<string, unknown>) {
    const term = String(fields.q ?? "").trim();
    if (term) navigate(query("/kids/search", { q: term }));
  }
  return (
    <search className="kids-search" aria-label={t("影视搜索", "Title search")}>
      <Form onFinish={submit} initialValues={{ q: initial }} method="get" action="/kids/search">
        <Form.Item name="q" noStyle>
          <Input className="kids-input" size="large" type="search" name="q" aria-label={t("电影或剧集的名字", "Movie or series title")}
            placeholder={t("找电影或剧集…", "Find a movie or series…")} required maxLength={150}
            autoCapitalize="none" autoCorrect="off" enterKeyHint="search" />
        </Form.Item>
        <Button type="primary" size="large" htmlType="submit" icon={<SearchIcon size={21} aria-hidden />}>{t("搜索", "Search")}</Button>
      </Form>
    </search>
  );
}

function KidsPoster({ film }: { film: Film }) {
  const [failed, setFailed] = useState("");
  const allowed = useEnabledSourceKeys("playback");
  const visible = allowed?.has(film.source) && (!film.poster_source || allowed.has(film.poster_source));
  const src = useProviderPoster(visible ? safeMedia(film.poster) : "");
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

function KidsCatalog() {
  const t = useText();
  const [params, setParams] = useSearchParams();
  const location = useLocation();
  const pageValue = Number(params.get("page"));
  const page = Number.isSafeInteger(pageValue) && pageValue > 0 ? pageValue : 1;
  const sources = usePluginSources("playback");
  const catalog = useCatalogPages(sources.data ?? [], page, "", "");
  const films = groupTitles(catalog.films);
  const pending = sources.isPending || catalog.pending;
  function goToPage(next: number) {
    setParams(next === 1 ? {} : { page: String(next) });
    window.scrollTo({ top: 0, behavior: "instant" });
  }
  return (
    <>
      <header className="kids-welcome">
        <div>
          <h1>{t("今天想看什么？", "What shall we watch?")}</h1>
          <KidsSearchForm />
        </div>
        <KidsScene welcome={location.state?.kidsWelcome === true} />
      </header>
        <section className="kids-catalog" aria-labelledby="kids-catalog-heading">
          <h2 id="kids-catalog-heading">{t("儿童片库", "Kids library")}</h2>
          {sources.isError ? <KidsFeedback retry={() => void sources.refetch()}>{message(sources.error)}</KidsFeedback> : (
            <>
              <KidsSourceNotice failures={catalog.failures} retry={catalog.retry} />
              {films.length ? <KidsGrid films={films} />
                : pending ? <KidsGridSkeleton />
                  : !catalog.failures && <NoData title={t("片库暂时没有影片", "The library is empty")} bordered />}
              {(page > 1 || catalog.pageCount > page) && (
                <nav className="kids-pagination" aria-label={t("片库翻页", "Library pages")}>
                  <Button size="large" disabled={page < 2} onClick={() => goToPage(page - 1)} icon={<ArrowLeftIcon size={20} aria-hidden />}>
                    {t("上一页", "Previous")}
                  </Button>
                  <Button size="large" disabled={page >= catalog.pageCount} onClick={() => goToPage(page + 1)}>
                    <span className="kids-button-label">{t("下一页", "Next")}<ArrowRightIcon size={20} aria-hidden /></span>
                  </Button>
                </nav>
              )}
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
  const result = useQuery({
    queryKey: ["kids-search", user, term, location.key],
    queryFn: ({ signal }) => api<{ results: Film[]; failures?: number }>(query("/api/search", { q: term }), { cache: "no-store", signal }),
    enabled: !!term,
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
        <KidsSearchForm initial={term} key={term} />
      </header>
      {term && <section className="kids-catalog" aria-labelledby="kids-results-heading">
        <h2 id="kids-results-heading">{t("搜索结果", "Search results")}</h2>
        {result.isFetching || result.isPending ? <KidsGridSkeleton label={t("正在找影片…", "Looking for titles…")} />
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
  const url = history ? "/api/playrecords" : "/api/favorites";
  const saved = useQuery({
    queryKey: [url, user, "child"],
    queryFn: ({ signal }) => api<Collection>(url, { signal, cache: "no-store" }),
    staleTime: 0,
  });
  const films = savedFilms(saved.data).filter((film) => sources.data?.some(({ key }) => key === film.source));
  return (
    <>
      <header className="kids-page-heading">
        <h1>{history ? t("看过的影片", "Watch history") : t("我的收藏", "My favorites")}</h1>
      </header>
      {saved.isError ? <KidsFeedback retry={() => void saved.refetch()}>{message(saved.error)}</KidsFeedback>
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
          <Route path="/kids" element={<KidsCatalog key="library" />} />
          <Route path="/kids/search" element={<KidsSearch user={user.username} />} />
          <Route path="/kids/favorites" element={<KidsSaved key="favorites" user={user.username} />} />
          <Route path="/kids/history" element={<KidsSaved key="history" user={user.username} history />} />
          <Route path="/kids/play" element={player} />
        </Routes>
      </main>
    </div>
  );
}
