import { api, ApiError } from "./api";
import { type Catalogue, type Choice } from "./providerRoutes";

export type Subject = {
  id: string;
  title: string;
  image?: string;
  subtitle?: string;
  date?: string;
  rating?: string;
  url?: string;
  weekday?: number;
  summary?: string;
};
export type Subjects = { items: Subject[]; next?: string; fallback?: boolean };
function routedPath(path: string, choice: Choice) {
  const url = new URL(path, location.origin);
  if (choice.mode !== "site") url.searchParams.set("route", choice.mode);
  return url.pathname + url.search;
}
function fixedTarget(provider: Catalogue, path: string) {
  const { pathname, searchParams: p } = new URL(path, location.origin);
  const id = p.get("id") || "";
  const kind =
    p.get("kind") === "tv" || p.get("type") === "tv" ? "tv" : "movie";
  if (provider === "bangumi") {
    if (pathname === "/api/bangumi/calendar")
      return new URL("https://api.bgm.tv/calendar");
    if (pathname === "/api/bangumi/details" && /^\d+$/.test(id))
      return new URL(`https://api.bgm.tv/v0/subjects/${id}`);
  } else {
    if (pathname === "/api/douban/details" && /^\d+$/.test(id))
      return new URL(`https://m.douban.com/rexxar/api/v2/${kind}/${id}`);
    const page = Number(p.get("page") || 1);
    if (!Number.isInteger(page) || page < 1 || page > 500)
      throw new Error("Invalid page");
    const start = String((page - 1) * 20);
    if (pathname === "/api/douban/top250") {
      const url = new URL("https://m.douban.com/rexxar/api/v2/subject_collection/movie_top250/items");
      const count = String(Math.max(0, Math.min(20, 250 - Number(start))));
      url.search = new URLSearchParams({ start, count }).toString();
      return url;
    }
    if (pathname === "/api/douban/categories") {
      const format = p.get("format");
      const category = kind === "movie" ? p.get("label") : format === "综艺" ? "show" : "tv";
      const type = kind === "movie" ? p.get("region") || "全部" : format === "动漫" ? "tv_animation" : category;
      const url = new URL(
        `https://m.douban.com/rexxar/api/v2/subject/recent_hot/${kind}`,
      );
      url.search = new URLSearchParams({
        category: p.get("category") ?? category ?? "",
        type: p.get("type") ?? type ?? "",
        limit: "20",
        start,
      }).toString();
      return url;
    }
    if (pathname === "/api/douban/recommends") {
      const url = new URL(`https://m.douban.com/rexxar/api/v2/${kind}/recommend`);
      const filter = (key: string) => {
        const value = p.get(key)?.trim();
        return value && value !== "all" && value !== "全部" ? value : undefined;
      };
      const category = filter("category"), format = filter("format"),
        region = filter("region"), platform = filter("platform");
      const selected = { 地区: region, 平台: platform, 形式: format, 类型: category };
      const tags = new Set([category, format, filter("label"), region, filter("year"), platform].filter(Boolean));
      const sort = p.get("sort");
      url.search = new URLSearchParams({
        refresh: "0", start, count: "20",
        selected_categories: JSON.stringify(selected),
        uncollect: "false", score_range: "0,10", tags: [...tags].join(","),
        sort: sort && sort !== "all" && sort !== "none" ? sort : "T",
      }).toString();
      return url;
    }
    if (pathname === "/api/douban") {
      const url = new URL("https://movie.douban.com/j/search_subjects");
      url.search = new URLSearchParams({
        type: kind,
        tag: p.get("tag") || "",
        sort: "recommend",
        page_limit: "20",
        page_start: start,
      }).toString();
      return url;
    }
  }
  throw new Error("Unknown provider endpoint");
}
export async function anonymousFetch(url: string, signal: AbortSignal) {
  const response = await fetch(url, {
    signal: AbortSignal.any([signal, AbortSignal.timeout(15000)]),
    credentials: "omit",
    mode: "cors",
    referrerPolicy: "no-referrer",
    redirect: "error",
  });
  if (!response.ok) throw new Error(`Provider HTTP ${response.status}`);
  return response;
}
async function external(
  provider: Catalogue,
  path: string,
  choice: Choice,
  signal: AbortSignal,
): Promise<unknown> {
  if (!choice.address) throw new Error("Missing proxy address");
  const upstream = fixedTarget(provider, path);
  const address =
    provider === "bangumi" && !new URL(choice.address).search.endsWith("=")
      ? choice.address.replace(/\/+$/, "") + upstream.pathname
      : choice.address + encodeURIComponent(upstream.href);
  return (await anonymousFetch(address, signal)).json();
}
function record(value: unknown): Record<string, unknown> {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}
function text(value: unknown) {
  return typeof value === "string" || typeof value === "number"
    ? String(value)
    : "";
}
function subject(
  provider: Catalogue,
  value: unknown,
  detailId?: string,
): Subject | undefined {
  const v = record(value),
    id = text(v.id) || detailId || "",
    bgm = provider === "bangumi";
  const title = bgm ? text(v.name_cn) || text(v.name) : text(v.title);
  if (!/^\d+$/.test(id) || !title) return;
  const images = record(v.images),
    pic = record(v.pic),
    rating = record(v.rating);
  const image = bgm
    ? (detailId ? images.large : images.common) ||
      images.common ||
      images.large ||
      images.medium
    : (detailId ? pic.large : pic.normal) ||
      pic.normal ||
      pic.large ||
      v.cover ||
      v.cover_url;
  return {
    id,
    title,
    image: text(image),
    subtitle: bgm
      ? title === v.name
        ? ""
        : text(v.name)
      : text(detailId ? v.original_title : v.card_subtitle),
    rating: text(bgm ? rating.score : (rating.value ?? v.rate)),
    date: text(bgm ? v.date || v.air_date : v.year),
    url: bgm
      ? `https://bgm.tv/subject/${id}`
      : `https://movie.douban.com/subject/${id}/`,
    summary: text(bgm ? v.summary : v.intro || v.summary),
  };
}
function array(value: unknown): unknown[] {
  if (!Array.isArray(value)) throw new Error("Invalid catalogue response");
  return value;
}
export async function providerListing(
  provider: Catalogue,
  path: string,
  choice: Choice,
  siteMode: string,
  signal: AbortSignal,
): Promise<Subjects> {
  if (choice.mode !== "custom") {
    try {
      return await api<Subjects>(routedPath(path, choice), { signal });
    } catch (error) {
      const temporary =
        error instanceof ApiError
          ? error.status >= 500
          : error instanceof TypeError;
      if (
        provider !== "bangumi" ||
        !path.startsWith("/api/bangumi/calendar") ||
        choice.mode !== "site" ||
        !["server", "direct"].includes(siteMode) ||
        signal.aborted ||
        !temporary
      )
        throw error;
      const result = await api<Subjects>(
        routedPath(path, { mode: "cmliussss" }),
        { signal },
      );
      return { ...result, fallback: true };
    }
  }
  const raw = await external(provider, path, choice, signal),
    { pathname, searchParams: params } = new URL(path, location.origin);
  if (provider === "bangumi") {
    const items: Subject[] = [];
    for (const day of array(raw)) {
      const d = record(day),
        weekday = Number(record(d.weekday).id);
      if (params.has("weekday") && Number(params.get("weekday")) !== weekday)
        continue;
      for (const row of array(d.items)) {
        const item = subject(provider, row);
        if (item) items.push({ ...item, weekday });
      }
    }
    return { items };
  }
  const data = record(raw);
  const top250 = pathname === "/api/douban/top250";
  const rows = array(top250 ? data.subject_collection_items : pathname === "/api/douban" ? data.subjects : data.items);
  const page = Number(params.get("page") || 1);
  const titles = pathname === "/api/douban/recommends"
    ? rows.filter((row) => record(row).type === "movie" || record(row).type === "tv")
    : top250 ? rows.slice(0, Math.max(0, 250 - (page - 1) * 20)) : rows;
  const more = (!top250 || page * 20 < 250) && (
    data.total == null
      ? rows.length === 20
      : rows.length > 0 && page * 20 < Number(data.total));
  return {
    items: titles.flatMap((row) => subject(provider, row) || []),
    next: more && page < 500 ? String(page + 1) : undefined,
  };
}
export async function providerDetail(
  provider: Catalogue,
  id: string,
  kind: string,
  choice: Choice,
  signal: AbortSignal,
) {
  const path =
    `/api/${provider}/details?id=${encodeURIComponent(id)}` +
    (provider === "douban" ? `&type=${kind === "tv" ? "tv" : "movie"}` : "");
  if (choice.mode !== "custom")
    return api<Subject>(routedPath(path, choice), { signal });
  const result = subject(
    provider,
    await external(provider, path, choice, signal),
    id,
  );
  if (!result || result.id !== id) throw new Error("Invalid subject");
  return result;
}
