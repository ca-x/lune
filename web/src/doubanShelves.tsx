import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router-dom";
import { query } from "./api";
import { useText } from "./preferences";
import { providerListing, type Subject } from "./providerData";
import { dataRoute, useProviderRoutes } from "./providerRoutes";
import { Poster } from "./ui";

export const doubanShelves = {
  movies: { zh: "热门电影", en: "Popular films", kind: "movie", label: "热门" },
  series: { zh: "热门剧集", en: "Popular series", kind: "tv", label: "最近热门", format: "电视剧" },
  animation: { zh: "热门动漫", en: "Popular animation", kind: "tv", label: "最近热门", format: "动漫" },
  variety: { zh: "热门综艺", en: "Popular variety shows", kind: "tv", label: "最近热门", format: "综艺" },
} as const;

export type DoubanShelf = keyof typeof doubanShelves;
type CatalogueFilter = { kind: "movie" | "tv"; label: string; format?: string };

export function shelfSearchPath(id: DoubanShelf) {
  return query("/discover", {
    provider: "douban",
    kind: doubanShelves[id].kind,
    genre: id === "animation" || id === "variety" ? id : undefined,
  });
}

export function useDoubanShelf({ kind, label, format }: CatalogueFilter, enabled = true) {
  const routes = useProviderRoutes();
  const { choice, key } = dataRoute(routes, "douban");
  const url = query("/api/douban/categories", { kind, label, format });
  return useQuery({
    queryKey: [...key, url],
    queryFn: ({ signal }) => providerListing("douban", url, choice, routes.site.doubanData, signal),
    enabled: enabled && routes.doubanCatalog === true,
    staleTime: 120_000,
    refetchOnWindowFocus: true,
    retry: false,
  });
}

export function DoubanCard({ item }: { item: Subject }) {
  const t = useText();
  const year = (item.date || item.subtitle)?.match(/\b(?:19|20)\d{2}\b/)?.[0];
  const score = item.rating && Number(item.rating) > 0 ? item.rating : undefined;
  return (
    <Link
      className="film-card"
      to={query("/play", { title: item.title, year })}
      state={{ autoplay: true }}
    >
      <Poster film={{ poster: item.image || "", title: item.title }} provider="douban" />
      <strong>{item.title}</strong>
      {(year || score) && <small>{[year, score && `${t("评分", "Rating")} ${score}`].filter(Boolean).join(" · ")}</small>}
    </Link>
  );
}
