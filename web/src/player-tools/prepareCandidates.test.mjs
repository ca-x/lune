import assert from 'node:assert/strict';
import test from 'node:test';
import { prepareCandidates } from './prepareCandidates.ts';

const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
globalThis.window = globalThis;

test('a fast first result starts one request, including in parallel mode', async () => {
  const seen = [];
  await prepareCandidates([1, 2, 3, 4], 4, new AbortController().signal, async item => {
    seen.push(item);
    return true;
  });
  assert.deepEqual(seen, [1]);
});

test('all eight authorized candidates can be reached while keeping at most three in flight', async () => {
  let active = 0, peak = 0;
  const candidates = Array.from({length: 8}, (_, i) => i + 1), seen = [];
  await prepareCandidates(candidates, 3, new AbortController().signal, async item => {
    seen.push(item);
    peak = Math.max(peak, ++active);
    await delay(270);
    active--;
    return item === 8;
  });
  assert.deepEqual(seen, candidates);
  assert.equal(peak, 3);
});

test('disabling or leaving selection cancels every in-flight request and stops admission', async () => {
  const stop = new AbortController(), seen = [], cancelled = [];
  await prepareCandidates([1, 2, 3, 4], 4, stop.signal, (item, signal) => new Promise(resolve => {
    seen.push(item);
    signal.addEventListener('abort', () => { cancelled.push(item); resolve(false); });
    if (item === 2) queueMicrotask(() => stop.abort());
  }));
  await delay(115);
  assert.deepEqual(seen, [1, 2]);
  assert.deepEqual(cancelled, seen);
});

test('the settle window lets in-flight samples finish before ranking', async () => {
  const finished = [];
  await prepareCandidates([1, 2], 2, new AbortController().signal, async item => {
    await delay(item === 1 ? 10 : 300);
    finished.push(item);
    return true;
  }, 0, 800);
  assert.deepEqual(finished, [1, 2]);
});
