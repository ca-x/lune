import { useProviderPoster } from "./useProviderPoster";
import { Fragment, useEffect, useState, useRef, useLayoutEffect, type ReactNode } from "react";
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
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  X,
  Clock3,
  Clapperboard,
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
  useApi,
  type Collection,
  type Film,
  type Site,
  type Saved,
  type Source,
} from "./api";
import { Button, Empty, Grid, More, Poster, PosterViewButton, Problem } from "./ui";
import { ListSkeleton } from "./ListSkeleton";
import { useTabListLimit } from "./TabProgress";
import { pageScrollElement, scrollPage } from "./pageScroll";

import {
  AggregateGrid,
  SourceNotice,
  groupTitles,
  titleLink,
  useCatalogPages,
  type TitleGroup,
} from "./aggregateLibrary";
import "./aggregateLibrary.css";
import "./browse-categories.css";
import "./watch-timeline.css";
import "./mobile-library.css";
import { useSavedFilms } from "./catalogPosters";
import { HomeDouban } from "./HomeDouban";
import { defaultHomeLayout, HomeLayoutControls, useHomeLayout, type HomeSection } from "./HomeLayout";
import { CategoryLinks } from "./collections";
import { useEnabledSourceKeys, usePluginEnabled, usePluginSources, usePlugins } from "./plugins";
import { useSourceSearch } from "./useSourceSearch";
import { useText } from "./preferences";
import IdentityDialog from "./IdentityDialog";
import MediaSteps from "./MediaSteps";
import { useShelfScroll } from "./useShelfScroll";

type Category = { type_id: string | number; type_name: string };
function Spotlight({ films }: { films: (Film | TitleGroup)[] }) {
  const t = useText(),
    [index, setIndex] = useState(0),
    [failed, setFailed] = useState("");
  const active = index % films.length,
    film = films[active],
    src = useProviderPoster(safeMedia(film.poster));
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
            referrerPolicy="no-referrer"
            alt=""
            fetchPriority="high"
            onError={() => setFailed(src)}
          />
        ) : (
          <span><Clapperboard size={64} strokeWidth={1.25} /></span>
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
        <div className="spotlight-actions">
          <Link
            to={"candidates" in film ? titleLink(film) : filmLink(film)}
            state={{
              autoplay: true,
              candidates: "candidates" in film ? film.candidates : undefined,
            }}
            className="spotlight-play"
          >
            <Play size={16} fill="currentColor" aria-hidden />
            {t("播放", "Play")}
          </Link>
          {films.length > 1 && (
            <div className="spotlight-steps">
              <MediaSteps onImage label={t("切换焦点影片", "Browse featured titles")}
                labels={[t("上一部焦点影片", "Previous featured title"), t("下一部焦点影片", "Next featured title")]}
                previous next move={step} />
              <span className="spotlight-count" aria-live="polite" aria-atomic="true">
                {active + 1} / {films.length}
                <span className="sr-only"> · {film.title}</span>
              </span>
            </div>
          )}
        </div>
      </div>
    </section>
  );
}
function ContinueShelf({ records, pending }: { records?: Collection; pending: boolean }) {
  const t = useText(),
    enabled = useEnabledSourceKeys("playback"),
    films = useSavedFilms(records).filter((f) => enabled?.has(f.source)).slice(0, 12);
  const { rail, edges, move } = useShelfScroll(films.length);
  if (!films.length && !pending) return null;
  return (
    <section
      className="library-section continue-section"
      aria-labelledby="continue-heading"
    >
      <header className="section-head">
        <h2 id="continue-heading">{t("继续观看", "Continue watching")}</h2>
        <More to="/history">{t("全部", "View all")}</More>
      </header>
      <div className="media-shelf">
        {pending ? <ListSkeleton className="continue-grid" count={5} /> : <>
        {(edges.left || edges.right) && (
          <MediaSteps controls="continue-rail" label={t("继续观看", "Continue watching")}
            previous={edges.left} next={edges.right} move={move} />
        )}
        <div className="continue-grid" id="continue-rail" ref={rail}>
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
        </>}
      </div>
    </section>
  );
}

