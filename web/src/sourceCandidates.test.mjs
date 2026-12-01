import assert from 'node:assert/strict';
import test from 'node:test';
import { candidateHints, matchingCandidates } from './sourceCandidates.ts';

const candidate = { source: 'cms', id: '1', source_name: 'Archive', title: 'ＯＲＢＩＴ: Two', year: '2026' };

test('aggregate matching follows grouped card titles and known years', () => {
  const wrongYear = { ...candidate, id: '2', year: '1980' };
  const missingPunctuation = { ...candidate, id: '3', title: 'Orbit Two' };
  const alias = { ...candidate, id: '4', title: '轨道二', year: undefined };
  assert.deepEqual(matchingCandidates([wrongYear, missingPunctuation, candidate, alias, candidate], 'Orbit:  Two', '轨道二', '2026'), [candidate, alias]);
});

test('history state is bounded and only supplies source and title metadata', () => {
  assert.deepEqual(candidateHints({}), []);
  assert.deepEqual(candidateHints([null, { id: 12 }, { ...candidate, url: 'https://untrusted.invalid/video', episodes: ['direct'] }]), [candidate]);
  assert.equal(candidateHints(Array(150).fill(candidate)).length, 100);
  assert.equal(candidateHints([{ ...candidate, source_name: null }])[0].source_name, 'cms');
});
