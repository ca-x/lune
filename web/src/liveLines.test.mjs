import assert from "node:assert/strict";
import test from "node:test";
import { channelLines } from "./liveLines.ts";

test("backup lines keep playlist order without combining other groups or guide IDs", () => {
  const first = { name: "新闻", group: "央视", tvgId: "1", favoriteKey: "1" };
  const other = { ...first, group: "本地", favoriteKey: "2" };
  const backup = { ...first, favoriteKey: "3" };
  const regional = { ...first, tvgId: "2", favoriteKey: "4" };
  const rows = [first, other, backup, regional];
  assert.deepEqual(channelLines(rows, undefined).channels, [first, other, regional]);
  const { channels, lines } = channelLines(rows, backup);
  assert.deepEqual(channels, [backup, other, regional]);
  assert.deepEqual(lines, [first, backup]);
});
