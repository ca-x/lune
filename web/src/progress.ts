import {
  ApiError,
  client,
  post,
  versionPath,
  watchHistoryPath,
  type Collection,
  type Saved,
} from "./api";
const active = new Set<string>();
// Each write has a unique storage key. An old POST can only acknowledge its
// own version, even if a second tab writes between its response and cleanup.
type LegacyBatch = { raw: string; remaining: Set<string> };
type Draft = {
  key: string;
  record: Saved;
  token: string;
  legacy?: LegacyBatch;
};
const volatile = new Map<string, Draft>();
const again = new Set<string>();
const writer = crypto.getRandomValues(new Uint32Array(4)).join("-");
let sequence = 0;

function prefix(user: string, key?: string) {
  const base = `lune.pending-progress:${JSON.stringify(user)}:`;
  return key === undefined ? base : `${base}${JSON.stringify(key)}:`;
}
function address(user: string, draft: Draft) {
  return prefix(user, draft.key) + draft.token;
}
function validRecord(value: unknown): value is Saved {
  return (
    !!value &&
    typeof value === "object" &&
    "save_time" in value &&
    Number.isFinite(value.save_time)
  );
}
function readVersions(user: string, key?: string) {
  const start = prefix(user, key);
  const rows: Draft[] = [];
  try {
    for (const name of Object.keys(localStorage)) {
      if (!name.startsWith(start)) continue;
      try {
        const raw = localStorage.getItem(name);
        const draft = raw && JSON.parse(raw);
        if (
          draft &&
          typeof draft.key === "string" &&
          typeof draft.token === "string" &&
          !draft.legacy &&
          validRecord(draft.record) &&
          address(user, draft) === name
        )
          rows.push(draft);
      } catch {
        /* A damaged entry does not block other films. */
      }
    }
  } catch {
    /* Storage is optional in private browsing. */
  }
  for (const [name, draft] of volatile)
    if (name.startsWith(start)) rows.push(draft);
  return rows;
}
function queued(user: string, key?: string) {
  const rows = readVersions(user, key);
  // Drain the pre-upgrade map in place. This also works when storage is too
  // full to duplicate it. No tab ever rewrites the map to acknowledge one film.
  try {
    const raw = localStorage.getItem(`lune.progress.${user}`);
    if (!raw) return rows;
    const map = JSON.parse(raw);
    if (map && typeof map === "object" && !Array.isArray(map)) {
      const batch: LegacyBatch = { raw, remaining: new Set() };
      for (const [film, record] of Object.entries(map)) {
        if (!validRecord(record)) continue;
        batch.remaining.add(film);
        if (key === undefined || film === key)
          rows.push({ key: film, record, token: "", legacy: batch });
      }
    }
  } catch {
    /* Ignore unreadable legacy storage. */
  }
  return rows;
}
function compare(a: Draft, b: Draft) {
  const time = a.record.save_time - b.record.save_time;
  if (time || a.token === b.token) return time;
  return a.token < b.token ? -1 : 1;
}
function latest(user: string, key: string) {
  return queued(user, key).sort(compare).at(-1);
}
function acknowledge(user: string, draft: Draft) {
  if (draft.legacy) {
    const { raw, remaining } = draft.legacy;
    remaining.delete(draft.key);
    const name = `lune.progress.${user}`;
    if (!remaining.size && localStorage.getItem(name) === raw)
      localStorage.removeItem(name);
  } else {
    const name = address(user, draft);
    if (!volatile.delete(name)) localStorage.removeItem(name);
  }
}
function enqueue(user: string, key: string, record: Saved) {
  const token = `${Date.now().toString(36)}-${(++sequence).toString(36).padStart(8, "0")}-${writer}`;
  const draft: Draft = { key, record, token };
  const name = address(user, draft);
  try {
    localStorage.setItem(name, JSON.stringify(draft));
  } catch {
    volatile.set(name, draft);
  }
  // Coalesce within one episode and captured revision. A volatile write must
  // never evict a durable one before the server has accepted it.
  const versions = readVersions(user, key)
    .filter((row) => row.record.revision === record.revision && row.record.index === record.index)
    .sort(compare);
  const newest = versions.at(-1);
  const durable = versions
    .filter((row) => !volatile.has(address(user, row)))
    .at(-1);
  for (const row of versions) {
    if (row !== newest && row !== durable) acknowledge(user, row);
  }
}
export function unsent(user: string, key: string) {
  return latest(user, key)?.record;
}
export function remember(user: string, key: string, record: Saved) {
  enqueue(user, key, record);
  if (
    client.getQueryData<{ username: string }>(["/api/session"])?.username ===
    user
  )
    client.setQueryData<Collection>(["/api/playrecords"], (data) =>
      (data?.[key]?.save_time ?? 0) > record.save_time ? data : { ...data, [key]: record });
  void flush(user);
}
export async function flush(user: string, refresh = false) {
  if (active.has(user)) {
    again.add(user);
    return;
  }
  active.add(user);
  let synced = false;
  try {
    async function drain() {
      do {
        again.delete(user);
        for (const draft of queued(user)) {
          if (
            client.getQueryData<{ username: string }>(["/api/session"])
              ?.username !== user
          )
            return;
          const { key, record } = draft;
          try {
            await post("/api/playrecords", {
              key,
              record,
              revision: record.revision,
              expectedUser: user,
            });
            synced = true;
          } catch (e) {
            // A malformed legacy record must not permanently block newer saves.
            if (
              !(e instanceof ApiError) ||
              (e.status !== 400 && e.status !== 412)
            )
              throw e;
            if (e.status === 412) {
              void client.invalidateQueries({ queryKey: ["/api/playrecords"] });
              // A draft keeps the revision it was captured against. Only a new playback session
              // may save against a newer generation after a deletion.
              void client.invalidateQueries({
                queryKey: [versionPath("/api/playrecords", key)],
              });
            }
          }
          acknowledge(user, draft);
        }
      } while (again.has(user));
    }
    if (navigator.locks) await navigator.locks.request(prefix(user), drain);
    else await drain();
  } catch {
    /* Retry on reconnect, next save, or page entry. */
  } finally {
    active.delete(user);
    // A save can arrive while the browser is releasing the cross-tab lock.
    if (again.delete(user)) void flush(user, refresh);
    if (synced && client.getQueryData<{ username: string }>(["/api/session"])?.username === user)
      void client.invalidateQueries({ queryKey: [watchHistoryPath] });
    if (
      synced &&
      refresh &&
      client.getQueryData<{ username: string }>(["/api/session"])?.username ===
        user
    )
      void client.invalidateQueries({ queryKey: ["/api/playrecords"] });
  }
}
