import test from "node:test";
import assert from "node:assert/strict";
import {
  doubanFilterOptions,
  doubanFilterPath,
  doubanFilters,
  doubanListingPath,
} from "./doubanFilters.ts";

const from = (query, channel) => doubanFilters(new URLSearchParams(query), channel);
const listing = (filters, page) => new URL(doubanListingPath(filters, page), "https://example.test");
const options = ({ kind, group, mode, tag }) => doubanFilterOptions(kind, group, mode, tag);

test("unfiltered popular charts still share the home shelf request", () => {
  assert.equal(doubanListingPath(from("kind=movie")), "/api/douban/categories?kind=movie&label=%E7%83%AD%E9%97%A8");
  const anime = listing(from("kind=tv&genre=animation"));
  assert.equal(anime.pathname, "/api/douban/categories");
  assert.equal(anime.searchParams.get("format"), "动漫");
});

test("movie filters preserve region, decade, genre and chart sort", () => {
  const filters = from("kind=movie&region=日本&year=2010年代&tagGenre=科幻&chart=豆瓣高分");
  assert.deepEqual(options(filters).genres.find(([key]) => key === "科幻"), ["科幻", "科幻", "Sci-fi"]);
  const url = listing(filters, "2");
  assert.equal(url.pathname, "/api/douban/recommends");
  assert.deepEqual(Object.fromEntries(url.searchParams), {
    kind: "movie", region: "日本", year: "2010年代", category: "科幻", sort: "S", page: "2",
  });
  assert.deepEqual(doubanFilters(new URL(doubanFilterPath(filters), url).searchParams), filters);
});

test("series and variety keep separate genres and normalize old region links", () => {
  const series = from("kind=tv&region=tv_domestic&year=2024&tagGenre=古装&chart=全部");
  assert.deepEqual(Object.fromEntries(listing(series).searchParams), {
    kind: "tv", format: "电视剧", region: "华语", year: "2024", category: "古装", sort: "T",
  });
  assert.ok(!options(series).genres.some(([key]) => key === "真人秀" || key === "纪录片"));
  const variety = from("kind=tv&genre=variety&region=show_foreign&tagGenre=古装&view=tags");
  assert.deepEqual(Object.fromEntries(listing(variety).searchParams), {
    kind: "tv", format: "综艺", region: "国外", sort: "T",
  });
  assert.deepEqual(options(variety).genres.map(([key]) => key), ["全部", "真人秀", "脱口秀", "音乐", "歌舞"]);
});

test("documentaries keep their own category even when a shared URL sends a film genre", () => {
  const filters = from("kind=tv&genre=documentary&view=tags&region=英国&year=2010年代&tagGenre=喜剧&chart=最新");
  assert.deepEqual(options(filters).genres, []);
  assert.ok(options(filters).regions.some(([key]) => key === "英国"));
  assert.deepEqual(Object.fromEntries(listing(filters).searchParams), {
    kind: "tv", category: "纪录片", region: "英国", year: "2010年代", sort: "R",
  });
  assert.equal(from("", "documentary").group, "documentary");
});

test("animation stays selected in tagged lists and drops obsolete region markers", () => {
  const animation = from("kind=tv&genre=animation&view=tags&region=tv_animation&tagGenre=恐怖");
  assert.deepEqual(Object.fromEntries(listing(animation).searchParams), {
    kind: "tv", category: "动画", format: "电视剧", sort: "T",
  });
  assert.equal(options(animation).genres.length, 0);
});

test("hidden gems use the film chart with only a supported region", () => {
  const filters = from("kind=movie&region=日本&year=2024&tagGenre=科幻&chart=冷门佳片");
  const url = listing(filters);
  assert.equal(url.pathname, "/api/douban/categories");
  assert.deepEqual(Object.fromEntries(url.searchParams), { kind: "movie", label: "冷门佳片", region: "日本" });
  assert.equal(options(filters).years.length, 0);
  assert.equal(options(filters).genres.length, 0);
});

test("legacy movie tag links preserve their genre in tagged lists", () => {
  const filters = from("kind=movie&view=tags&chart=喜剧&region=中国大陆&year=2024");
  assert.deepEqual(Object.fromEntries(listing(filters).searchParams), {
    kind: "movie", region: "中国大陆", year: "2024", category: "喜剧", sort: "T",
  });
  assert.deepEqual(doubanFilters(new URL(doubanFilterPath(filters), "https://example.test").searchParams), filters);
});

test("Top 250 uses the ranked movie collection and drops unsupported filters", () => {
  const filters = from("kind=movie&chart=top250&region=日本&year=2024&tagGenre=科幻");
  assert.deepEqual(filters.filter, { region: undefined, year: undefined, genre: undefined });
  assert.equal(doubanFilterPath(filters), "/discover?provider=douban&kind=movie&chart=top250");
  assert.equal(doubanListingPath(filters, "13"), "/api/douban/top250?page=13");
  assert.ok(!options(from("kind=tv")).charts.some(([key]) => key === "top250"));
});
