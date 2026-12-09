import { useSyncExternalStore } from "react";
import { prepareCandidates } from "./player-tools/prepareCandidates";
import { playbackRate, probeConcurrency, type StreamStrategy } from "./player-tools/streamPolicy";
import { streamObservation } from "./player-tools/streamHistory";
import { demoteFailed, recentlyFailed } from "./player-tools/sourceHealth";
import { api, type Film } from "./api";
import {
  candidateHints,
  candidateKey,
  type SourceCandidate,
} from "./sourceCandidates";
import { episodeIdentity, matchingEpisode } from "./sourceEpisodes";

type Key = Pick<SourceCandidate, "source" | "id">;
export type Measurement = {
  latencyMs?: number;
  bytesPerSecond?: number;
  headersOnly?: boolean;
  requiredBytesPerSecond?: number;
  height?: number;
  lateFragments?: number;
  observedFragments?: number;
  width?: number;
  failed?: boolean;
};
export type Probe = { film?: Film; episode?: number; sample: Measurement };
const root = "/api/plugins/smart-source/";
// Large enough for a throughput reading past TCP slow start; 64 KiB usually ended
// before a rate could be computed, leaving the score to quality and ping alone.
const mediaBytes = 256 * 1024;
// One probe resolves the detail, master and media playlists before the sample.
const desktopProbeMs = 2500;
const mobileProbeMs = 850;
// After the first usable sample, let probes already in flight finish so the rank
// compares sources instead of taking whichever answered first.
const settleMs = 800;
export function signedRelayUrl(path?: string | null) {
  if (!path) return;
  try {
    const url = new URL(path, location.origin);
    if (
      url.origin === location.origin &&
      url.pathname.startsWith("/api/media/relay/")
    )
      return url.href;
  } catch {
    /* malformed response */
  }
}
function request<T>(action: string, data: unknown, signal: AbortSignal) {
  return api<T>(root + action, {
    method: "POST",
    body: JSON.stringify(data),
    signal,
  });
}
function ids({ source, id }: Key) {
  return { source, id };
}
function toKey(item: Key) {
  return JSON.stringify([item.source, item.id]);
}

