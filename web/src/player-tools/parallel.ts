import { useSyncExternalStore } from "react";

const parallelKey = "lune.parallelSources";
const mirrorPrefix = "lune.segmentMirrors:";
const defaultMirrorPrefix = "lune.defaultSegmentMirrors:";
const notification = "lune-source-preferences";
const temporary = new Map<string, boolean | undefined>();

function read(key: string) {
  if (temporary.has(key)) return temporary.get(key);
  try {
    const value = localStorage.getItem(key);
    if (value === "true" || value === "false") return value === "true";
  } catch {
    return undefined;
  }
}

function subscribe(change: () => void) {
  const storage = (e: StorageEvent) => {
    if (e.key === parallelKey || !e.key ||
        e.key.startsWith(mirrorPrefix) || e.key.startsWith(defaultMirrorPrefix)) change();
  };
  window.addEventListener("storage", storage);
  window.addEventListener(notification, change);
  return () => {
    window.removeEventListener("storage", storage);
    window.removeEventListener(notification, change);
  };
}

function useChoice(key: string) {
  return useSyncExternalStore(subscribe, () => read(key));
}

function write(key: string, enabled?: boolean) {
  try {
    if (enabled === undefined) localStorage.removeItem(key);
    else localStorage.setItem(key, String(enabled));
    temporary.delete(key);
  } catch {
    temporary.set(key, enabled);
  }
  window.dispatchEvent(new Event(notification));
}

export function useParallelSources() {
  return useChoice(parallelKey) ?? false;
}
export function setParallelSources(enabled: boolean) {
  write(parallelKey, enabled);
}

export function useDefaultSegmentMirrors(user: string) {
  return useChoice(defaultMirrorPrefix + JSON.stringify(user)) ?? false;
}
export function setDefaultSegmentMirrors(user: string, enabled: boolean) {
  write(defaultMirrorPrefix + JSON.stringify(user), enabled);
}
export function useEpisodeMirror(user: string, source: string, id: string, episode: number) {
  const key = mirrorPrefix + JSON.stringify([user, source, id, episode]);
  const choice = useChoice(key);
  const defaultEnabled = useDefaultSegmentMirrors(user);
  return {
    enabled: choice ?? defaultEnabled,
    setEnabled: (enabled: boolean) => write(key, enabled),
    reset: choice === undefined ? undefined : () => write(key),
  };
}
