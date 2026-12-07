import { useSyncExternalStore } from "react";
import type { Progress } from "./offline";

export type VideoTask = {
  id: string;
  account: string;
  filename: string;
  status: "queued" | "preparing" | "saving" | "finishing" | "done" | "cancelled" | "failed";
  progress?: Progress;
  total?: number;
  error?: string;
  episode?: number;
  title?: string;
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
  requestsController.get(task.id)?.abort();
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
  meta: { episode?: number; title?: string } = {},
) {
  const key = JSON.stringify([account, id]);
  if (requests.has(key)) return;
  const request = new AbortController();
  const { signal } = request;
  requests.set(key, request);
  const task: VideoTask = { account, id, filename, status: "saving", total, ...meta };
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

export type VideoTaskRequest = {
  episode: number;
  filename: string;
  total?: number;
  run: (signal: AbortSignal, update: (progress: Progress) => void, finishing: () => void) => Promise<void>;
  prepare?: (signal: AbortSignal) => Promise<{ plan: unknown; total?: number }>;
};

const queues = new Map<string, Set<number>>();
const wakeups = new Map<string, () => void>();
const requestsController = new Map<string, AbortController>();

function keyOf(account: string, title: string, episode: number) {
  return JSON.stringify([account, title, episode]);
}

function wake(queueKey: string) {
  wakeups.get(queueKey)?.();
  wakeups.delete(queueKey);
}

export function queueVideoTasks(
  account: string,
  title: string,
  requests: VideoTaskRequest[],
) {
  const queueKey = `${account}\u0000${title}`;
  if (queues.has(queueKey)) return;
  const pending = new Set(requests.map((item) => item.episode));
  queues.set(queueKey, pending);
  let active = false;
  void (async () => {
    for (const request of requests) {
      if (!pending.has(request.episode)) continue;
      const id = keyOf(account, title, request.episode);
      const queued: VideoTask = {
        account, id, filename: request.filename, status: "queued", total: request.total,
        episode: request.episode, title,
      };
      commit([queued, ...tasks.filter((task) => task.id !== id || task.account !== account)]);
      while (active && pending.has(request.episode)) {
        await new Promise<void>((resolve) => { wakeups.set(queueKey, resolve); });
      }
      if (!pending.has(request.episode)) continue;
      active = true;
      const requestController = new AbortController();
      requestsController.set(id, requestController);
      update(queued, { status: "preparing" });
      try {
        const prepared = await request.prepare?.(requestController.signal);
        if (!requestController.signal.aborted && pending.has(request.episode)) {
          await startVideoTask(account, id, request.filename, prepared?.total ?? request.total, request.run, {
            episode: request.episode, title,
          });
        }
      } catch (error) {
        const code = error instanceof Error && exportErrors.has(error.message) ? error.message : "disk";
        commit(tasks.map((task) => task.id === id && task.account === account
          ? { ...task, status: "failed", error: code }
          : task));
      } finally {
        requestsController.delete(id);
        active = false;
        wake(queueKey);
      }
    }
    queues.delete(queueKey);
  })();
}

export function cancelQueuedVideoTasks(account: string, title: string, episodes?: number[]) {
  const queueKey = `${account}\u0000${title}`;
  const pending = queues.get(queueKey);
  if (!pending) return;
  for (const episode of episodes ?? [...pending]) {
    pending.delete(episode);
    const task = tasks.find((item) =>
      item.id === keyOf(account, title, episode) && item.account === account &&
      (item.status === "queued" || item.status === "saving" || item.status === "finishing"));
    if (task) {
      cancelVideoTask(task);
    }
  }
  if (!pending.size) queues.delete(queueKey);
  wake(queueKey);
}
