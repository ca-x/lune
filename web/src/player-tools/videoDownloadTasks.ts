import { useSyncExternalStore } from "react";
import type { Progress } from "./offline";

export type VideoTask = {
  id: string;
  account: string;
  filename: string;
  status: "saving" | "finishing" | "done" | "cancelled" | "failed";
  progress?: Progress;
  total?: number;
  error?: string;
};

let tasks: VideoTask[] = [];
const requests = new Map<string, AbortController>();
const listeners = new Set<() => void>();

function subscribe(notify: () => void) {
  listeners.add(notify);
  return () => { listeners.delete(notify); };
}

export function useVideoTasks(account: string) {
  const snapshot = useSyncExternalStore(subscribe, () => tasks);
  return snapshot.filter((task) => task.account === account);
}

function commit(next: VideoTask[]) {
  tasks = next;
  for (const notify of listeners) notify();
}

function update(previous: VideoTask, changes: Partial<VideoTask>) {
  commit(tasks.map((task) => task.id === previous.id && task.account === previous.account ? { ...task, ...changes } : task));
}

export function cancelVideoTask(task: VideoTask) {
  requests.get(JSON.stringify([task.account, task.id]))?.abort();
}

export function removeVideoTask(removed: VideoTask) {
  if (removed.status === "saving" || removed.status === "finishing") return;
  commit(tasks.filter((task) => task.id !== removed.id || task.account !== removed.account));
}

export function clearVideoTasks() {
  for (const request of requests.values()) request.abort();
  commit([]);
}

const exportErrors = new Set(["access", "network", "range", "format", "live", "tracks", "protected", "large", "disk", "join"]);

export async function startVideoTask(
  account: string,
  id: string,
  filename: string,
  total: number | undefined,
  run: (signal: AbortSignal, update: (progress: Progress) => void, finishing: () => void) => Promise<void>,
) {
  const key = JSON.stringify([account, id]);
  if (requests.has(key)) return;
  const request = new AbortController();
  const { signal } = request;
  requests.set(key, request);
  const task: VideoTask = { account, id, filename, status: "saving", total };
  commit([task, ...tasks.filter((entry) => entry.id !== id || entry.account !== account)]);
  try {
    await run(signal, (progress) => {
      if (!signal.aborted) update(task, { progress });
    }, () => update(task, { status: "finishing" }));
    if (!signal.aborted) update(task, { status: "done" });
  } catch (error) {
    if (signal.aborted || error instanceof DOMException && error.name === "AbortError") {
      update(task, { status: "cancelled" });
    } else {
      const code = error instanceof Error && exportErrors.has(error.message) ? error.message : "disk";
      update(task, { status: "failed", error: code });
    }
  } finally {
    requests.delete(key);
  }
}
