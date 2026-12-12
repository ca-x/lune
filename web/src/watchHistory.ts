import type { Saved } from "./api";

export type WatchRecord = Saved & { media_key: string };
export type WatchCollection = Record<string, WatchRecord>;
export type WatchEntry = { key: string; record: WatchRecord };

export function finishedEpisode(record: WatchRecord, percent: number) {
  const { index, total_episodes, play_time, total_time } = record;
  return Number.isSafeInteger(total_episodes) && total_episodes > 1 &&
    index !== undefined && Number.isSafeInteger(index) && index > 0 && index <= total_episodes &&
    typeof total_time === "number" && Number.isFinite(total_time) && total_time > 0 &&
    typeof play_time === "number" && Number.isFinite(play_time) && play_time * 100 >= total_time * percent;
}

export function historyContinuations(groups: WatchEntry[][], percent: number) {
  const series = new Map<string, Map<number, WatchRecord>>();
  const next = new Map<WatchRecord, { index: number; play_time: number }>();
  for (const { record } of groups.flat()) {
    if (!record.index) continue;
    const episodes = series.get(record.media_key) ?? new Map<number, WatchRecord>();
    if (!episodes.has(record.index)) episodes.set(record.index, record);
    series.set(record.media_key, episodes);
  }
  for (const episodes of series.values()) {
    const indices = [...episodes.keys()].sort((left, right) => right - left);
    for (const index of indices) {
      const record = episodes.get(index)!;
      if (!finishedEpisode(record, percent)) continue;
      const following = episodes.get(index + 1);
      if (following && finishedEpisode(following, percent)) {
        const target = next.get(following);
        if (target) next.set(record, target);
      } else if (following || index < record.total_episodes) {
        next.set(record, { index: index + 1, play_time: following?.play_time ?? 0 });
      }
    }
  }
  return next;
}

function normalized(value: unknown) {
  return typeof value === "string" ? value.normalize("NFKC").toLowerCase().trim().replace(/\s+/gu, " ") : "";
}

export function watchEpisode(record: WatchRecord) {
  const label = typeof record.episode_label === "string" ? record.episode_label.trim() : "";
  const clean = normalized(label);
  const season = /^s(?:eason\s*)?(\d+)[\s._-]*e(?:p(?:isode)?)?\s*(\d+)$/.exec(clean);
  const ordinal = /^(?:第\s*|e(?:p(?:isode)?)?[.\s-]*)?(\d+)\s*(?:集|话|話|期)?$/u.exec(clean);
  if (season) {
    // A season-qualified episode cannot be inferred from a legacy list position.
    return { ordinal: undefined, label, name: `s${Number(season[1])}e${Number(season[2])}`, movie: false };
  }
  const index = ordinal ? Number(ordinal[1]) : record.index;
  const titled = clean && clean !== normalized(record.title) && !ordinal &&
    !/^(?:正片|电影|全集|完整版|feature|(?:full )?movie|(?:超清|高清|蓝光)|(?:hd|fhd|uhd|4k|\d{3,4}p))$/u.test(clean);
  const movie = record.total_episodes === 1 && !titled && (index ?? 1) === 1 &&
    !/^(?:第|e\d|ep\b|episode\b)|[集话話期]$/u.test(clean);
  return { ordinal: index ?? (movie ? 1 : undefined), label: titled ? label : "", name: titled ? clean : "", movie };
}

function sameEpisode(a: ReturnType<typeof watchEpisode>, b: ReturnType<typeof watchEpisode>) {
  if (a.name && b.name) return a.name === b.name;
  return a.ordinal !== undefined && a.ordinal === b.ordinal;
}

export function groupWatchHistory(collection?: WatchCollection) {
  const entries = Object.entries(collection ?? {})
    .filter(([, record]) => typeof record.media_key === "string" && record.media_key.includes("+"))
    .sort(([aKey, a], [bKey, b]) => (b.save_time || 0) - (a.save_time || 0) || aKey.localeCompare(bKey));
  const groups: WatchEntry[][] = [];
  let anchor: { title: string; year: string; episode: ReturnType<typeof watchEpisode> } | undefined;
  for (const [key, record] of entries) {
    const entry = { key, record };
    const title = normalized(record.title);
    const year = /^\d{4}$/.test(record.year) ? record.year : "";
    const episode = watchEpisode(record);
    const current = groups.at(-1);
    if (anchor && current && title && anchor.title === title &&
        (!year || !anchor.year || year === anchor.year) &&
        sameEpisode(anchor.episode, episode) &&
        !current.some(({ record: other }) => other.media_key === record.media_key && other.index !== record.index)) {
      current.push(entry);
      anchor.year ||= year;
      if (!anchor.episode.name && episode.name) anchor.episode = episode;
    } else {
      groups.push([entry]);
      anchor = { title, year, episode };
    }
  }
  return groups;
}
