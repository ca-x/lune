import { useSyncExternalStore } from "react";
const key = "lune.parallelSources";
const notification = "lune-parallel-sources";
function read() {
  try {
    return localStorage.getItem(key) === "true";
  } catch {
    return false;
  }
}
function subscribe(change: () => void) {
  const storage = (e: StorageEvent) => {
    if (e.key === key || !e.key) change();
  };
  window.addEventListener("storage", storage);
  window.addEventListener(notification, change);
  return () => {
    window.removeEventListener("storage", storage);
    window.removeEventListener(notification, change);
  };
}
export function useParallelSources() {
  return useSyncExternalStore(subscribe, read);
}
export function setParallelSources(enabled: boolean) {
  try {
    localStorage.setItem(key, String(enabled));
  } catch {
    return;
  }
  window.dispatchEvent(new Event(notification));
}