// Read complete track headers even when a large movie box continues past the sample.
function mp4Size(bytes: Uint8Array) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
  function boxes(
    start: number,
    end: number,
    depth: number,
  ): { width: number; height: number } | undefined {
    for (let at = start; at + 8 <= end;) {
      const size = view.getUint32(at);
      if (size < 8) return;
      const type = String.fromCharCode(...bytes.subarray(at + 4, at + 8));
      if ((type === "moov" || type === "trak") && depth < 2) {
        const height = boxes(at + 8, Math.min(at + size, end), depth + 1);
        if (height) return height;
      }
      if (type === "tkhd" && depth === 2 && size >= 92 && at + size <= end) {
        const width = view.getUint32(at + size - 8) >>> 16;
        const height = view.getUint32(at + size - 4) >>> 16;
        if (width && height && height <= 16384) return { width, height };
      }
      at += size;
    }
  }
  return boxes(0, bytes.length, 0);
}
async function prefix(
  url: string,
  limit: number,
  range: boolean,
  signal: AbortSignal,
  onFirstByte?: (ms: number) => void,
) {
  const start = performance.now();
  const res = await fetch(url, {
    signal,
    cache: "no-store",
    headers: range ? { Range: `bytes=0-${limit - 1}` } : {},
  });
  const reader = res.body?.getReader();
  if (!res.ok || !reader || (range && /^(?:text\/html|application\/(?:json|xhtml\+xml))/i.test(res.headers.get("content-type") || ""))) {
    await reader?.cancel();
    throw Error("sample");
  }
  const buffer = new Uint8Array(limit);
  let length = 0;
  let firstLength = 0;
  let firstAt = 0, lastAt = 0;
  let latencyMs = 0;
  try {
    while (length < limit) {
      const { done, value } = await reader.read();
      if (done) break;
      const take = Math.min(limit - length, value.length);
      if (!take) continue;
      lastAt = performance.now();
      if (!length) {
        firstAt = lastAt;
        firstLength = take;
        latencyMs = Math.max(1, Math.round(firstAt - start));
        onFirstByte?.(latencyMs);
      }
      buffer.set(value.subarray(0, take), length);
      length += take;
    }
    if (!length) throw Error("empty sample");
    const elapsed = lastAt - firstAt, bodyBytes = length - firstLength;
    return {
      bytes: buffer.subarray(0, length),
      latencyMs,
      bytesPerSecond:
        elapsed >= 1 && bodyBytes >= 16 * 1024
          ? Math.round((bodyBytes * 1000) / elapsed)
          : undefined,
    };
  } finally {
    void reader.cancel().catch(() => {});
  }
}
async function observe(
  film: Film,
  episode: number,
  mobile: boolean,
  rate: number,
  signal: AbortSignal,
  onLatency?: (sample: Measurement, measureBody: boolean) => void,
): Promise<Measurement> {
  const index = episode - 1;
  const url = signedRelayUrl(film.playback_urls?.[index]);
  if (!url) return {};
  if (mobile) {
    // HEAD only. A CORS denial is inconclusive and never rules out playing via the signed relay.
    const direct = film.episodes?.[index];
    if (!direct || !/^https?:\/\//i.test(direct)) return {};
    const start = performance.now();
    try {
      const res = await fetch(direct, {
        method: "HEAD",
        credentials: "omit",
        referrerPolicy: "no-referrer",
        cache: "no-store",
        signal,
      });
      if (!res.ok) return {};
      const sample = { latencyMs: Math.max(1, Math.round(performance.now() - start)), headersOnly: true };
      onLatency?.(sample, false);
      return sample;
    } catch {
      return {};
    }
  }
  if (/\.m3u8(?:$|\?)/i.test(url)) {
    const head = await prefix(url, 16 * 1024, false, signal);
    const playlist = new TextDecoder().decode(head.bytes);
    if (!playlist.trimStart().startsWith("#EXTM3U")) return { failed: true };
    const variants = Array.from(
      playlist.matchAll(/^#EXT-X-STREAM-INF:([^\r\n]*)\r?\n([^#\r\n]+)/gim),
      (m) => {
        const size = /RESOLUTION=(\d+)x(\d+)/i.exec(m[1]);
        const bitrate = Number(/(?:^|,)BANDWIDTH=(\d+)/i.exec(m[1])?.[1]);
        return {
          url: signedRelayUrl(m[2].trim()),
          bitrate,
          width: Number(size?.[1]) || undefined,
          height: Number(size?.[2]) || undefined,
        };
      },
    )
      .filter((v) => v.url)
      .sort((a, b) => (a.bitrate || Infinity) - (b.bitrate || Infinity));
    const variant = variants[0];
    const lines = variant?.url
      ? new TextDecoder().decode(
          (await prefix(variant.url, 16 * 1024, false, signal)).bytes,
        )
      : playlist;
    const segment = lines
      .split(/\r?\n/)
      .find((line) => line && !line.startsWith("#"));
    const media = signedRelayUrl(segment);
    const metadata = {
      width: variant?.width,
      height: variant?.height,
    };
    if (!media || !/\.(ts|m4s|mp4)(?:$|\?)/i.test(media)) return metadata;
    const sample = await prefix(media, mediaBytes, true, signal, (latencyMs) => onLatency?.({ latencyMs }, true));
    const bitrate = variant?.bitrate;
    return {
      ...metadata,
      latencyMs: sample.latencyMs,
      bytesPerSecond: sample.bytesPerSecond,
      requiredBytesPerSecond: bitrate && Number.isSafeInteger(bitrate) ?
        Math.ceil(bitrate * rate / 8) : undefined,
    };
  }
  const sample = await prefix(url, mediaBytes, true, signal, (latencyMs) => onLatency?.({ latencyMs }, true));
  return {
    latencyMs: sample.latencyMs,
    bytesPerSecond: sample.bytesPerSecond,
    ...mp4Size(sample.bytes),
  };
}
function savedRate() {
  try {
    return Number(localStorage.getItem("lune.speed"));
  } catch {
    return 1;
  }
}
function connection() {
  return (
    navigator as Navigator & {
      connection?: EventTarget & { saveData?: boolean; effectiveType?: string };
    }
  ).connection;
}
function watchConnection(change: () => void) {
  const net = connection();
  net?.addEventListener?.("change", change);
  return () => net?.removeEventListener?.("change", change);
}
export function needsConservativeMedia() {
  const { saveData, effectiveType } = connection() ?? {};
  return !!saveData || effectiveType === "2g" || effectiveType === "slow-2g";
}
function mirrorSupport() {
  if (needsConservativeMedia()) return "low-data";
  return window.MediaSource?.isTypeSupported('video/mp4; codecs="avc1.42E01E"')
    ? "available"
    : "unsupported";
}
export function useMirrorSupport() {
  return useSyncExternalStore(watchConnection, mirrorSupport);
}
export function probeMode(): "weight" | "mobile" | "desktop" {
  const net = connection();
  const appleTouch =
    /iP(?:ad|hone|od)/.test(navigator.userAgent) ||
    (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
  if (needsConservativeMedia() || appleTouch) return "weight";
  return /Android|Mobile/i.test(navigator.userAgent) ||
    ["slow-2g", "2g", "3g"].includes(net?.effectiveType || "")
    ? "mobile"
    : "desktop";
}
export function useProbeMode() {
  return useSyncExternalStore(watchConnection, probeMode);
}

export function probeBudget() {
  const mode = probeMode();
  return mode === "desktop" ? 8 : mode === "mobile" ? 2 : 0;
}

type ProbeProgress = (candidate: SourceCandidate, sample: Measurement, phase: "latency" | "body" | "done") => void;

// One decision window per automatic choice. The host returns permitted identifiers in ranked order.
export async function selectSmart(
  batch: SourceCandidate[],
  episode: number,
  samples: Map<string, Probe>,
  budget: { remaining: number },
  signal: AbortSignal,
  options: {
    account: string;
    parallel: boolean;
    strategy: StreamStrategy;
    reference?: Film;
    rate?: number;
    report?: ProbeProgress;
    rankOnly?: boolean;
  },
) {
  const rows = batch.slice(0, 32);
  const byKey = new Map(rows.map((c) => [candidateKey(c), c]));
  const mode = options.strategy === "saving" ? "weight" : probeMode();
  const rate = playbackRate(options.rate ?? savedRate());
  const referenceKey = options.reference && candidateKey(options.reference);
  const label = options.reference && episodeIdentity(options.reference, episode);
  const observation = (c: SourceCandidate) => {
    const key = candidateKey(c);
    const sampled = options.rankOnly ? undefined : samples.get(key)?.sample;
    const watchedEpisode = !referenceKey || key === referenceKey ? episode : label;
    const recent = watchedEpisode !== undefined && streamObservation({
      account: options.account, source: c.source, id: c.id, episode: watchedEpisode,
    }, rate);
    if (recent) return {
      ...recent.sample,
      bytesPerSecond: Math.round(recent.estimate / 8),
    };
    if (sampled) {
      const { headersOnly: _headersOnly, ...metrics } = sampled;
      return metrics;
    }
  };
  async function rank() {
    const res = await request<{ order: Key[] }>(
      "rank",
      {
        mode,
        candidates: rows.map((c) => ({
          ...ids(c),
          ...(mode === "weight" ? undefined : observation(c)),
        })),
      },
      signal,
    );
    return demoteFailed(res.order.flatMap((row) => byKey.get(toKey(row)) || []), failed);
  }
  const failed = recentlyFailed(options.account);
  const initial = await rank();
  const mobile = mode === "mobile";
  const sources = new Set<string>();
  const group = initial
    .filter((c) => {
      if (sources.has(c.source) || samples.has(candidateKey(c))) return false;
      sources.add(c.source);
      return true;
    })
    .slice(0, Math.min(budget.remaining, mobile || !options.parallel ? 2 : budget.remaining));
  if (mode === "weight" || options.rankOnly || !group.length ||
      (!options.report && initial.length < 2)) return initial;
  const concurrency = Math.min(group.length, probeConcurrency(options.strategy, options.parallel));
  async function probe(c: SourceCandidate, batchSignal: AbortSignal) {
    budget.remaining--;
    const controller = new AbortController();
    const abort = () => controller.abort();
    batchSignal.addEventListener("abort", abort, { once: true });
    const timer = window.setTimeout(abort, mobile ? mobileProbeMs : desktopProbeMs);
    let film: Film | undefined;
    let index: number | undefined;
    let first: Measurement | undefined;
    const publish = (sample: Measurement, phase: Parameters<ProbeProgress>[2]) => {
      if (!batchSignal.aborted) options.report?.(c, sample, phase);
    };
    try {
      publish({}, "latency");
      film = await request<Film>("probe", ids(c), controller.signal);
      index = options.reference && referenceKey !== candidateKey(c)
        ? matchingEpisode(options.reference, episode, film) : episode;
      const sample = index === undefined ? {} : await observe(film, index, mobile, rate, controller.signal,
        (result, measureBody) => { first = result; publish(result, measureBody ? "body" : "done"); });
      if (batchSignal.aborted) return false;
      samples.set(candidateKey(c), { film, episode: index, sample });
      publish(sample, "done");
      return (
        !sample.failed &&
        (sample.latencyMs !== undefined || sample.bytesPerSecond !== undefined)
      );
    } catch {
      if (!batchSignal.aborted) {
        const sample = first ?? { failed: true };
        samples.set(candidateKey(c), { film, episode: index, sample });
        publish(sample, "done");
      }
      return false;
    } finally {
      window.clearTimeout(timer);
      batchSignal.removeEventListener("abort", abort);
    }
  }
  if (mobile || (!options.parallel && !options.report)) {
    // Two serial samples can break a weight tie: HEAD only on mobile, a short read on desktop.
    for (const item of group) {
      signal.throwIfAborted();
      await probe(item, signal);
    }
  } else if (options.report) {
    // An explicit comparison publishes each result. The batch stays small and shares the same probes.
    for (let i = 0; i < group.length; i += concurrency) {
      signal.throwIfAborted();
      await Promise.all(group.slice(i, i + concurrency).map((item) => probe(item, signal)));
    }
  } else {
    await prepareCandidates(group, concurrency, signal, probe, options.strategy === "auto" ? 300 : 100, settleMs);
  }
  signal.throwIfAborted();
  return rank();
}

function savedKey(user: string) {
  return `lune.manual-sources:${JSON.stringify(user)}`;
}
export function preferredSources(user: string) {
  try {
    return candidateHints(
      JSON.parse(localStorage.getItem(savedKey(user)) || "[]"),
    );
  } catch {
    return [];
  }
}
export function rememberSource(user: string, item: SourceCandidate) {
  const [hint] = candidateHints([item]);
  if (!hint) return;
  try {
    localStorage.setItem(
      savedKey(user),
      JSON.stringify(
        [
          hint,
          ...preferredSources(user).filter(
            (c) => c.title !== hint.title || c.year !== hint.year,
          ),
        ].slice(0, 32),
      ),
    );
  } catch {
    /* Source switching still works without persistent storage. */
  }
}

export function sampleLabel(
  sample: Measurement,
  t: (zh: string, en: string) => string,
) {
  if (sample.failed) return t("取样未完成", "Sample unavailable");
  const values = [];
  if (sample.latencyMs !== undefined)
    values.push(
      sample.headersOnly ? t(`响应头 ${sample.latencyMs} 毫秒`, `${sample.latencyMs} ms to response headers`)
        : t(`首包 ${sample.latencyMs} 毫秒`, `${sample.latencyMs} ms to first byte`),
    );
  if (sample.bytesPerSecond !== undefined)
    values.push(
      t(
        `${Math.round(sample.bytesPerSecond / 1024)} 千字节/秒`,
        `${Math.round(sample.bytesPerSecond / 1024)} KiB/s`,
      ),
    );
  if (sample.height !== undefined)
    values.push(t(`${sample.height} 像素高`, `${sample.height} px high`));
  return values.join(" · ") || t("暂无样本", "No sample yet");
}
