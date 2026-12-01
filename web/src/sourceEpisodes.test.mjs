import test from 'node:test';
import assert from 'node:assert/strict';
import { matchingEpisode } from './sourceEpisodes.ts';

function film(...labels) {
  return { episodes: labels.map((_, i) => `/video/${i}`), episodes_titles: labels };
}
test('switching sources follows a named episode even when the target orders episodes differently', () => {
  assert.equal(matchingEpisode(film('第01集', '第02集'), 2, film('Episode 2', 'Episode 1')), 1);
  assert.equal(matchingEpisode(film('S01E07', 'S02E07'), 2, film('S02E07', 'S01E07')), 1);
});
test('ambiguous, missing, or absent target episodes require an explicit choice', () => {
  assert.equal(matchingEpisode(film('1', '2'), 2, film('01')), undefined);
  assert.equal(matchingEpisode(film('1', '2'), 2, film('02', 'Episode 2')), undefined);
  assert.equal(matchingEpisode(film('1', '2'), 1, film()), undefined);
  assert.equal(matchingEpisode(film('S2E1', 'S2E2'), 2, film('1', '2')), undefined);
});
test('single-feature films switch despite different source labels', () => {
  assert.equal(matchingEpisode(film('正片'), 1, film('Feature')), 1);
});
