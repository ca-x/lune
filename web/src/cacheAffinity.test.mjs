import assert from 'node:assert/strict';
import test from 'node:test';
import { rankCachedSources } from './cacheAffinity.ts';

const options = { title: '生化危机：爆发夜', year: '2026', episode: 1, seconds: 120,
  partial: true, quality: 'medium', filterAds: true, fingerprint: false,
  permitted: new Set(['a', 'b']), candidates: [] };
const job = { id: 'cache-a', source: 'a', videoId: '874', title: options.title, year: options.year,
  episode: 1, episodeIdentity: 'single', status: 'running', quality: 'medium', extension: 'hls', bytes: 1000000,
  part: 1387, parts: 1883, durationSeconds: 1000, playableRanges: [[0, 740]], filterAds: true, currentFilter: true };
const other = { ...job, id: 'cache-b', source: 'b', videoId: '9' };
const rank = (jobs, overrides) => rankCachedSources(jobs, { ...options, ...overrides });

test('prefers complete copies, then contiguous playback at the seek point, then large partial copies', () => {
  const gap = { ...other, playableRanges: [[200, 930]] };
  assert.deepEqual(rank([gap, job]).map(pick => [pick.job.id, pick.covered]), [['cache-a', true], ['cache-b', false]]);
  assert.equal(rank([job, {...other, status:'ready'}])[0].job.id, other.id);
  assert.deepEqual(rank([{...gap, playableRanges:[[200, 600]]}]), []);
  assert.deepEqual(rank([{...job, playableRanges:[[118, 121]]}]), []);
  assert.equal(rank([{...job, playableRanges:[[118, 130]]}])[0].covered, true);
});

test('requires the same edition, permitted source, quality, policy and a usable partial plan', () => {
  for (const changed of [{year:'2025'}, {title:'生化危机'}, {source:'private'}, {source:'a', superseded:true},
    {quality:'lowest'}, {error:'network'}, {filterAds:false}, {currentFilter:false}, {filterFingerprint:true},
    {playableRanges:undefined}, {canStream:false}, {durationSeconds:0}, {status:'queued', bytes:0}, {episode:2}]) {
    assert.deepEqual(rank([{...job,...changed}]), [], JSON.stringify(changed));
  }
  assert.deepEqual(rank([job], {partial:false}), []);
  assert.deepEqual(rank([job], {excludeSource: 'a'}), []);
  assert.deepEqual(rank([job], {year:undefined}), []);
});

test('matches labeled episodes on independently ordered sources and validates continuation duration', () => {
  const reordered = {...job, episode:4, episodeIdentity:'label:e2'};
  assert.equal(rank([reordered], {episode:2, episodeIdentity:'label:e2', duration:1000})[0].job.episode, 4);
  assert.deepEqual(rank([reordered], {episode:4, episodeIdentity:'label:s2e4'}), []);
  assert.deepEqual(rank([reordered], {episode:2, episodeIdentity:'label:e2', duration:900}), []);
});


test('resumes using the cached source history only for an unspecified position', () => {
  const second = {...job, episode:2, episodeIdentity:'label:e2', playableRanges:[[300, 325]]};
  const records = {'a+874':{index:2, play_time:310}};
  assert.equal(rank([second], {records, useRecordEpisode:true, useRecordTime:true})[0].covered, true);
  assert.deepEqual(rank([second], {records, useRecordEpisode:true, useRecordTime:false}), []);
  assert.deepEqual(rank([second], {records, useRecordEpisode:false, useRecordTime:true}), []);
});
