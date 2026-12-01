import { useEffect, useState, useRef, useLayoutEffect } from "react";
import {
  SearchField,
  Input,
  Button as SearchButton,
} from "react-aria-components";
import {
  Link,
  useLocation,
  useNavigationType,
  useNavigate,
  useSearchParams,
} from "react-router-dom";
import {
  SlidersHorizontal,
  ArrowRight,
  Search as SearchIcon,
  Bookmark,
  Check,
  ChevronLeft,
  ChevronRight,
  X,
  Clock3,
  Play,
  Trash2,
} from "lucide-react";
import {
  deleteMedia,
  client,
  filmLink,
  message,
  post,
  query,
  safeMedia,
  savedFilms,
  useApi,
  type Collection,
  type Film,
  type Listing,
  type Site,
  type Session,
  type Source,
} from "./api";
import { Button, Empty, Grid, More, Poster, Problem, Waiting } from "./ui";

import { CategoryLinks } from "./collections";
import { useSourceSearch } from "./useSourceSearch";
import { useText } from "./preferences";

type Category = { type_id: string | number; type_name: string };
function Spotlight({ films }: { films: Film[] }) {
  const t = useText(),
    [index, setIndex] = useState(0),
    [failed, setFailed] = useState("");
  const active = index % films.length,
    film = films[active],
    src = safeMedia(film.poster);
  const step = (offset: number) =>
    setIndex((i) => (i + films.length + offset) % films.length);
  return (
    <section
      className="spotlight"
      aria-label={t("片库焦点", "In focus")}
      onKeyDown={(event) => {
        if (event.altKey || event.ctrlKey || event.metaKey || films.length < 2)
          return;
        if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
          event.preventDefault();
          step(event.key === "ArrowLeft" ? -1 : 1);
        }
      }}
    >
      <div
        className="spotlight-art"
        aria-hidden="true"
        key={film.source + film.id}
      >
        {src && failed !== src ? (
          <img
            src={src}
            alt=""
            fetchPriority="high"
            onError={() => setFailed(src)}
          />
        ) : (
          <span>{Array.from(film.title)[0]}</span>
        )}
      </div>
      <div className="spotlight-copy">
        <div className="spotlight-label">
          <i />
          {t("片库焦点", "In focus")}
        </div>
        <h2>{film.title}</h2>
        <div className="spotlight-meta">
          {[film.year, film.type_name, film.source_name]
            .filter(Boolean)
            .join(" · ")}
        </div>
        {film.desc && <p>{film.desc}</p>}
        <Link
          to={filmLink(film)}
          state={{ autoplay: true }}
          className="spotlight-play"
        >
          <Play size={16} fill="currentColor" />
          {t("播放", "Play")}
        </Link>
      </div>
      {films.length > 1 && (
        <div className="spotlight-controls">
          <button
            type="button"
            onClick={() => step(-1)}
            aria-label={t("上一部焦点影片", "Previous featured title")}
          >
            <ChevronLeft size={18} />
          </button>
          <span aria-live="polite" aria-atomic="true">
            {active + 1} <b>/</b> {films.length}
            <span className="sr-only"> · {film.title}</span>
          </span>
          <button
            type="button"
            onClick={() => step(1)}
            aria-label={t("下一部焦点影片", "Next featured title")}
          >
            <ChevronRight size={18} />
          </button>
        </div>
      )}
    </section>
  );
}
function ContinueShelf({ records }: { records?: Collection }) {
  const t = useText(),
    films = savedFilms(records).slice(0, 12);
  const rail = useRef<HTMLDivElement>(null);
  const [edges, setEdges] = useState({ left: false, right: false });
  useEffect(() => {
    const el = rail.current;
    if (!el) return;
    const measure = () =>
      setEdges({
        left: el.scrollLeft > 2,
        right: el.scrollWidth - el.clientWidth - el.scrollLeft > 2,
      });
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    measure();
    el.addEventListener("scroll", measure, { passive: true });
    return () => {
      observer.disconnect();
      el.removeEventListener("scroll", measure);
    };
  }, [films.length]);
  const move = (direction: number) => {
    const el = rail.current;
    if (el)
      el.scrollBy({
        left: direction * el.clientWidth * 0.85,
        behavior: matchMedia("(prefers-reduced-motion: reduce)").matches
          ? "instant"
          : "smooth",
      });
  };
  if (!films.length) return null;
  return (
    <section
      className="library-section continue-section"
      aria-labelledby="continue-heading"
    >
      <header className="section-head">
        <h2 id="continue-heading">{t("继续观看", "Continue watching")}</h2>
        <div className="shelf-tools">
          {(edges.left || edges.right) && (
            <>
              <button
                className="shelf-step"
                type="button"
                disabled={!edges.left}
                onClick={() => move(-1)}
                aria-label={t("向前浏览", "Scroll back")}
              >
                <ChevronLeft size={18} />
              </button>
              <button
                className="shelf-step"
                type="button"
                disabled={!edges.right}
                onClick={() => move(1)}
                aria-label={t("向后浏览", "Scroll forward")}
              >
                <ChevronRight size={18} />
              </button>
            </>
          )}
          <More to="/history">{t("全部", "View all")}</More>
        </div>
      </header>
      <div className="continue-grid" ref={rail}>
        {films.map((f) => {
          const record = records?.[`${f.source}+${f.id}`],
            remaining = record?.total_time
              ? Math.ceil((record.total_time - (record.play_time || 0)) / 60)
              : 0;
          return (
            <Link
              className="continue-item"
              state={{ autoplay: true }}
              key={`${f.source}+${f.id}`}
              to={filmLink(f)}
            >
              <Poster film={f} />
              <span>
                <strong>{f.title}</strong>
                <small>
                  {[
                    f.remarks,
                    remaining > 0
                      ? t(`剩余 ${remaining} 分钟`, `${remaining} min left`)
                      : f.source_name,
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </small>
                {!!record?.total_time && (
                  <progress
                    aria-label={t("观看进度", "Watch progress")}
                    value={Math.max(0, record.play_time || 0)}
                    max={record.total_time}
                  />
                )}
              </span>
              <Play size={16} fill="currentColor" />
            </Link>
          );
        })}
      </div>
    </section>
  );
}

export function Browse({ admin, site }: { admin: boolean; site: Site }) {
  const t = useText(),
    [params, setParams] = useSearchParams();
  const sources = useApi<Source[]>("/api/sources");
  const history = useApi<Collection>("/api/playrecords");
  const source =
    sources.data?.find((s) => s.key === params.get("source")) ||
    sources.data?.[0];
  const category = params.get("type_id") || "",
    page = Math.max(1, Number(params.get("page")) || 1);
  const categories = useApi<{ categories: Category[] }>(
    query("/api/source-browser/categories", { source: source?.key }),
    !!source,
  );
  const term = params.get("q") || "",
    sort = params.get("sort") || "source",
    year = params.get("year") || "";
  const [showFilters, setShowFilters] = useState(
    !!(term || year || sort !== "source"),
  );
  const list = useApi<Listing>(
    query(term ? "/api/source-browser/search" : "/api/source-browser/list", {
      source: source?.key,
      ...(term ? { q: term } : { type_id: category }),
      page,
    }),
    !!source,
  );
  function filter(values: Record<string, string>) {
    const next = new URLSearchParams(params);
    next.set("source", source?.key || "");
    for (const [k, v] of Object.entries(values)) {
      if (v) next.set(k, v);
      else next.delete(k);
    }
    setParams(next);
  }
  const items = (list.data?.items || []).filter(
    (f) => !year || String(f.year) === year,
  );
  if (sort === "title" || sort === "title-desc") {
    const byTitle = new Intl.Collator(t("zh-CN", "en"), { numeric: true });
    items.sort((a, b) =>
      sort === "title"
        ? byTitle.compare(a.title, b.title)
        : byTitle.compare(b.title, a.title),
    );
  }
  if (sort === "newest" || sort === "oldest")
    items.sort((a, b) => {
      const left = Number(a.year) || 0,
        right = Number(b.year) || 0;
      if (!left || !right) return Number(!left) - Number(!right);
      return sort === "newest" ? right - left : left - right;
    });
  const years = [
    ...new Set(
      [
        year,
        ...(list.data?.items || []).map((f) => String(f.year || "")),
      ].filter(Boolean),
    ),
  ]
    .sort()
    .reverse();
  const catalog = source
    ? items.map((f) => ({ ...f, source: source.key, source_name: source.name }))
    : [];
  const landing =
    !category && !term && !year && page === 1 && sort === "source";
  const featured = landing ? catalog.slice(0, 5) : [];
  return (
    <>
      <header className="page-intro library-intro">
        <div>
          <h1>{t("片库", "Library")}</h1>
          {site.Announcement && <p>{site.Announcement}</p>}
        </div>
        <SearchBox />
      </header>
      {featured.length > 0 ? (
        <Spotlight key={source?.key} films={featured} />
      ) : landing && (sources.isPending || (source && list.isPending)) ? (
        <div className="spotlight spotlight-loading" aria-hidden="true">
          <i />
          <i />
        </div>
      ) : null}
      <ContinueShelf records={history.data} />
      <CategoryLinks site={site} />
      <section className="library-section catalog-section">
        <div className="section-head">
          <h2>{t("浏览影片", "Browse titles")}</h2>
          {(sources.data?.length || 0) > 0 && (
            <div className="browse-options">
              <button
                className="icon-btn"
                aria-label={t("筛选与排序", "Filter and sort")}
                title={t("筛选与排序", "Filter and sort")}
                aria-expanded={showFilters}
                aria-controls="browse-filters"
                onClick={() => setShowFilters(!showFilters)}
              >
                <SlidersHorizontal size={17} />
              </button>
              <select
                aria-label={t("影视源", "Video source")}
                value={source?.key}
                onChange={(e) => setParams({ source: e.target.value })}
              >
                {sources.data?.map((s) => (
                  <option value={s.key} key={s.key}>
                    {s.name}
                  </option>
                ))}
              </select>
            </div>
          )}
        </div>
        {sources.isPending ? (
          <Waiting />
        ) : sources.isError ? (
          <Problem retry={() => sources.refetch()}>
            {message(sources.error)}
          </Problem>
        ) : !source ? (
          <div className="first-run">
            <div>
              <h2>{t("片库还没有影视源", "Your library is empty")}</h2>
              <p>
                {admin
                  ? t(
                      "添加一个影视源，即可浏览影片和搜索片名。",
                      "Add a video source to browse and search titles.",
                    )
                  : t(
                      "管理员添加影视源后，影片会显示在这里。",
                      "Titles will appear when the administrator adds a source.",
                    )}
              </p>
              {admin && (
                <Link to="/admin" className="primary">
                  {t("配置影视源", "Configure sources")}
                  <ChevronRight size={17} />
                </Link>
              )}
            </div>
          </div>
        ) : (
          <>
            {showFilters && (
              <div id="browse-filters" className="browse-filters">
                <form
                  key={term + source.key}
                  onSubmit={(e) => {
                    e.preventDefault();
                    filter({
                      q: String(
                        new FormData(e.currentTarget).get("query") || "",
                      ).trim(),
                      type_id: "",
                      year: "",
                      page: "1",
                    });
                  }}
                >
                  <label>
                    {t("在此片源中搜索", "Search this source")}
                    <input name="query" type="search" defaultValue={term} />
                  </label>
                  <Button className="secondary" type="submit">
                    {t("搜索", "Search")}
                  </Button>
                </form>
                <label>
                  {t("本页排序", "Sort this page")}
                  <select
                    value={sort}
                    onChange={(e) => filter({ sort: e.target.value })}
                  >
                    <option value="source">
                      {t("片源顺序", "Source order")}
                    </option>
                    <option value="title">{t("片名正序", "Title A–Z")}</option>
                    <option value="title-desc">
                      {t("片名倒序", "Title Z–A")}
                    </option>
                    <option value="newest">
                      {t("年份从新到旧", "Newest first")}
                    </option>
                    <option value="oldest">
                      {t("年份从旧到新", "Oldest first")}
                    </option>
                  </select>
                </label>
                <label>
                  {t("本页年份", "Year on this page")}
                  <select
                    value={year}
                    onChange={(e) => filter({ year: e.target.value })}
                  >
                    <option value="">{t("全部年份", "All years")}</option>
                    {years.map((y) => (
                      <option key={y}>{y}</option>
                    ))}
                  </select>
                </label>
              </div>
            )}
            {!!categories.data?.categories.length && (
              <div className="filter-row" aria-label={t("分类", "Categories")}>
                <button
                  aria-pressed={!category}
                  className={!category ? "chosen" : ""}
                  onClick={() =>
                    filter({ type_id: "", q: "", year: "", page: "1" })
                  }
                >
                  {t("全部", "All")}
                </button>
                {categories.data.categories.map((c) => (
                  <button
                    key={c.type_id}
                    aria-pressed={String(c.type_id) === category}
                    className={String(c.type_id) === category ? "chosen" : ""}
                    onClick={() =>
                      filter({
                        type_id: String(c.type_id),
                        q: "",
                        year: "",
                        page: "1",
                      })
                    }
                  >
                    {c.type_name}
                  </button>
                ))}
              </div>
            )}
            {list.isPending ? (
              <Waiting />
            ) : list.isError ? (
              <Problem retry={() => list.refetch()}>
                {message(list.error)}
              </Problem>
            ) : items.length ? (
              <Grid films={catalog} />
            ) : (
              <Empty title={t("本页暂无影片", "No titles on this page")} />
            )}
            {list.data && list.data.meta.pagecount > 1 && (
              <div className="pagination">
                <Button
                  className="secondary"
                  disabled={page <= 1}
                  onClick={() => filter({ page: String(page - 1) })}
                >
                  <ChevronLeft size={16} />
                  {t("上一页", "Previous")}
                </Button>
                <span>
                  {page} / {list.data.meta.pagecount}
                </span>
                <Button
                  className="secondary"
                  disabled={page >= list.data.meta.pagecount}
                  onClick={() => filter({ page: String(page + 1) })}
                >
                  {t("下一页", "Next")}
                  <ChevronRight size={16} />
                </Button>
              </div>
            )}
          </>
        )}
      </section>
    </>
  );
}
type ReturnPosition = { scroll: number; href: string };
function recentKey() {
  return [
    "viewed-search-titles",
    client.getQueryData<Session>(["/api/session"])?.username,
  ];
}
function SearchResults({ films }: { films: Film[] }) {
  const t = useText(),
    location = useLocation(),
    navigation = useNavigationType(),
    [params, setParams] = useSearchParams();
  const source = params.get("source") || "";
  const [view, setView] = useState(() => {
    try {
      return localStorage.getItem("lune.resultView") === "list"
        ? "list"
        : "grid";
    } catch {
      return "grid";
    }
  });
  const root = useRef<HTMLDivElement>(null),
    restored = useRef(false);
  const returnKey = ["search-return", location.key];
  const position =
    navigation === "POP"
      ? client.getQueryData<ReturnPosition>(returnKey)
      : undefined;
  const sources = new Map(films.map((f) => [f.source, f.source_name]));
  const filtered = source ? films.filter((f) => f.source === source) : films;
  const restoredIndex = position
    ? filtered.findIndex((f) => filmLink(f) === position.href)
    : -1;
  useLayoutEffect(() => {
    if (!position || restored.current || restoredIndex < 0) return;
    const target = Array.from(
      root.current?.querySelectorAll<HTMLAnchorElement>(".film-card") || [],
    ).find((link) => link.getAttribute("href") === position.href);
    if (!target) return;
    restored.current = true;
    target.focus({ preventScroll: true });
    window.scrollTo({ top: position.scroll, behavior: "instant" });
  }, [position, restoredIndex]);
  function remember(target: EventTarget) {
    const href =
      target instanceof Element
        ? target.closest("a.film-card")?.getAttribute("href")
        : null;
    if (!href) return;
    const film = filtered.find((f) => filmLink(f) === href);
    if (!film) return;
    client.setQueryData(returnKey, { scroll: window.scrollY, href });
    client.setQueryData<Film[]>(recentKey(), (old) =>
      [film, ...(old || []).filter((f) => filmLink(f) !== href)].slice(0, 8),
    );
  }
  return (
    <>
      <div className="result-controls">
        {(sources.size > 1 || source) && (
          <label className="inline-label">
            {t("来源", "Source")}
            <select
              value={source}
              onChange={(e) => {
                const next = new URLSearchParams(params);
                if (e.target.value) next.set("source", e.target.value);
                else next.delete("source");
                setParams(next, { replace: true, preventScrollReset: true });
              }}
            >
              <option value="">{t("全部来源", "All sources")}</option>
              {source && !sources.has(source) && (
                <option value={source}>{source}</option>
              )}
              {Array.from(sources, ([key, name]) => (
                <option key={key} value={key}>
                  {name}
                </option>
              ))}
            </select>
          </label>
        )}
        <label className="inline-label">
          {t("布局", "Layout")}
          <select
            value={view}
            onChange={(e) => {
              setView(e.target.value);
              try {
                localStorage.setItem("lune.resultView", e.target.value);
              } catch {
                /* private mode */
              }
            }}
          >
            <option value="grid">{t("海报", "Posters")}</option>
            <option value="list">{t("列表", "List")}</option>
          </select>
        </label>
      </div>
      <div
        ref={root}
        className={view === "list" ? "results-list" : ""}
        onClickCapture={(e) => remember(e.target)}
      >
        {filtered.length ? (
          <Grid
            films={filtered}
            initialLimit={Math.max(48, restoredIndex + 1)}
            searchFrom={location.pathname + location.search}
          />
        ) : (
          <Empty
            title={t("该来源暂无结果", "No results from this source yet")}
          />
        )}
      </div>
    </>
  );
}
function ResultSet({ term, fluid }: { term: string; fluid: boolean }) {
  const t = useText(),
    { progress, retry } = useSourceSearch(term, fluid);
  const count = progress.results.length;
  return (
    <section className="library-section search-results">
      <header className="section-head">
        <h2>{t("搜索结果", "Search results")}</h2>
        <div className="search-status" role="status">
          {progress.finished
            ? t(
                `${count} 项结果`,
                `${count} ${count === 1 ? "result" : "results"}`,
              )
            : progress.total
              ? t(
                  `已搜索 ${progress.done} / ${progress.total} 个源`,
                  `${progress.done} / ${progress.total} sources checked`,
                )
              : t("正在搜索…", "Searching…")}
          {!progress.finished && progress.total > 0 && (
            <progress
              aria-hidden="true"
              value={progress.done}
              max={progress.total}
            />
          )}
        </div>
      </header>
      {progress.error && <Problem retry={retry}>{progress.error}</Problem>}
      {progress.failures > 0 && (
        <Problem retry={retry}>
          {t(
            `${progress.failures} 个源暂时不可用`,
            `${progress.failures} ${progress.failures === 1 ? "source" : "sources"} unavailable`,
          )}
        </Problem>
      )}
      {count > 0 ? (
        <SearchResults films={progress.results} />
      ) : progress.finished && !progress.error && !progress.failures ? (
        <Empty
          title={t("没有找到匹配的影片", "No matching titles")}
          hint={t(
            "试试更短的片名，或换个关键词。",
            "Try a shorter title or a different search term.",
          )}
        />
      ) : (
        !progress.finished && (
          <div className="search-skeleton" aria-hidden="true">
            <i />
            <i />
            <i />
            <i />
          </div>
        )
      )}
    </section>
  );
}
export function SearchView({ site }: { site: Site }) {
  const [params, setParams] = useSearchParams(),
    term = params.get("q")?.trim() || "",
    t = useText();
  const history = useApi<string[]>("/api/searchhistory"),
    records = useApi<Collection>("/api/playrecords", !term);
  const recent = Array.from(
    new Map(
      [
        ...(client.getQueryData<Film[]>(recentKey()) || []),
        ...savedFilms(records.data),
      ].map((f) => [filmLink(f), f]),
    ).values(),
  ).slice(0, 6);
  useEffect(() => {
    if (term)
      void post<string[]>("/api/searchhistory", { keyword: term })
        .then((items) => client.setQueryData(["/api/searchhistory"], items))
        .catch(() => {});
  }, [term]);
  return (
    <>
      <header className="page-intro search-intro">
        <h1>{t("搜索", "Search")}</h1>
        <SearchBox initial={term} key={term} />
      </header>
      {term ? (
        <ResultSet key={term} term={term} fluid={site.FluidSearch !== false} />
      ) : (
        <>
          {!!history.data?.length && (
            <section className="library-section search-history">
              <h2>{t("最近搜索", "Recent searches")}</h2>
              <div className="filter-row">
                {history.data.map((k) => (
                  <button key={k} onClick={() => setParams({ q: k })}>
                    <Clock3 size={15} />
                    {k}
                  </button>
                ))}
              </div>
            </section>
          )}
          {recent.length > 0 ? (
            <section className="library-section">
              <div className="section-head">
                <h2>{t("最近浏览", "Recently viewed")}</h2>
              </div>
              <Grid films={recent} />
            </section>
          ) : (
            !history.data?.length && (
              <div className="search-help">
                <SearchIcon size={26} />
                <p>
                  {t(
                    "输入片名，同时搜索已启用的影视源。",
                    "Enter a title to search across your enabled video sources.",
                  )}
                </p>
                <More to="/">{t("浏览片库", "Browse library")}</More>
              </div>
            )
          )}
        </>
      )}
    </>
  );
}

export function Personal({ kind }: { kind: "favorites" | "playrecords" }) {
  const t = useText(),
    history = kind === "playrecords",
    url = "/api/" + kind,
    rows = useApi<Collection>(url),
    [manage, setManage] = useState(false),
    [error, setError] = useState("");
  const films = savedFilms(rows.data);
  async function remove(key: string) {
    try {
      await deleteMedia(url, key);
      await client.invalidateQueries({ queryKey: [url] });
    } catch (e) {
      setError(message(e));
    }
  }
  return (
    <>
      <div className="page-intro">
        <h1>
          {history
            ? t("观看历史", "Watch history")
            : t("我的收藏", "Favorites")}
        </h1>
        {!!films.length && (
          <Button className="secondary" onClick={() => setManage(!manage)}>
            {manage ? <Check size={16} /> : <Trash2 size={16} />}
            {manage ? t("完成", "Done") : t("管理", "Manage")}
          </Button>
        )}
      </div>
      {error && <Problem>{error}</Problem>}
      {rows.isPending ? (
        <Waiting />
      ) : rows.isError ? (
        <Problem retry={() => rows.refetch()}>{message(rows.error)}</Problem>
      ) : !films.length ? (
        <Empty
          title={
            history
              ? t("暂无观看记录", "No watch history yet")
              : t("还没有收藏影片", "No favorites yet")
          }
          hint={
            history
              ? t(
                  "播放影片后，可在此继续观看。",
                  "Resume titles here after you start watching.",
                )
              : t(
                  "在播放页点击收藏，即可把影片加入片单。",
                  "Save titles from the player to find them here.",
                )
          }
        />
      ) : !manage ? (
        <Grid films={films} />
      ) : (
        <div className="record-list">
          {films.map((f) => (
            <div key={f.source + f.id}>
              <Bookmark size={16} />
              <span>
                {f.title} <small>{f.source_name}</small>
              </span>
              <button
                className="icon-btn"
                aria-label={t("移除 ", "Remove ") + f.title}
                onClick={() => remove(`${f.source}+${f.id}`)}
              >
                <Trash2 size={17} />
              </button>
            </div>
          ))}
        </div>
      )}
    </>
  );
}

export function SearchBox({ initial = "" }: { initial?: string }) {
  const t = useText(),
    nav = useNavigate(),
    loc = useLocation(),
    field = useRef<HTMLInputElement>(null);
  const [value, setValue] = useState(initial);
  const submit = () => {
    const term = value.trim();
    if (term) nav(query("/search", { q: term }));
  };
  const clear = () => {
    setValue("");
    if (initial) nav("/search", { state: { focusSearch: true } });
    else field.current?.focus();
  };
  useEffect(() => {
    if (loc.state?.focusSearch) field.current?.focus();
  }, [loc.key, loc.state]);
  return (
    <SearchField
      className="search-box"
      aria-label={t("搜索片名", "Search titles")}
      value={value}
      onChange={setValue}
      onSubmit={submit}
      onClear={clear}
    >
      <SearchIcon size={19} aria-hidden="true" />
      <Input
        ref={field}
        name="q"
        maxLength={150}
        enterKeyHint="search"
        placeholder={t("搜索电影、剧集…", "Search movies and series…")}
        onKeyDown={(e) => {
          if (e.key === "Escape" && !e.nativeEvent.isComposing) {
            e.preventDefault();
            e.stopPropagation();
            clear();
          }
        }}
      />
      {(value || initial) && (
        <SearchButton
          slot={null}
          className="search-clear"
          aria-label={t("清除搜索", "Clear search")}
          onPress={clear}
        >
          <X size={16} />
        </SearchButton>
      )}
      <SearchButton
        slot={null}
        className="search-submit"
        aria-label={t("提交搜索", "Submit search")}
        onPress={submit}
      >
        <ArrowRight size={18} />
      </SearchButton>
    </SearchField>
  );
}
