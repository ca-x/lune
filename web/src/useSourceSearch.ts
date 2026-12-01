import { useEffect, useState } from "react";
import { api, client, message, query, type Film, type Session } from "./api";

type Progress = {
  results: Film[];
  finished: boolean;
  failures: number;
  done: number;
  total: number;
  error?: string;
};
const empty: Progress = {
  results: [],
  finished: false,
  failures: 0,
  done: 0,
  total: 0,
};

function mergeResults(previous: Film[], incoming: Film[]) {
  const rows = new Map(previous.map((f) => [`${f.source}+${f.id}`, f]));
  for (const f of incoming) rows.set(`${f.source}+${f.id}`, f);
  return Array.from(rows.values());
}

export function useSourceSearch(term: string, fluid: boolean) {
  const user = client.getQueryData<Session>(["/api/session"])?.username;
  const key = ["source-search", user, term, fluid] as const;
  const id = JSON.stringify(key);
  const [attempt, retry] = useState(0);
  const [view, render] = useState<{ id: string; progress: Progress }>();
  const snapshot = client.getQueryData<Progress>(key);
  useEffect(() => {
    if (!term.trim()) return;
    const queryKey = ["source-search", user, term, fluid];
    const cached = client.getQueryState<Progress>(queryKey);
    if (
      attempt === 0 &&
      cached?.data?.finished &&
      !cached.data.error &&
      !cached.data.failures &&
      Date.now() - cached.dataUpdatedAt < 60_000
    ) {
      render({ id, progress: cached.data });
      return;
    }
    let active = true;
    let progress: Progress = { ...empty, results: cached?.data?.results ?? [] };
    const arrived = new Set<string>();
    const controller = new AbortController();
    let stream: EventSource | undefined;
    function update(patch: Partial<Progress>) {
      if (
        !active ||
        client.getQueryData<Session>(["/api/session"])?.username !== user
      )
        return;
      progress = { ...progress, ...patch };
      client.setQueryData(queryKey, progress);
      render({ id, progress });
    }
    update({});
    async function basic() {
      try {
        const data = await api<{ results: Film[]; failedSources?: string[] }>(
          query("/api/search", { q: term }),
          { signal: controller.signal },
        );
        const failed = new Set(data.failedSources);
        update({
          results: mergeResults(
            progress.results.filter((row) => failed.has(row.source)),
            data.results,
          ),
          finished: true,
          failures: failed.size,
        });
      } catch (error) {
        if (active) update({ finished: true, error: message(error) });
      }
    }
    if (fluid && typeof EventSource !== "undefined") {
      stream = new EventSource(query("/api/search/ws", { q: term }));
      stream.onmessage = ({ data }) => {
        if (!active) return;
        let event;
        try {
          event = JSON.parse(data);
        } catch {
          return;
        }
        if (event.type === "start") update({ total: event.totalSources || 0 });
        if (event.type === "source_result") {
          arrived.add(event.source);
          update({
            done: event.completedSources,
            results: mergeResults(
              progress.results.filter((f) => f.source !== event.source),
              event.results || [],
            ),
          });
        }
        if (event.type === "source_error") {
          arrived.add(event.source);
          update({
            done: event.completedSources,
            failures: progress.failures + 1,
          });
        }
        if (event.type === "complete") {
          stream?.close();
          update({
            finished: true,
            results: progress.results.filter((f) => arrived.has(f.source)),
          });
        }
      };
      stream.onerror = () => {
        stream?.close();
        if (active) void basic();
      };
    } else void basic();
    return () => {
      active = false;
      controller.abort();
      stream?.close();
    };
  }, [id, user, term, fluid, attempt]);
  return {
    progress: view?.id === id ? view.progress : (snapshot ?? empty),
    retry: () => retry((n) => n + 1),
  };
}
