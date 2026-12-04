import { useState } from "react";
import { useQueries } from "@tanstack/react-query";
import { Link } from "react-router-dom";
import {
  query,
  type Film,
  type Listing,
  type Source,
} from "./api";
import { fetchCatalogPage, usePlugins } from "./plugins";
import { useTabListLimit } from "./TabProgress";
import { Button, Poster } from "./ui";
import { useText } from "./preferences";

// Keep browsing a long subscription from filling the browser's request queue.
function requestPool() {
  const waiting: Array<() => void> = [];
  let available = 6;
  return async function run<T>(
    signal: AbortSignal,
    fetchPage: () => Promise<T>,
  ) {
    if (available) available--;
    else await new Promise<void>((resume) => waiting.push(resume));
    try {
      signal.throwIfAborted();
      return await fetchPage();
    } finally {
      const next = waiting.shift();
      if (next) next();
      else available++;
    }
  };
}

export function useCatalogPages(
  sources: Source[],
  page: number,
  category: string,
  term: string,
  search = false,
  order: "arrival" | "source" = "arrival",
  child?: { mediaType: string; revision: string },
) {
  const [run] = useState(requestPool);
  const { user, configVersion } = usePlugins();
  const pages = useQueries({
    queries: sources.map((s) => {
      const scope = { expectedUser: user, expectedConfigVersion: configVersion };
      const url = search
        ? query("/api/search", { q: term, source: s.key, ...scope })
        : query(
            term ? "/api/source-browser/search" : "/api/source-browser/list",
            {
              source: s.key,
              page,
              ...(term ? { q: term } : { type_id: category }),
              mediaType: child?.mediaType,
              ...scope,
            },
          );
      return {
        queryKey: ["catalog-page", user, configVersion, url, child?.revision],
        retry: false,
        queryFn: ({ signal }: { signal: AbortSignal }) =>
          run(signal, async () => {
            if (search) {
              const body = await fetchCatalogPage<{ results: Film[] }>(url, signal, user, configVersion);
              return { films: body.results, pageCount: 1 };
            }
            const { items, meta } = await fetchCatalogPage<Listing>(url, signal, user, configVersion);
            return {
              films:
                page > meta.pagecount && page > 1
                  ? []
                  : items.map((film) => ({
                      ...film,
                      source: s.key,
                      source_name: s.name,
                    })),
              pageCount: meta.pagecount,
            };
          }),
      };
    }),
  });
  const inSourceOrder = order === "source";
  // Publish the settled prefix so a late earlier source cannot displace cards already shown.
  const firstUnresolved = inSourceOrder
    ? pages.findIndex((page) => page.isPending && !page.isFetched)
    : -1;
  const completed = (firstUnresolved < 0 ? pages : pages.slice(0, firstUnresolved))
    .filter((page) => page.data);
  if (!inSourceOrder) completed.sort((a, b) => a.dataUpdatedAt - b.dataUpdatedAt);
  const pending = pages.filter((page) => inSourceOrder
    ? page.isPending && (!page.isFetched || completed.length === 0)
    : page.isFetching || page.isPending,
  ).length;
  const failures = pages.filter((p) => p.isError);
  const reportedCount = pages.reduce<number | undefined>(
    (max, { data }) => data ? Math.max(max ?? 1, data.pageCount) : max,
    undefined,
  );
  return {
    films: completed.flatMap((p) => p.data!.films),
    pageCount: reportedCount ?? 1,
    pageCountKnown: reportedCount !== undefined,
    pageCountFinal: pages.length > 0 && pages.every((result) => result.isSuccess && result.fetchStatus === "idle"),
    done: pages.length - pending,
    total: pages.length,
    pending: pending > 0,
    initialPending: inSourceOrder ? pending > 0 : pages.some((page) => page.isPending),
    failures: failures.length,
    retry: () => {
      for (const item of failures) void item.refetch();
    },
  };
}

type Candidate = Pick<Film, "id" | "title" | "source" | "source_name" | "year">;
export type TitleGroup = Film & { candidates: Candidate[] };
const releaseYear = (film: Film) => film.year?.match(/\d{4}/u)?.[0];
export function titleLink(film: Film) {
  return query("/play", { title: film.title.trim(), year: releaseYear(film) });
}
function catalogPlayback(film: TitleGroup) {
  const title = film.title.trim();
  return {
    to: query("/play", { source: film.source, id: film.id, title, year: releaseYear(film) }),
    state: {
      fromCatalog: true,
      resolvedSource: { ...film.candidates[0], title },
    },
  };
}
export function groupTitles(films: Film[]): TitleGroup[] {
  const groups = new Map<string, TitleGroup>();
  for (const f of films) {
    const year = releaseYear(f);
    const title = f.title
      .normalize("NFKC")
      .trim()
      .replace(/\s+/gu, " ")
      .toLowerCase();
    const key = JSON.stringify([title, year]);
    const candidate = {
      source: f.source,
      id: f.id,
      source_name: f.source_name,
      title: f.title,
      year,
    };
    const group = groups.get(key);
    if (group) {
      if (!group.candidates.some((c) => c.source === f.source && c.id === f.id))
        group.candidates.push(candidate);
      if (!group.poster && f.poster) {
        group.poster = f.poster;
        group.poster_source = f.poster_source || f.source;
      }
    } else groups.set(key, { ...f, year, candidates: [candidate] });
  }
  return Array.from(groups.values());
}
export function AggregateGrid({
  films,
  searchFrom,
  initialLimit = 48,
  fromCatalog = false,
}: {
  films: TitleGroup[];
  searchFrom?: string;
  initialLimit?: number;
  fromCatalog?: boolean;
}) {
  const [limit, setLimit] = useTabListLimit(48),
    t = useText();
  const visible = Math.max(initialLimit, limit);
  return (
    <>
      <div className="poster-grid">
        {films.slice(0, visible).map((film) => {
          const count = new Set(film.candidates.map((c) => c.source)).size;
          const href = titleLink(film);
          const playback = fromCatalog ? catalogPlayback(film) : { to: href, state: undefined };
          return (
            <Link
              className="film-card"
              key={href}
              to={playback.to}
              state={{
                ...playback.state,
                candidates: film.candidates,
                searchFrom,
                autoplay: true,
              }}
            >
              <Poster film={film} />
              <strong>{film.title}</strong>
              <small>
                {[
                  film.year,
                  film.remarks || film.type_name,
                  count === 1
                    ? film.source_name
                    : t(`${count} 个片源`, `${count} sources`),
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </small>
            </Link>
          );
        })}
      </div>
      {films.length > visible && (
        <div className="pagination">
          <Button className="secondary" onPress={() => setLimit(visible + 48)}>
            {t("显示更多", "Show more")} ({Math.min(48, films.length - visible)}
            )
          </Button>
        </div>
      )}
    </>
  );
}

export function SourceNotice({
  failures,
  retry,
}: {
  failures: number;
  retry: () => void;
}) {
  const t = useText();
  if (!failures) return null;
  return (
    <div className="search-status aggregate-notice">
      <span role="status">
        {t(
          `${failures} 个片源暂时不可用`,
          `${failures} ${failures === 1 ? "source" : "sources"} unavailable`,
        )}
      </span>
      <button className="text-action" onClick={retry}>
        {t("重试", "Retry")}
      </button>
    </div>
  );
}