function BrowseCategories({
  items,
  current,
  choose,
}: {
  items: Category[];
  current: string;
  choose: (id: string) => void;
}) {
  const t = useText();
  const [open, setOpen] = useState(false);
  const [search, setSearch] = useState("");
  const options = [{ type_id: "", type_name: t("全部", "All") }, ...items];
  const active = items.find((item) => String(item.type_id) === current);
  const quick = [options[0], ...(active ? [active] : []), ...items
    .filter((item) => item !== active)
    .slice(0, active ? 2 : 3)];
  const matches = options.filter((item) => item.type_name.toLocaleLowerCase().includes(search.trim().toLocaleLowerCase()));
  return (
    <>
      <div className="browse-categories" role="group" aria-label={t("分类", "Categories")}>
        {quick.map((item) => {
          const id = String(item.type_id);
          return (
            <Button
              key={id}
              className={id && id !== current ? "category-shortcut" : undefined}
              aria-pressed={id === current}
              onPress={() => choose(id)}
            >
              {item.type_name}
            </Button>
          );
        })}
        <Button
          className="category-picker-trigger"
          aria-haspopup="dialog"
          onPress={() => { setSearch(""); setOpen(true); }}
        >
          {t("全部分类", "All categories")}
          <ChevronDown size={16} aria-hidden />
        </Button>
      </div>
      {open && (
        <IdentityDialog title={t("选择分类", "Choose a category")} onDismiss={() => setOpen(false)}>
          <div className="browse-category-picker">
            <label>
              {t("查找分类", "Find a category")}
              <input type="search" value={search} onChange={(e) => setSearch(e.target.value)} />
            </label>
            {matches.length ? (
              <ul className="browse-category-list">
                {matches.map((item) => {
                  const id = String(item.type_id);
                  return (
                    <li key={id}>
                      <Button aria-pressed={id === current} onPress={() => { setOpen(false); choose(id); }}>
                        <span>{item.type_name}</span>
                        {id === current && <Check size={16} aria-hidden />}
                      </Button>
                    </li>
                  );
                })}
              </ul>
            ) : (
              <p role="status">{t("没有匹配的分类。", "No matching categories.")}</p>
            )}
          </div>
        </IdentityDialog>
      )}
    </>
  );
}

