import test from "node:test";
import assert from "node:assert/strict";
import {
  doubanFilterPath,
  doubanFilters,
  doubanListingPath,
  movieTagGenres,
  movieTagRegions,
  movieTagYears,
} from "./doubanFilters.ts";

test("tag lists expose regions, decades and genres", () => {
  assert.ok(movieTagRegions.length >= 16);
  assert.ok(movieTagYears.length >= 12);
  assert.ok(movieTagGenres.length >= 14);
  assert.ok(movieTagRegions.some(([value]) => value === "中国大陆"));
  assert.ok(movieTagYears.some(([value]) => value === "2010年代"));
  assert.ok(movieTagGenres.some(([value]) => value === "科幻"));
});

test("tag filters combine region, decade and genre in the URL", () => {
  const filters = doubanFilters(new URLSearchParams(
    "provider=douban&kind=movie&view=tags&region=日本&year=2010年代&tagGenre=科幻"));
  assert.equal(filters.mode, "list");
  assert.deepEqual(filters.filter, { region: "日本", year: "2010年代", genre: "科幻", format: undefined });
  const path = doubanFilterPath(filters);
  const parsed = new URL(path, "https://example.test");
  assert.equal(parsed.searchParams.get("region"), "日本");
  assert.equal(parsed.searchParams.get("year"), "2010年代");
  assert.equal(parsed.searchParams.get("tagGenre"), "科幻");
});

test("combined filters use the recommend endpoint with all tags", () => {
  const filters = doubanFilters(new URLSearchParams(
    "provider=douban&kind=movie&view=tags&region=中国大陆&year=2024&tagGenre=喜剧"));
  const path = doubanListingPath(filters, "2");
  const url = new URL(path, "https://example.test");
  assert.equal(url.pathname, "/api/douban/recommends");
  assert.equal(url.searchParams.get("region"), "中国大陆");
  assert.equal(url.searchParams.get("year"), "2024");
  assert.equal(url.searchParams.get("category"), "喜剧");
  assert.equal(url.searchParams.get("page"), "2");
});

test("chart mode is unchanged", () => {
  const charts = doubanFilters(new URLSearchParams("provider=douban&kind=movie&chart=热门"));
  assert.equal(charts.mode, "categories");
  assert.equal(charts.tag, "热门");
  assert.match(doubanListingPath(charts), /\/api\/douban\/categories/);
});

test("channel markers never leak into the region filter", () => {
  const animation = doubanFilters(new URLSearchParams(
    "provider=douban&kind=tv&genre=animation&chart=最近热门"));
  const path = new URL(doubanListingPath(animation), "https://example.test");
  assert.equal(path.pathname, "/api/douban/categories");
  assert.equal(path.searchParams.get("region"), null);
  assert.equal(path.searchParams.get("format"), "动漫");
  assert.equal(path.searchParams.get("label"), "最近热门");
});

test("chart filters keep decade and genre together", () => {
  const filters = doubanFilters(new URLSearchParams(
    "provider=douban&kind=movie&chart=热门&year=2010年代&tagGenre=奇幻"));
  const path = new URL(doubanListingPath(filters), "https://example.test");
  assert.equal(path.searchParams.get("year"), "2010年代");
  assert.equal(path.searchParams.get("genre"), "奇幻");
  assert.equal(path.searchParams.get("label"), "热门");
});
