import assert from 'node:assert/strict';
import test from 'node:test';
import { groupWatchHistory } from './watchHistory.ts';

function entry(media_key, save_time, overrides = {}) {
  return { media_key, save_time, title: '星海', year: '2026', index: 1, total_episodes: 8, ...overrides };
}

function groups(entries) {
  return groupWatchHistory(entries).map((group) => group.map(({ key }) => key));
}

test('coalesces only adjacent plays and keeps the last source first', () => {
  assert.deepEqual(groups({
    older: entry('a+1', 100, { episode_label: '第 ０１ 集' }),
    middle: entry('b+2', 200, { index: 2 }),
    latest: entry('c+3', 400, { episode_label: 'Episode 01' }),
    alternate: entry('b+2', 300),
  }), [['latest', 'alternate'], ['middle'], ['older']]);
});

test('matches named episodes across different source ordering, without grouping distinct episodes', () => {
  assert.deepEqual(groups({
    first: entry('a+1', 400, { index: 6, episode_label: '潮汐' }),
    reordered: entry('b+2', 300, { index: 3, episode_label: '潮汐' }),
    different: entry('c+3', 200, { index: 6, episode_label: '海风' }),
    repeat: entry('c+3', 100, { index: 7, episode_label: '海风' }),
  }), [['first', 'reordered'], ['different'], ['repeat']]);
});

test('keeps known editions and seasons apart even with incomplete legacy data', () => {
  assert.deepEqual(groups({
    latest: entry('a+1', 400, { total_episodes: 1, episode_label: '正片' }),
    legacy: entry('b+2', 300, { total_episodes: 1, year: '' }),
    remake: entry('c+3', 200, { total_episodes: 1, year: '2025', episode_label: 'Feature' }),
  }), [['latest', 'legacy'], ['remake']]);
  assert.deepEqual(groups({
    seasonTwo: entry('a+1', 400, { episode_label: 'S02E01' }),
    seasonTwoAlt: entry('b+2', 300, { episode_label: 'Season 2 Episode 1' }),
    seasonOne: entry('c+3', 200, { episode_label: 'S01E01' }),
  }), [['seasonTwo', 'seasonTwoAlt'], ['seasonOne']]);
});
