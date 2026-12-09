// Remembers sites that recently failed to start playback for this account so the
// automatic choice tries healthier sites first. A later success clears the mark.
const prefix = "lune.sourceFailures:";
const ttl = 30 * 60_000;
const limit = 64;
type Failures = Record<string, number>;

function storageKey(account: string) {
  return prefix + JSON.stringify(account);
}

function read(account: string, now = Date.now()): Failures {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(storageKey(account)) || "{}");
    if (!value || typeof value !== "object" || Array.isArray(value)) return {};
    return Object.fromEntries(Object.entries(value).filter(
      ([, at]) => typeof at === "number" && now - at < ttl && at <= now,
    ));
  } catch {
    return {};
  }
}

function write(account: string, failures: Failures) {
  try {
    const rows = Object.entries(failures).sort((a, b) => b[1] - a[1]).slice(0, limit);
    if (rows.length) localStorage.setItem(storageKey(account), JSON.stringify(Object.fromEntries(rows)));
    else localStorage.removeItem(storageKey(account));
  } catch {
    /* Selection still works without persistent storage. */
  }
}

export function markSourceFailed(account: string, source: string, now = Date.now()) {
  write(account, { ...read(account, now), [source]: now });
}

export function markSourceHealthy(account: string, source: string) {
  const failures = read(account);
  if (!(source in failures)) return;
  delete failures[source];
  write(account, failures);
}

export function recentlyFailed(account: string, now = Date.now()) {
  return new Set(Object.keys(read(account, now)));
}

// Stable partition: healthy sites keep their rank, recently failed sites move last.
export function demoteFailed<T extends { source: string }>(items: T[], failed: Set<string>) {
  if (!failed.size) return items;
  return [...items.filter((c) => !failed.has(c.source)), ...items.filter((c) => failed.has(c.source))];
}
