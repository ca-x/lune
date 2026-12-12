import { useEffect, useRef, useState } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { api, query, type Film } from "./api";
import { compatibleDoubanIds, rankCachedSources } from "./cacheAffinity";
import { useEnabledSourceKeys } from "./plugins";
import { useText } from "./preferences";
import {
  candidateHints,
  matchesTitle,
  type SourceCandidate,
} from "./sourceCandidates";
import {
  canResumeAt,
  episodeIdentity,
  matchingEpisode,
} from "./sourceEpisodes";
import { recentlyFailed } from "./player-tools/sourceHealth";
import { cachedMediaUrl, type PlaybackJobs } from "./player-tools/videoCache";

async function readCachedDuration(
  url: string,
  hls: boolean,
  signal: AbortSignal,
) {
  if (hls) {
    const response = await fetch(url, { signal });
    if (!response.ok) throw new Error();
    const playlist = await response.text();
    if (!/^#EXT-X-ENDLIST\s*$/m.test(playlist)) throw new Error();
    return Array.from(playlist.matchAll(/^#EXTINF:([\d.]+)/gm), (m) =>
      Number(m[1]),
    ).reduce((a, b) => a + b, 0);
  }
  const probe = document.createElement("video");
  try {
    return await new Promise<number>((resolve, reject) => {
      signal.throwIfAborted();
      signal.addEventListener("abort", reject, { once: true });
      probe.onloadedmetadata = () => resolve(probe.duration);
      probe.onerror = reject;
      probe.preload = "metadata";
      probe.src = url;
    });
  } finally {
    probe.onloadedmetadata = probe.onerror = null;
    probe.removeAttribute("src");
    probe.load();
  }
}

type Props = {
  film: Film;
  episode: number;
  video: HTMLVideoElement | null;
  resume: number;
  cache: PlaybackJobs;
  candidates?: SourceCandidate[];
  user: string;
  filterAds: boolean;
  fingerprint: boolean;
};

export function CachedSourceSuggestion({
  film,
  episode,
  video,
  resume,
  cache,
  candidates,
  user,
  filterAds,
  fingerprint,
}: Props) {
  const loc = useLocation(),
    nav = useNavigate(),
    t = useText();
  const permitted = useEnabledSourceKeys("playback");
  const [dismissed, dismiss] = useState(false),
    [busy, setBusy] = useState(false),
    [error, setError] = useState(false);
  const [, refresh] = useState(0);
  const controller = useRef<AbortController | undefined>(undefined);
  useEffect(() => () => controller.current?.abort(), []);
  useEffect(() => {
    const update = () => refresh((n) => n + 1);
    video?.addEventListener("seeked", update);
    return () => video?.removeEventListener("seeked", update);
  }, [video]);
  const identity = episodeIdentity(film, episode);
  if (dismissed || !permitted || !identity) return null;
  const position = () =>
    video && video.readyState >= 1 ? video.currentTime : resume;
  const options = {
    title: film.title,
    year: film.year,
    doubanId: film.douban_id,
    episode,
    episodeIdentity: identity,
    seconds: position(),
    duration: video?.duration,
    candidates: [
      film,
      ...(candidates ?? candidateHints(loc.state?.candidates)),
    ],
    permitted,
    quality: cache.quality,
    partial: true,
    filterAds,
    fingerprint,
  };
  const ranked = rankCachedSources(cache.jobs, options);
  const failed = recentlyFailed(user);
  const best = ranked.find(
    (item) => item.covered && !failed.has(item.job.source),
  );
  const current = ranked.find(
    (item) => item.job.source === film.source && item.job.videoId === film.id,
  );
  if (
    !best ||
    best.job.source === film.source ||
    (current?.covered && current.job.status === "ready")
  )
    return null;
  const name = best.candidate.source_name || best.job.source;
  const stay = () => {
    controller.current?.abort();
    dismiss(true);
    document.querySelector<HTMLButtonElement>(".source-trigger")?.focus();
  };
  async function accept() {
    if (!best || busy) return;
    const request = new AbortController();
    controller.current = request;
    setBusy(true);
    setError(false);
    try {
      const source = best.job.source,
        id = best.job.videoId;
      const signal = AbortSignal.any([
        request.signal,
        AbortSignal.timeout(8000),
      ]);
      const detail = await api<Film>(query("/api/detail", { source, id }), {
        signal,
      });
      const duration =
        best.job.durationSeconds ??
        (position() > 0
          ? await readCachedDuration(
              cachedMediaUrl(best.job, user),
              best.job.extension === "hls",
              signal,
            )
          : undefined);
      const seconds = position();
      if (
        seconds > 0 &&
        (!duration ||
          !canResumeAt(
            { seconds, duration: video?.duration || duration },
            duration,
          ))
      )
        throw new Error();
      if (request.signal.aborted) return;
      if (
        detail.source !== source ||
        detail.id !== id ||
        !compatibleDoubanIds(film.douban_id, best.job.doubanId, detail.douban_id) ||
        !matchesTitle(detail, film.title, film.year) ||
        matchingEpisode(film, episode, detail) !== best.job.episode ||
        !rankCachedSources([best.job], { ...options, seconds }).some(
          (item) => item.covered,
        )
      )
        throw new Error();
      nav(
        query("/play", {
          source,
          id,
          episode: best.job.episode,
          t: Math.floor(seconds),
        }),
        {
          replace: true,
          state: {
            preferredCacheJobId: best.job.id,
            candidates: options.candidates,
            searchFrom: loc.state?.searchFrom,
            autoplay: !!video && !video.paused,
            directPlaybackKey: JSON.stringify([source, id, loc.key]),
          },
        },
      );
    } catch {
      if (!request.signal.aborted) setError(true);
    } finally {
      if (!request.signal.aborted) setBusy(false);
    }
  }
  return (
    <aside className="cache-suggestion">
      <span role="status">
        {error
          ? t(
              "暂时无法从该缓存续播，当前片源可继续播放。",
              "This cache is unavailable. Playback can continue here.",
            )
          : t(
              `${name} 已缓存 ${Math.floor(best.percent)}%，可从当前位置续播。`,
              `${name} is ${Math.floor(best.percent)}% cached and can resume here.`,
            )}
      </span>
      <button type="button" disabled={busy} onClick={accept}>
        {t(`切换到 ${name}`, `Switch to ${name}`)}
      </button>
      <button type="button" onClick={stay}>
        {t(
          `继续用 ${film.source_name || film.source}`,
          `Stay on ${film.source_name || film.source}`,
        )}
      </button>
    </aside>
  );
}
