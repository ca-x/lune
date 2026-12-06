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

test("tag lists expose regions, decades and genres from the Douban selector", () => {
  assert.ok(movieTagRegions.length >= 16);
  assert.ok(movieTagYears.length >= 12);
  assert.ok(movieTagGenres.length >= 14);
  assert.deepEqual(movieTagRegions[0], ["全部", "全部", "All"]);
  assert.ok(movieTagRegions.some(([value]) => value === "中国大陆"));
  assert.ok(movieTagYears.some(([value]) => value === "2010年代"));
  assert.ok(movieTagGenres.some(([value]) => value === "科幻"));
});

test("tag filters use one chart value and remember the chosen dimension", () => {
  const region = doubanFilters(new URLSearchParams("provider=douban&view=tags&chart=中国大陆&tagKind=region"));
  assert.equal(region.mode, "list");
  assert.equal(region.tag, "中国大陆");
  assert.equal(region.tagKind, "region");
  assert.match(doubanListingPath(region), /[?&]tag=/);
  assert.doesNotMatch(doubanListingPath(region), /category|region=/);

  const decade = doubanFilters(new URLSearchParams("provider=douban&view=tags&chart=2010年代&tagKind=year"));
  assert.equal(decade.tagKind, "year");
  const path = doubanFilterPath(decade);
  const parsed = new URL(path, "https://example.test");
  assert.equal(parsed.searchParams.get("chart"), "2010年代");
  assert.equal(parsed.searchParams.get("tagKind"), "year");
  assert.equal(parsed.searchParams.get("region"), null);

  const genre = doubanFilters(new URLSearchParams("provider=douban&view=tags&chart=科幻&tagKind=genre"));
  assert.equal(genre.tagKind, "genre");
  assert.match(doubanListingPath(genre), /tag=%E7%A7%91%E5%B9%BB/);

  const charts = doubanFilters(new URLSearchParams("provider=douban&kind=movie&chart=热门"));
  assert.equal(charts.mode, "categories");
  assert.equal(charts.tag, "热门");
  assert.equal(charts.tagKind, "chart");
});
