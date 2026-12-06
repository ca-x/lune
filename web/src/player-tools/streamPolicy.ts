export type StreamStrategy = "auto" | "saving" | "steady";
export type Delivery = "unknown" | "limited" | "healthy";
export type BufferStatus = { delivery: Delivery; mediaSeconds: number; playoutSeconds: number };

export function streamStrategy(value: string | null | undefined): StreamStrategy {
  return value === "saving" || value === "steady" ? value : "auto";
}

export function playbackRate(rate: number) {
  return Number.isFinite(rate) && rate > 0 ? rate : 1;
}

export function bufferWindow(
  strategy: StreamStrategy, rate: number, compact: boolean, started: boolean,
  delivery: Delivery, bitrate: number, paused = false,
) {
  const saving = strategy === "saving";
  const steady = started && strategy === "steady";
  const playing = saving ? 12 : !started ? 16 : steady ? 36
    : delivery === "healthy" ? 30 : delivery === "limited" ? 16 : 22;
  // While paused there is no playout demand, so read further ahead instead of
  // idling. Data saver keeps its ceiling; the byte budget still caps the read.
  const ahead = paused && !saving;
  const seconds = ahead ? (compact ? 90 : 180) : playing;
  const maxBufferSize = (saving ? 12 : steady ? (compact ? 32 : 64) : compact ? 24 : 48) * 1024 ** 2
    * (ahead ? 2 : 1);
  const sizeWindow = bitrate > 0 ? maxBufferSize * 8 / bitrate : Infinity;
  const forward = Math.max(1, Math.floor(Math.min(
    seconds * playbackRate(rate), sizeWindow, ahead ? 300 : compact ? 60 : 90,
  )));
  // hls.js takes the larger of the bitrate-derived byte target and maxBufferLength.
  // Setting the seconds ceiling too makes these strategies effective for low-bitrate media.
  return {
    maxBufferLength: forward,
    maxMaxBufferLength: forward,
    maxBufferSize,
    backBufferLength: saving ? 8 : compact ? 15 : 30,
  };
}

export function streamDelivery(estimate: number, demand: number, down: number, up: number): Delivery {
  if (!(estimate > 0 && demand > 0)) return "unknown";
  if (estimate * down < demand) return "limited";
  if (estimate * up >= demand) return "healthy";
  return "unknown";
}

export function probeConcurrency(strategy: StreamStrategy, parallel: boolean) {
  return !parallel || strategy === "saving" ? 1 : strategy === "steady" ? 4 : 2;
}

export function latencyGrade(ms: number) {
  return ms <= 250 ? "fast" : ms <= 750 ? "fair" : "slow";
}

export function deliveryGrade(bytesPerSecond: number, required?: number) {
  if (!required) return;
  // Match the conservative HLS.js ABR bandwidth factors for a single sample.
  const result = streamDelivery(bytesPerSecond, required, 0.95, 0.7);
  return result === "healthy" ? "fast" : result === "limited" ? "slow" : "fair";
}
