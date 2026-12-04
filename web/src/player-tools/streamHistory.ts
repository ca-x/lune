import type { Measurement } from "../smartSources";
import { playbackRate } from "./streamPolicy";

export type StreamIdentity = { account: string; source: string; id: string; episode: number | string };
type StreamObservation = {
  sample: Measurement;
  estimate: number;
  bitrate: number;
  downloadRatios: number[];
  viaRelay: boolean;
  measuredAt: number;
};

const recent = new Map<string, StreamObservation>();
const ttl = 5 * 60_000;

function key({ account, source, id, episode }: StreamIdentity) {
  const network = (navigator as Navigator & { connection?: { effectiveType?: string } }).connection;
  return JSON.stringify([account, source, id, episode, network?.effectiveType ?? "unknown"]);
}

export function streamObservation(identity: StreamIdentity, rate: number) {
  const value = recent.get(key(identity));
  if (!value || performance.now() - value.measuredAt >= ttl) return;
  const speed = playbackRate(rate);
  return {
    ...value,
    sample: {
      ...value.sample,
      requiredBytesPerSecond: Math.ceil(value.bitrate * speed / 8),
      lateFragments: value.downloadRatios.filter((ratio) => ratio * speed > 1).length,
      observedFragments: value.downloadRatios.length,
    },
  };
}

export function rememberStream(identity: StreamIdentity, label: string | undefined, value: Omit<StreamObservation, "measuredAt">) {
  const observation = { ...value, measuredAt: performance.now() };
  const keys = [key(identity)];
  if (label) keys.push(key({ ...identity, episode: label }));
  for (const id of keys) {
    recent.delete(id);
    recent.set(id, observation);
  }
  while (recent.size > 64) {
    const oldest = recent.keys().next();
    if (oldest.done) break;
    recent.delete(oldest.value);
  }
}
