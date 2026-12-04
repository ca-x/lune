import { useSyncExternalStore } from "react";
import { streamStrategy, type StreamStrategy } from "./streamPolicy";

const parallelKey = "lune.parallelSources";
const mirrorPrefix = "lune.segmentMirrors:";
const defaultMirrorPrefix = "lune.defaultSegmentMirrors:";
const strategyPrefix = "lune.streamStrategy:";
const notification = "lune-source-preferences";
const temporary = new Map<string, string | undefined>();

function read(key: string) {
  if (temporary.has(key)) return temporary.get(key);
  try {
    return localStorage.getItem(key) ?? undefined;
  } catch {
    return undefined;
  }
}

function subscribe(change: () => void) {
  const storage = (e: StorageEvent) => {
    if (e.key === parallelKey || !e.key ||
        e.key.startsWith(mirrorPrefix) || e.key.startsWith(defaultMirrorPrefix) ||
        e.key.startsWith(strategyPrefix)) change();
  };
  window.addEventListener("storage", storage);
  window.addEventListener(notification, change);
  return () => {
    window.removeEventListener("storage", storage);
    window.removeEventListener(notification, change);
  };
}

function useChoice(key: string) {
  const value = useSyncExternalStore(subscribe, () => read(key));
  if (value === "true" || value === "false") return value === "true";
}

function write(key: string, value?: string) {
  try {
    if (value === undefined) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
    temporary.delete(key);
  } catch {
    temporary.set(key, value);
  }
  window.dispatchEvent(new Event(notification));
}

export function useParallelSources() {
  return useChoice(parallelKey) ?? false;
}
export function setParallelSources(enabled: boolean) {
  write(parallelKey, String(enabled));
}

export function useStreamStrategy(user: string) {
  const key = strategyPrefix + JSON.stringify(user);
  return streamStrategy(useSyncExternalStore(subscribe, () => read(key)));
}
export function setStreamStrategy(user: string, value: StreamStrategy) {
  write(strategyPrefix + JSON.stringify(user), value);
}
export function useDefaultSegmentMirrors(user: string) {
  return useChoice(defaultMirrorPrefix + JSON.stringify(user)) ?? false;
}
export function setDefaultSegmentMirrors(user: string, enabled: boolean) {
  write(defaultMirrorPrefix + JSON.stringify(user), String(enabled));
}
export function useEpisodeMirror(user: string, source: string, id: string, episode: number) {
  const key = mirrorPrefix + JSON.stringify([user, source, id, episode]);
  const choice = useChoice(key);
  const defaultEnabled = useDefaultSegmentMirrors(user);
  return {
    enabled: choice ?? defaultEnabled,
    setEnabled: (enabled: boolean) => write(key, String(enabled)),
    reset: choice === undefined ? undefined : () => write(key),
  };
}
