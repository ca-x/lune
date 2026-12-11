import type { Collection } from './api';
import type { SourceCandidate } from './sourceCandidates';
import type { CacheJob } from './player-tools/videoCache';

type AvailableJob = Extract<CacheJob, { bytes: number }>;
type Options = {
  title: string;
  year?: string;
  episode: number;
  episodeIdentity?: string;
  seconds: number;
  duration?: number;
  candidates: SourceCandidate[];
  permitted: ReadonlySet<string>;
  quality: string;
  partial: boolean;
  filterAds: boolean;
  fingerprint: boolean;
  records?: Collection;
  useRecordEpisode?: boolean;
  useRecordTime?: boolean;
  excludeSource?: string;
};
export type CachedSource = { job: AvailableJob; candidate: SourceCandidate; covered: boolean; percent: number };

export function matchesCacheAdFilter(job: AvailableJob, enabled: boolean, fingerprint: boolean) {
  return job.extension !== 'hls' || (job.currentFilter !== false && !!job.filterAds === enabled && !!job.filterFingerprint === fingerprint);
}

function titleKey(title: string) {
  return title.normalize('NFKC').trim().toLowerCase().replace(/\s+/gu, ' ');
}

// Six continuous seconds gives the player a start while the cache fills the next segment.
const startupSeconds = 6;
const substantialPercent = 70;

export function rankCachedSources(jobs: readonly CacheJob[], options: Options): CachedSource[] {
  const picks: CachedSource[] = [];
  const title = titleKey(options.title);
  const year = /^\d{4}$/.test(options.year ?? '') ? options.year : undefined;
  for (const job of jobs) {
    if (!('bytes' in job) || !job.bytes || job.superseded || job.error || job.status === 'queued' ||
        !options.permitted.has(job.source) || options.excludeSource === job.source || job.quality !== options.quality ||
        !matchesCacheAdFilter(job, options.filterAds, options.fingerprint) || !title || titleKey(job.title) !== title) continue;
    const known = options.candidates.find(item => item.source === job.source && item.id === job.videoId);
    // A missing year is only safe when the exact source/id came from the matching catalogue candidates.
    if (year && job.year && job.year !== year || known?.year && job.year && known.year !== job.year) continue;
    if (year && known?.year && known.year !== year) continue;
    if (!known && (!year || job.year !== year)) continue;
    const record = options.records?.[`${job.source}+${job.videoId}`];
    const episode = options.useRecordEpisode ? record?.index || options.episode : options.episode;
    if (options.episodeIdentity ? job.episodeIdentity !== options.episodeIdentity : job.episode !== episode) continue;
    const seconds = options.useRecordTime && record?.index === job.episode ? record.play_time ?? options.seconds : options.seconds;
    const duration = job.durationSeconds ?? 0;
    if (duration && (seconds >= duration || (options.duration && Math.abs(duration - options.duration) > Math.min(15, Math.max(1, options.duration * 0.03))))) continue;
    const ready = job.status === 'ready';
    let covered = ready, percent = ready ? 100 : 0;
    if (!ready) {
      if (!options.partial || job.canStream === false || !duration || !job.playableRanges?.length) continue;
      const end = Math.min(duration, seconds + startupSeconds);
      covered = job.playableRanges.some(([from, to]) => from <= seconds && to >= end);
      percent = Math.min(100, 100 * job.playableRanges.reduce((sum, [from, to]) => sum + to - from, 0) / duration);
      if (!covered && (job.status !== 'running' || percent < substantialPercent)) continue;
    }
    picks.push({ job, candidate: known ?? { source: job.source, id: job.videoId, title: job.title,
      year: job.year ?? undefined, source_name: job.sourceName || job.source }, covered, percent });
  }
  return picks.sort((a, b) => Number(b.job.status === 'ready') - Number(a.job.status === 'ready') ||
    Number(b.covered) - Number(a.covered) || b.percent - a.percent || b.job.accessed - a.job.accessed || a.job.id.localeCompare(b.job.id));
}
