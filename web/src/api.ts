import { localizedError } from "./messages";
import { text } from "./preferences";
import { QueryClient, useQuery } from "@tanstack/react-query";
import { clearVideoTasks } from "./player-tools/videoDownloadTasks";

export type Source = { key: string; name: string; providerPlugin?: string };
export type Site = {
  providerRoutes?: Partial<import("./providerRoutes").SiteRoutes>;
  viewDefaults?: Partial<import("./viewPreferences").ViewModes>;
  SiteName?: string;
  Version?: string;
  Announcement?: string;
  AllowRegister?: boolean;
  SetupPending?: boolean;
  RequireInviteCode?: boolean;
  requireInviteCode?: boolean;
  FluidSearch?: boolean;
  EpisodeWatchedPercent?: number;
  DiscoveryDirectSearch?: boolean;
  videoCache?: { playbackEligible: boolean; autoCache: boolean; taskLimit: number | null };
  custom_category?: Array<{ name: string; type: string; query: string }>;
};
export type Session = { username: string; admin: boolean; role: string; needsLocalPassword?: boolean };
export type Film = {
  id: string;
  douban_id?: string | number;
  title: string;
  poster: string;
  poster_source?: string;
  source: string;
  source_name: string;
  year?: string;
  type_name?: string;
  remarks?: string;
  desc?: string;
  actors?: string;
  directors?: string;
  area?: string;
  language?: string;
  spotlight?: boolean;
  episodes?: string[];
  episodes_titles?: string[];
  playback_urls?: string[];
  verified_mirror_urls?: (string | null)[];
};
export type Saved = {
  revision?: string;
  title: string;
  cover: string;
  cover_source?: string;
  poster?: string;
  source_name: string;
  year: string;
  save_time: number;
  index?: number;
  episode_label?: string;
  play_time?: number;
  total_time?: number;
  total_episodes: number;
  search_title?: string;
};
export type Collection = Record<string, Saved>;
export const watchHistoryPath = "/api/playrecords?history=true";
export type Listing = {
  items: Film[];
  source: Source;
  meta: { page: number; pagecount: number };
};
export class ApiError extends Error {
  constructor(
    message: string,
    readonly status: number,
  ) {
    super(message);
  }
}
export const client = new QueryClient({
  defaultOptions: {
    queries: {
      staleTime: 60_000,
      gcTime: 10 * 60_000,
      retry: (count, error) =>
        count < 1 && (!(error instanceof ApiError) || error.status >= 500),
      refetchOnWindowFocus: false,
    },
  },
});
export function clearAuthenticatedSession() {
  // Keep the live session query attached to the app while notifying its observers.
  clearVideoTasks();
  void client.cancelQueries();
  client.setQueryData(["/api/session"], null);
  client.removeQueries({ predicate: q => q.queryKey[0] !== "/api/session" });
  client.getMutationCache().clear();
}
export function query(
  path: string,
  values: Record<string, string | number | undefined>,
) {
  const params = new URLSearchParams();
  for (const [key, value] of Object.entries(values))
    if (value !== undefined && value !== "") params.set(key, String(value));
  return params.size ? `${path}?${params}` : path;
}
function isProviderRequest(url: string) {
  return /^\/api\/(?:(?:douban|bangumi)(?:[/?]|$)|(?:parental-control\/movies|nas\/items\/[^/]+\/metadata)(?:[?]|$))/.test(url);
}
export async function api<T>(
  url: string,
  options: RequestInit = {},
): Promise<T> {
  const session = client.getQueryData<Session>(["/api/session"]);
  const res = await fetch(url, {
    ...options,
    credentials: "same-origin",
    headers: {
      ...(options.body && !(options.body instanceof FormData) ? { "Content-Type": "application/json" } : {}),
      ...options.headers,
    },
  });
  if (!res.ok) {
    const data = await res.json().catch(() => ({}));
    if (
      res.status === 401 &&
      !(isProviderRequest(url) && data?.error === "Provider returned HTTP 401") &&
      !options.signal?.aborted &&
      session && session === client.getQueryData<Session>(["/api/session"]) &&
      !url.startsWith("/api/login")
    ) {
      clearAuthenticatedSession();
    }
    const detail =
      url === "/api/login" && res.status === 401
        ? "用户名或密码无效"
        : data?.error ||
          data?.message ||
          `${text("请求失败", "Request failed")} (${res.status})`;
    throw new ApiError(detail, res.status);
  }
  if (res.status === 204) return undefined as T;
  return res.json();
}
export function post<T = unknown>(url: string, data: unknown) {
  return api<T>(url, { method: "POST", body: JSON.stringify(data) });
}
export type MediaVersion = { record: Saved | null; revision: string };
export function versionPath(collection: string, key: string) {
  return query(collection, { key, versioned: "true" });
}
export async function deleteMedia(collection: string, key: string, episode?: number) {
  const operationId = Array.from(
    crypto.getRandomValues(new Uint32Array(4)),
    (value) => value.toString(16).padStart(8, "0"),
  ).join("");
  const expectedUser = client.getQueryData<Session>(["/api/session"])?.username;
  await api(query(collection, { key, episode, operationId, expectedUser }), {
    method: "DELETE",
  });
  await client.invalidateQueries({ queryKey: [versionPath(collection, key)] });
}
export function useApi<T>(url: string, enabled = true) {
  return useQuery({
    queryKey: [url],
    enabled,
    queryFn: ({ signal }) => api<T>(url, { signal }),
  });
}
export function safeMedia(value?: string) {
  try {
    const url = new URL(value || "", location.origin);
    if (value && ["http:", "https:"].includes(url.protocol)) return url.href;
  } catch {
    /* Invalid upstream URL. */
  }
  return "";
}
export function filmLink(film: Pick<Film, "id" | "source">) {
  return query("/play", { source: film.source, id: film.id });
}
export function savedFilms(data?: Collection): Film[] {
  return Object.entries(data || {})
    .sort((a, b) => b[1].save_time - a[1].save_time)
    .map(([key, record]) => savedFilm(key, record));
}
export function savedFilm(key: string, record: Saved): Film {
  const sep = key.indexOf("+");
  return {
    source: key.slice(0, sep),
    id: key.slice(sep + 1),
    source_name: record.source_name,
    title: record.title,
    poster: record.cover || record.poster || "",
    poster_source: record.cover_source,
    year: record.year,
    remarks: record.index
      ? text(`第 ${record.index} 集`, `Episode ${record.index}`)
      : undefined,
  };
}
export function message(error: unknown) {
  if (error instanceof ApiError) return localizedError(error.message, error.status);
  if (error instanceof SyntaxError) return localizedError("Invalid server response");
  if (error instanceof Error && !(error instanceof TypeError)) {
    if (error.name === "AbortError") return localizedError("Request cancelled");
    if (error.name === "TimeoutError") return localizedError("", 408);
    return localizedError(error.message);
  }
  return localizedError("Failed to fetch");
}
