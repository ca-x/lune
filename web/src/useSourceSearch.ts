import { useEffect, useState } from "react";
import { client, message, query, type Film, type Session } from "./api";

import { fetchCatalogPage, useEnabledSourceKeys, usePlugins } from "./plugins";
import { text } from "./preferences";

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
  const { list, user, configVersion } = usePlugins();
  const sources = useEnabledSourceKeys("playback");
  const scope = sources && JSON.stringify(Array.from(sources).sort());
  const key = ["source-search", user, configVersion, term, fluid, scope] as const;
  const id = JSON.stringify(key);
  const [attempt, retry] = useState(0);
  const [view, render] = useState<{ id: string; progress: Progress }>();
  const snapshot = client.getQueryData<Progress>(key);
  useEffect(() => {
    if (!term.trim() || !scope) return;
    const allowed = new Set<string>(JSON.parse(scope));
    if (!allowed.size) return;
    const queryKey = ["source-search", user, configVersion, term, fluid, scope];
    const params = { q: term, expectedUser: user, expectedConfigVersion: configVersion };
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
      if (patch.results)
        patch.results = patch.results.filter((row) => allowed.has(row.source));
      progress = { ...progress, ...patch };
      client.setQueryData(queryKey, progress);
      render({ id, progress });
    }
    const deadline = window.setTimeout(() => {
      update({
        finished: true,
        error: text(
          "搜索超时，已保留收到的结果。",
          "Search timed out. Results received so far are available.",
        ),
      });
      active = false;
      controller.abort();
      stream?.close();
    }, 30_000);
    update({});
    async function basic() {
      try {
        const data = await fetchCatalogPage<{ results: Film[]; failedSources?: string[] }>(
          query("/api/search", params), controller.signal, user, configVersion,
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
      } finally {
        window.clearTimeout(deadline);
      }
    }
    if (fluid && typeof EventSource !== "undefined") {
      stream = new EventSource(query("/api/search/ws", params));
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
          window.clearTimeout(deadline);
          stream?.close();
          update({
            finished: true,
            results: progress.results.filter((f) => arrived.has(f.source)),
          });
        }
      };
      stream.onerror = () => {
        stream?.close();
        if (active && !progress.finished) void basic();
      };
    } else void basic();
    return () => {
      window.clearTimeout(deadline);
      active = false;
      controller.abort();
      stream?.close();
    };
  }, [id, user, configVersion, term, fluid, scope, attempt]);
  if (list.isError)
    return {
      progress: { ...empty, finished: true, error: message(list.error) },
      retry: () => void list.refetch(),
    };
  return {
    progress:
      sources?.size === 0
        ? { ...empty, finished: true }
        : view?.id === id
          ? view.progress
          : (snapshot ?? empty),
    retry: () => retry((n) => n + 1),
  };
}
