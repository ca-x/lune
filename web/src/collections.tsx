import { useQuery } from "@tanstack/react-query";
import { providerListing } from "./providerData";
import { usePlugins } from "./plugins";
import { dataRoute, useProviderRoutes } from "./providerRoutes";
import { Link, Navigate, useSearchParams } from "react-router-dom";
import { ChevronLeft, ChevronRight } from "lucide-react";
import { ApiError, message, query, useApi, type Site } from "./api";
import { ListSkeleton } from "./ListSkeleton";
import { useText } from "./preferences";
import { Button, Empty, Poster, Problem } from "./ui";

type Category = NonNullable<Site["custom_category"]>[number];
type Listing = {
  items: {
    id: string;
    title: string;
    image?: string;
    date?: string;
    rating?: string;
  }[];
  next?: string;
};
function categories(site: Site) {
  return (site.custom_category || []).filter(
    (c) => c?.name && c.query && ["movie", "tv"].includes(c.type),
  );
}
function path(category: Category, page?: number) {
  return query("/douban", {
    type: "custom",
    kind: category.type,
    tag: category.query,
    page,
  });
}
export function CategoryLinks({
  site,
  current,
}: {
  site: Site;
  current?: Category;
}) {
  const t = useText(),
    items = categories(site),
    enabled = useProviderRoutes().doubanCatalog;
  if (enabled !== true || !items.length) return null;
  return (
    <nav
      className="category-links"
      aria-label={t("自定义分类", "Custom collections")}
    >
      {!current && <h2>{t("自定义分类", "Custom collections")}</h2>}
      <div className="filter-row">
        {items.map((c) => (
          <Link
            key={path(c)}
            aria-current={
              current?.type === c.type && current.query === c.query
                ? "page"
                : undefined
            }
            to={path(c)}
          >
            {c.name}
          </Link>
        ))}
      </div>
    </nav>
  );
}
type CollectionProps = { site: Site; loading: boolean };

export function CustomCollection({
  site,
  loading,
}: CollectionProps) {
  const [params, setParams] = useSearchParams(),
    t = useText(),
    items = categories(site),
    kind = params.get("kind"),
    tag = params.get("tag"),
    category =
      kind || tag
        ? items.find(
            (c) => (!kind || c.type === kind) && (!tag || c.query === tag),
          )
        : items[0],
    page = Math.max(1, Number.parseInt(params.get("page") || "1", 10) || 1),
    url = query("/api/douban", {
      type: category?.type,
      tag: category?.query,
      page,
    }),
    routes = useProviderRoutes(),
    { choice, key } = dataRoute(routes, "douban"),
    custom = !!category && params.get("type") === "custom",
    { permissions, list: plugins } = usePlugins(),
    douban = permissions?.enabled.has('douban-catalog') === true,
    status = useApi<{ providers: { id: string; available: boolean }[] }>(
      "/api/discovery/providers",
      douban && custom && choice.mode === "custom",
    ),
    allowed =
      choice.mode !== "custom" ||
      status.data?.providers.some((p) => p.id === "douban" && p.available),
    list = useQuery<Listing>({
      queryKey: [...key, url],
      queryFn: ({ signal }) =>
        providerListing("douban", url, choice, routes.site.doubanData, signal),
      enabled: douban && custom && !!allowed,
      retry: false,
    });
  const paginate = (page: number) => {
    const next = new URLSearchParams(params);
    next.set("page", String(page));
    setParams(next);
  };
  if (params.get("type") !== "custom")
    return <Navigate replace to="/discover?provider=douban" />;
  const skeleton = <ListSkeleton variant="posters" label={t("正在加载分类影片…", "Loading collection titles…")} />;
  if (!permissions) return plugins.isError ? <Problem retry={plugins.refetch}>{message(plugins.error)}</Problem> : skeleton;
  if (!douban) return <Empty figure="discovery" title={t('豆瓣片单未启用', 'Douban catalog is off')} action={<Link className="text-action" to="/plugins">{t('打开插件页', 'Open plugins')}</Link>}/>;
  if (loading) return skeleton;
  if (!category)
    return (
      <>
        <Empty figure="discovery"
          title={t("未找到此分类", "Collection unavailable")}
          action={
            <Link className="text-action" to="/">
              {t("返回片库", "Back to library")}
            </Link>
          }
        />
        <CategoryLinks site={site} />
      </>
    );
  const listing = list.error instanceof ApiError && list.error.status < 500 ? undefined : list.data;
  return (
    <>
      <Link to="/" className="back">
        <ChevronLeft size={16} />
        {t("片库", "Library")}
      </Link>
      <header className="page-intro">
        <div>
          <h1>{category.name}</h1>
          <p>
            {t("豆瓣", "Douban")} ·{" "}
            {category.type === "tv"
              ? t("剧集", "TV series")
              : t("电影", "Movies")}
          </p>
        </div>
      </header>
      <CategoryLinks site={site} current={category} />
      {choice.mode === "custom" && status.isError ? (
        <Problem retry={status.refetch}>
          {t("无法读取服务状态。", "Could not load provider status.")}
        </Problem>
      ) : status.isSuccess && !allowed ? (
        <Problem>
          {t(
            "管理员已关闭豆瓣服务。",
            "Douban is disabled by the administrator.",
          )}
        </Problem>
      ) : list.isPending ? (
        skeleton
      ) : (
        <>
          {listing && (listing.items.length ? (
            <div className="poster-grid">
              {listing.items.map((item) => (
                <Link
                  key={item.id}
                  className="film-card"
                  to={query("/play", {
                    title: item.title,
                    year: item.date?.match(/\d{4}/)?.[0],
                  })}
                >
                  <Poster film={{ poster: item.image || "", title: item.title }} provider="douban" />
                  <strong>{item.title}</strong>
                  <small>
                    {[
                      item.date,
                      item.rating && `${t("评分", "Rating")} ${item.rating}`,
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  </small>
                </Link>
              ))}
            </div>
          ) : (
            <Empty figure="discovery" title={t("暂无影片", "No titles yet")} />
          ))}
          {list.isError && <Problem retry={() => list.refetch()}>{message(list.error)}</Problem>}
        </>
      )}
      {(page > 1 || !!listing?.next) && (
        <div className="pagination">
          <Button
            className="secondary"
            disabled={page <= 1}
            onPress={() => paginate(page - 1)}
          >
            <ChevronLeft size={16} />
            {t("上一页", "Previous")}
          </Button>
          <span>{page}</span>
          <Button
            className="secondary"
            disabled={!listing?.next}
            onPress={() => paginate(page + 1)}
          >
            {t("下一页", "Next")}
            <ChevronRight size={16} />
          </Button>
        </div>
      )}
    </>
  );
}