export function Browse({ admin, site }: { admin: boolean; site: Site }) {
  const t = useText(),
    [params, setParams] = useSearchParams();
  const sources = usePluginSources("playback");
  const { pathname } = useLocation();
  const requested = params.get("source") || "";
  const source = sources.data?.find((s) => s.key === requested);
  const selected = requested ? (source ? [source] : []) : sources.data || [];
  const genre = params.get("genre") || "";
  const category = params.get("type_id") || "";
  const pageValue = Number(params.get("page"));
  const page = Number.isSafeInteger(pageValue) && pageValue > 0 ? pageValue : 1;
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
  const landing =
    !category && !genre && !term && !year && page === 1 && sort === "source";
  const home = pathname === "/" && landing && !requested;
  const { user, layout } = useHomeLayout(home);
  const sections = layout.data?.sections ?? defaultHomeLayout;
  const history = useApi<Collection>("/api/playrecords", !home || sections.includes("continue"));
  const list = useCatalogPages(
    !home || sections.includes("catalog") || sections.includes("spotlight") ? selected : [],
    page,
    source ? category : "",
    term,
    false,
    home ? "source" : "arrival",
  );
  const pageScope = JSON.stringify([user, requested, category, genre, term, year, selected.map((item) => item.key).sort()]);
  const [pageEvidence, setPageEvidence] = useState<{ scope: string; count?: number }>();
  const earlierCount = pageEvidence?.scope === pageScope ? pageEvidence.count : undefined;
  // A partial response on the next page can add to the known bound. A complete response can revise it.
  const pageCount = list.pageCountFinal ? list.pageCount : Math.max(
    earlierCount ?? 0,
    list.pageCountKnown ? list.pageCount : 0,
  ) || undefined;
  if (pageEvidence?.scope !== pageScope || pageEvidence.count !== pageCount) {
    setPageEvidence({ scope: pageScope, count: pageCount });
  }
  const hasNextPage = pageCount !== undefined &&
    (page < pageCount || (page === pageCount && list.pending));
  function filter(values: Record<string, string>) {
    const next = new URLSearchParams(params);
    for (const [k, v] of Object.entries(values)) {
      if (v) next.set(k, v);
      else next.delete(k);
    }
    setParams(next);
  }
  const items = list.films.filter(
    (f) =>
      (!year || String(f.year) === year) &&
      (source || !genre || f.type_name === genre),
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
      [year, ...list.films.map((f) => String(f.year || ""))].filter(Boolean),
    ),
  ]
    .sort()
    .reverse();
  const grouped = source ? [] : groupTitles(items);
  const catalog = source ? items : grouped;
  const categoriesShown = source
    ? categories.data?.categories || []
    : [
        ...new Set(
          [genre, ...list.films.map((f) => f.type_name)].filter(
            (name): name is string => !!name,
          ),
        ),
      ].map((name) => ({ type_name: name, type_id: name }));
  const douban = usePluginEnabled("douban-catalog") === true;
  const visible = sections.filter((id) => id !== "douban" || douban);
  const featured = landing
    ? (source ? items : groupTitles(items.filter((film) => film.spotlight))).slice(0, 5)
    : [];
  const spotlight = featured.length > 0 ? (
    <Spotlight key={source?.key} films={featured} />
  ) : landing && (sources.isPending || list.initialPending) ? (
    <div className="spotlight spotlight-loading" aria-hidden="true">
      <i />
      <i />
    </div>
  ) : null;
  const continueWatching = <ContinueShelf records={history.data} pending={history.isPending} />;
  const collections = douban && <CategoryLinks site={site} />;
  const catalogSection = (
      <section id="source-catalog" className="library-section catalog-section">
        <div className="section-head">
          <h2>{t("浏览影片", "Browse titles")}</h2>
          {(sources.data?.length || 0) > 0 && (
            <div className="browse-options">
              <PosterViewButton />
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
                value={requested}
                onChange={(e) =>
                  filter({
                    source: e.target.value,
                    type_id: "",
                    genre: "",
                    page: "",
                  })
                }
              >
                <option value="">{t("全部来源", "All sources")}</option>
                {requested && !source && (
                  <option value={requested}>{requested}</option>
                )}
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
          <ListSkeleton variant="posters" />
        ) : sources.isError ? (
          <Problem retry={() => sources.refetch()}>
            {message(sources.error)}
          </Problem>
        ) : requested && !source ? (
          <Empty
            title={t("此片源不可用", "This source is unavailable")}
            action={
              <Link to="/">{t("浏览全部来源", "Browse all sources")}</Link>
            }
          />
        ) : !selected.length && sources.available ? (
          <Empty title={t("播放源均已停用", "All playback sources are off")}
            action={<More to="/playback-sources">{t("管理播放源", "Manage playback sources")}</More>} />
        ) : !selected.length ? (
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
                <Link to="/admin?section=sources" className="primary">
                  {t("配置影视源", "Configure sources")}
                  <ChevronRight size={17} />
                </Link>
              )}
            </div>
          </div>
        ) : (
          <>
            {showFilters && (
              <div id="browse-filters" className="catalog-filters">
                <form
                  role="search"
                  aria-labelledby="catalog-query-label"
                  key={term + requested}
                  onSubmit={(e) => {
                    e.preventDefault();
                    filter({
                      q: String(
                        new FormData(e.currentTarget).get("query") || "",
                      ).trim(),
                      type_id: "",
                      genre: "",
                      year: "",
                      page: "1",
                    });
                  }}
                >
                  <h3 id="catalog-query-label">{t("片名搜索", "Title search")}</h3>
                  <label>
                    {source
                      ? t("在此片源中搜索", "Search this source")
                      : t("搜索全部片源", "Search all sources")}
                    <input name="query" type="search" defaultValue={term} />
                  </label>
                  <Button className="secondary" type="submit">
                    {t("搜索", "Search")}
                  </Button>
                </form>
                <fieldset className="page-filters">
                  <legend>{t("本页显示", "Page display")}</legend>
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
                </fieldset>
              </div>
            )}
            {!!categoriesShown.length && (
              <BrowseCategories
                key={source?.key ?? "all"}
                items={categoriesShown}
                current={source ? category : genre}
                choose={(id) => filter({
                  type_id: source ? id : "",
                  genre: source ? "" : id,
                  q: "",
                  year: "",
                  page: "1",
                })}
              />
            )}
            {catalog.length ? (
              source ? (
                <Grid films={items} />
              ) : (
                <AggregateGrid films={grouped} fromCatalog={!home} />
              )
            ) : list.initialPending ? (
              <ListSkeleton variant="posters" />
            ) : !list.failures ? (
              <Empty title={t("本页暂无影片", "No titles on this page")} />
            ) : null}
            {list.pending && catalog.length > 0 && (
              <div className="search-status" role="status">
                {t(
                  `已收到 ${list.done} / ${list.total} 个片源响应`,
                  `${list.done} / ${list.total} sources checked`,
                )}
              </div>
            )}
            <SourceNotice failures={list.failures} retry={list.retry} />
            {((pageCount ?? 0) > 1 || page > 1 || hasNextPage) && (
              <nav className="pagination" aria-label={t("片库翻页", "Library pages")}>
                <Button
                  className="secondary"
                  disabled={page <= 1}
                  onClick={() => filter({ page: String(page - 1) })}
                >
                  <ChevronLeft size={16} />
                  {t("上一页", "Previous")}
                </Button>
                <span role="status">
                  {list.pageCountFinal ? `${page} / ${pageCount}` : pageCount !== undefined
                    ? t(`第 ${page} 页 · 至少 ${pageCount} 页`, `Page ${page} · At least ${pageCount} pages`)
                    : list.pending
                      ? t(`第 ${page} 页 · 正在确认总页数`, `Page ${page} · Checking total pages`)
                      : t(`第 ${page} 页 · 总页数暂不可用`, `Page ${page} · Total pages unavailable`)}
                </span>
                <Button
                  className="secondary"
                  disabled={!hasNextPage}
                  onClick={() => filter({ page: String(page + 1) })}
                >
                  {t("下一页", "Next")}
                  <ChevronRight size={16} />
                </Button>
              </nav>
            )}
          </>
        )}
      </section>
  );
  const content: Record<HomeSection, ReactNode> = {
    douban: <HomeDouban />,
    spotlight,
    continue: continueWatching,
    collections,
    catalog: catalogSection,
  };
  return (
    <>
      <div className={home ? "library-home-header" : undefined}>
        <header className="page-intro library-intro">
          <div>
            <h1>{t("片库", "Library")}</h1>
            {site.Announcement && <p>{site.Announcement}</p>}
          </div>
          <SearchBox />
        </header>
        {home && <HomeLayoutControls key={user} user={user} layout={layout.data}
          retry={layout.isError ? () => void layout.refetch() : undefined} />}
      </div>
      {home ? (
        <>
          {layout.isPending ? <ListSkeleton variant="posters" label={t("正在加载首页…", "Loading home…")} /> : !visible.length ? (
            <Empty title={t("首页分区已隐藏", "Home sections are hidden")} />
          ) : visible.map((id) => <Fragment key={id}>{content[id]}</Fragment>)}
        </>
      ) : (
        <>{spotlight}{continueWatching}{collections}{catalogSection}</>
      )}
    </>
  );
}
type ReturnPosition = { scroll: number; href: string };
function recentKey(user: string, configVersion?: string) {
  return ["viewed-search-titles", user, configVersion];
}
function SearchResults({
  films,
  grouped,
  sources,
  loading,
  failed,
}: {
  films: Film[];
  grouped: TitleGroup[];
  sources: Source[];
  loading: boolean;
  failed: boolean;
}) {
  const t = useText(),
    location = useLocation(),
    navigation = useNavigationType(),
    [params, setParams] = useSearchParams();
  const { user, configVersion } = usePlugins();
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
  const returnKey = ["search-return", user, configVersion, location.key];
  const position =
    navigation === "POP"
      ? client.getQueryData<ReturnPosition>(returnKey)
      : undefined;
  const filtered = source ? films : grouped;
  const hrefFor = source ? filmLink : titleLink;
  const restoredIndex = position
    ? filtered.findIndex((f) => hrefFor(f) === position.href)
    : -1;
  useLayoutEffect(() => {
    if (!position || restored.current || restoredIndex < 0) return;
    const target = Array.from(
      root.current?.querySelectorAll<HTMLAnchorElement>(".film-card") || [],
    ).find((link) => link.getAttribute("href") === position.href);
    if (!target) return;
    restored.current = true;
    target.focus({ preventScroll: true });
    scrollPage(position.scroll);
  }, [position, restoredIndex]);
  function remember(target: EventTarget) {
    const href =
      target instanceof Element
        ? target.closest("a.film-card")?.getAttribute("href")
        : null;
    if (!href) return;
    const film = filtered.find((f) => hrefFor(f) === href);
    if (!film) return;
    client.setQueryData(returnKey, { scroll: pageScrollElement().scrollTop, href });
    client.setQueryData<Film[]>(recentKey(user, configVersion), (old) =>
      [film, ...(old || []).filter((f) => hrefFor(f) !== href)].slice(0, 8),
    );
  }
  return (
    <>
      <div className="result-controls">
        {(sources.length > 0 || source) && (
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
              {source && !sources.some((s) => s.key === source) && (
                <option value={source}>{source}</option>
              )}
              {sources.map(({ key, name }) => (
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
        {view === "grid" && filtered.length > 0 && <PosterViewButton />}
      </div>
      <div
        ref={root}
        className={view === "list" ? "results-list" : ""}
        onClickCapture={(e) => remember(e.target)}
      >
        {filtered.length ? (
          source ? (
            <Grid
              films={filtered}
              initialLimit={Math.max(48, restoredIndex + 1)}
              searchFrom={location.pathname + location.search}
            />
          ) : (
            <AggregateGrid
              films={grouped}
              initialLimit={Math.max(48, restoredIndex + 1)}
              searchFrom={location.pathname + location.search}
            />
          )
        ) : loading ? (
          <ListSkeleton variant="posters" count={view === "list" ? 5 : 8} label={null} />
        ) : !failed ? (
          <Empty
            title={t("没有找到匹配的影片", "No matching titles")}
            hint={t(
              "试试更短的片名，或换个关键词。",
              "Try a shorter title or a different search term.",
            )}
          />
        ) : null}
      </div>
    </>
  );
}
function ResultSet({ term, fluid }: { term: string; fluid: boolean }) {
  const t = useText();
  const [params] = useSearchParams();
  const requested = params.get("source") || "";
  const sources = usePluginSources("playback");
  const selected = (sources.data || []).filter(
    (s) => !requested || s.key === requested,
  );
  const stream = fluid && !requested && typeof EventSource !== "undefined";
  const live = useSourceSearch(stream ? term : "", true);
  const pages = useCatalogPages(stream ? [] : selected, 1, "", term, true);
  const progress = stream
    ? live.progress
    : {
        results: pages.films,
        finished: !pages.pending && !sources.isPending,
        done: pages.done,
        total: pages.total,
        failures: pages.failures,
        error: undefined,
      };
  const retry = stream ? live.retry : pages.retry;
  const grouped = requested ? [] : groupTitles(progress.results);
  const count = requested ? progress.results.length : grouped.length;
  const unavailable = !!requested && sources.isSuccess && !selected.length;
  const loading = !unavailable && !sources.isError && !progress.error &&
    (stream ? !progress.finished : sources.isPending || pages.initialPending);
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
      <SearchResults
        films={progress.results}
        grouped={grouped}
        sources={sources.data || []}
        loading={loading}
        failed={Boolean(
          progress.error || progress.failures || sources.isError || unavailable,
        )}
      />
      {unavailable && (
        <Empty title={t("此片源不可用", "This source is unavailable")} />
      )}
      {sources.isError && (
        <Problem retry={() => sources.refetch()}>
          {message(sources.error)}
        </Problem>
      )}
      {progress.error && !sources.isError && <Problem retry={retry}>{progress.error}</Problem>}
      <SourceNotice failures={progress.failures} retry={retry} />
    </section>
  );
}
export function SearchView({ site }: { site: Site }) {
  const [params, setParams] = useSearchParams(),
    term = params.get("q")?.trim() || "",
    t = useText();
  const history = useApi<string[]>("/api/searchhistory"),
    records = useApi<Collection>("/api/playrecords", !term);
  const { user, configVersion } = usePlugins();
  const enabled = useEnabledSourceKeys("playback");
  const saved = useSavedFilms(records.data);
  const recent = Array.from(
    new Map(
      [
        ...(client.getQueryData<Film[]>(recentKey(user, configVersion)) || []),
        ...saved,
      ].map((f) => [filmLink(f), f]),
    ).values(),
  ).filter((f) => enabled?.has(f.source)).slice(0, 6);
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
        <>
          <ResultSet key={term} term={term} fluid={site.FluidSearch !== false} />
        </>
      ) : (
        <>
          {(history.isPending || !!history.data?.length) && (
            <section className="library-section search-history">
              <h2>{t("最近搜索", "Recent searches")}</h2>
              {history.isPending ? <ListSkeleton className="search-history-skeleton" count={3} /> : <div className="filter-row">
                {history.data?.map((k) => (
                  <button
                    key={k}
                    onClick={() => {
                      const next = new URLSearchParams(params);
                      next.set("q", k);
                      setParams(next);
                    }}
                  >
                    <Clock3 size={15} />
                    {k}
                  </button>
                ))}
              </div>}
            </section>
          )}
          {recent.length > 0 || records.isPending ? (
            <section className="library-section">
              <div className="section-head">
                <h2>{t("最近浏览", "Recently viewed")}</h2>
              </div>
              {recent.length ? <Grid films={recent} /> : <ListSkeleton variant="posters" count={6} />}
            </section>
          ) : (
            !history.isPending && !history.data?.length && (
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

function WatchHistory({
  films,
  rows,
  timeline,
  manage,
  remove,
}: {
  films: Film[];
  rows: Collection;
  timeline: boolean;
  manage: boolean;
  remove: (key: string) => void;
}) {
  const t = useText();
  const available = useEnabledSourceKeys("playback");
  const [limit, setLimit] = useTabListLimit(48);
  const locale = t("zh-CN", "en-US");
  const dateFormat = new Intl.DateTimeFormat(locale, { dateStyle: "full" });
  const timeFormat = new Intl.DateTimeFormat(locale, { timeStyle: "short", ...(!timeline && { dateStyle: "short" }) });
  const days = new Map<string, { date?: Date; items: { key: string; film: Film; record: Saved; time?: Date }[] }>();
  for (const film of films.slice(0, limit)) {
    const key = `${film.source}+${film.id}`;
    const record = rows[key];
    if (!record) continue;
    const parsed = new Date(record.save_time);
    const time = record.save_time > 0 && Number.isFinite(parsed.getTime()) ? parsed : undefined;
    const day = timeline ? (time?.toDateString() ?? "unknown") : "list";
    let group = days.get(day);
    if (!group) {
      group = { date: time, items: [] };
      days.set(day, group);
    }
    group.items.push({ key, film, record, time });
  }
  return (
    <div className={timeline ? "watch-history watch-timeline" : "watch-history watch-list"}>
      {[...days].map(([day, group]) => (
        <section key={day} className="watch-day">
          {timeline && <h2>{group.date ? dateFormat.format(group.date) : t("日期未知", "Unknown date")}</h2>}
          <ol>
            {group.items.map(({ key, film, record, time }) => {
              const canPlay = available?.has(film.source);
              const { total_time: duration = 0, play_time: position } = record;
              const progress = duration > 0 && typeof position === "number" && Number.isFinite(position)
                ? Math.min(100, Math.max(0, Math.round((position / duration) * 100)))
                : undefined;
              const details = [film.remarks, film.source_name, progress != null && t(`已看 ${progress}%`, `${progress}% watched`)].filter(Boolean).join(" · ");
              const copy = (
                <>
                  <Poster film={film} />
                  <div className="watch-copy">
                    <strong>{film.title}</strong>
                    {details && <small>{details}</small>}
                    {!canPlay && <small>{t("片源不可用", "Source unavailable")}</small>}
                  </div>
                </>
              );
              return (
                <li key={key}>
                  {time && <time dateTime={time.toISOString()}>{timeFormat.format(time)}</time>}
                  <div className="watch-entry">
                    {canPlay ? (
                      <Link className="watch-card" to={filmLink(film)} state={{ autoplay: true }}>{copy}</Link>
                    ) : (
                      <div className="watch-card">{copy}</div>
                    )}
                    {manage && (
                      <Button className="icon-btn" aria-label={t(`移除 ${film.title}`, `Remove ${film.title}`)} onPress={() => remove(key)}>
                        <Trash2 size={17} aria-hidden />
                      </Button>
                    )}
                  </div>
                </li>
              );
            })}
          </ol>
        </section>
      ))}
      {films.length > limit && (
        <Button className="secondary" onPress={() => setLimit((count) => count + 48)}>
          {t("显示更早记录", "Show earlier history")}
        </Button>
      )}
    </div>
  );
}

export function Personal({ kind }: { kind: "favorites" | "playrecords" }) {
  const t = useText(),
    history = kind === "playrecords",
    url = "/api/" + kind,
    rows = useApi<Collection>(url),
    [manage, setManage] = useState(false),
    [error, setError] = useState("");
  const [params, setParams] = useSearchParams();
  const timeline = params.get("view") !== "list";
  const films = useSavedFilms(rows.data);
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
      <div className={`page-intro${history ? " watch-intro" : ""}`}>
        <h1>
          {history
            ? t("观看历史", "Watch history")
            : t("我的收藏", "Favorites")}
        </h1>
        {!!films.length && (
          <div className="inline-actions watch-view-actions">
            {!history && !manage && <PosterViewButton />}
            {history && (
              <div className="watch-view-switch" role="group" aria-label={t("观看历史视图", "Watch history view")}>
                <Button aria-pressed={timeline} onPress={() => setParams((current) => {
                  const next = new URLSearchParams(current);
                  next.delete("view");
                  return next;
                }, { preventScrollReset: true })}>{t("时间线", "Timeline")}</Button>
                <Button aria-pressed={!timeline} onPress={() => setParams((current) => {
                  const next = new URLSearchParams(current);
                  next.set("view", "list");
                  return next;
                }, { preventScrollReset: true })}>{t("列表", "List")}</Button>
              </div>
            )}
            <Button className="secondary" onPress={() => setManage(!manage)}>
              {manage ? <Check size={16} aria-hidden /> : <Trash2 size={16} aria-hidden />}
              {manage ? t("完成", "Done") : t("管理", "Manage")}
            </Button>
          </div>
        )}
      </div>
      {error && <Problem>{error}</Problem>}
      {rows.isPending ? (
        <ListSkeleton variant={history || manage ? "rows" : "posters"} />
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
      ) : history && rows.data ? (
        <WatchHistory films={films} rows={rows.data} timeline={timeline} manage={manage} remove={remove} />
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
  const source =
    loc.pathname === "/search"
      ? new URLSearchParams(loc.search).get("source") || undefined
      : undefined;
  const submit = () => {
    const term = value.trim();
    if (term) nav(query("/search", { q: term, source }));
  };
  const clear = () => {
    setValue("");
    if (initial)
      nav(query("/search", { source }), { state: { focusSearch: true } });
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
