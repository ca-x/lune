import { Link, Navigate, useSearchParams } from "react-router-dom";
import { ChevronLeft, ChevronRight } from "lucide-react";
import { message, query, useApi, type Site } from "./api";
import { useText } from "./preferences";
import { Button, Empty, Poster, Problem, Waiting } from "./ui";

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
    items = categories(site);
  if (!items.length) return null;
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
export function CustomCollection({
  site,
  loading,
}: {
  site: Site;
  loading: boolean;
}) {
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
    list = useApi<Listing>(url, !!category && params.get("type") === "custom");
  const paginate = (page: number) => {
    const next = new URLSearchParams(params);
    next.set("page", String(page));
    setParams(next);
  };
  if (params.get("type") !== "custom")
    return <Navigate replace to="/discover?provider=douban" />;
  if (loading) return <Waiting />;
  if (!category)
    return (
      <>
        <Empty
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
      {list.isPending ? (
        <Waiting />
      ) : list.isError ? (
        <Problem retry={() => list.refetch()}>{message(list.error)}</Problem>
      ) : list.data.items.length ? (
        <div className="poster-grid">
          {list.data.items.map((item) => (
            <Link
              key={item.id}
              className="film-card"
              to={query("/play", {
                title: item.title,
                year: item.date?.match(/\d{4}/)?.[0],
              })}
            >
              <Poster film={{ poster: item.image || "" }} />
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
        <Empty title={t("暂无影片", "No titles yet")} />
      )}
      {(page > 1 || !!list.data?.next) && (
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
            disabled={!list.data?.next}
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
