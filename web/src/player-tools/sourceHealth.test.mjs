import assert from 'node:assert/strict';
import test from 'node:test';
import { demoteFailed, markSourceFailed, markSourceHealthy, recentlyFailed } from './sourceHealth.ts';

const store = new Map();
globalThis.localStorage = {
  getItem: key => store.get(key) ?? null,
  setItem: (key, value) => store.set(key, String(value)),
  removeItem: key => store.delete(key),
};

test('a failed site moves last for 30 minutes and a success clears it', () => {
  const now = Date.now();
  markSourceFailed('ann', 'b', now);
  const rows = [{ source: 'a' }, { source: 'b' }, { source: 'c' }];
  assert.deepEqual(demoteFailed(rows, recentlyFailed('ann', now)).map(r => r.source), ['a', 'c', 'b']);
  assert.equal(recentlyFailed('bob', now).size, 0, 'accounts are separate');
  assert.equal(recentlyFailed('ann', now + 31 * 60_000).size, 0, 'marks expire');
  markSourceHealthy('ann', 'b');
  assert.equal(recentlyFailed('ann').size, 0);
});
