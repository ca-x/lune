import {
  createContext,
  createElement,
  useContext,
  useEffect,
  useMemo,
  type ReactNode,
} from "react";
import { useQuery, type QueryKey } from "@tanstack/react-query";
import { api, ApiError, client, query, type Session, type Source } from "./api";
import { isChangedDownloadAccount, recordDownloadAccountChange } from "./downloadAccount";

export type PluginKind = "playback" | "metadata" | "iptv" | "tool" | "appearance";
export type Plugin = {
  id: string;
  page?: string;
  kind: PluginKind;
  name?: string;
  downloadManager?: boolean;
  providerPlugin?: string;
  adult?: boolean;
  enabled: boolean;
};
type Catalog = { plugins: Plugin[]; configVersion?: string; checkingCmsAccess?: boolean };
type Change = Pick<Plugin, "id" | "enabled">;
type SourceKind = "playback" | "iptv" | "emby";
export function playbackSourceType(id: string) {
  if (id.startsWith("cms:content-source:")) return "小果视频源";
  if (id.startsWith("cms:")) return "CMS";
  if (id.startsWith("emby:")) return "Emby";
  if (id.startsWith("iptv:")) return "IPTV";
}
const endpoint = "/api/plugins";
const syncKey = "lune.plugins.changed";
const listKey = (user: string) => [endpoint, user];
const activeUser = () =>
  client.getQueryData<Session>(["/api/session"])?.username;
const channel =
  typeof BroadcastChannel !== "undefined"
    ? new BroadcastChannel(syncKey)
    : undefined;

function related(key: QueryKey, id: string, user: string) {
  const [group, second, third] = key;
  if (typeof group !== "string") return false;
  if (id === "content-source") return group === "/api/plugins/content-source" && second === user;
  if (id === "remote-backup") return group === "/api/admin/remote-backups" && second === user;
  if (id === "qbittorrent") return second === user && (group === "download-providers" || group === "download-instances");
  if (id === "openlist") return second === user && ["download-providers", "file-library", "openlist-settings"].includes(group);
  if (id === "dropbox" || id === "pan123") return group === "file-library" && second === user && third === id;
  if (id === "hls-ad-filter" || id === "hls-ad-fingerprint") return second === user && group === "video-cache";
  if (id === "server-video-download") return second === user && (group === "server-video-downloads" || group === "video-cache");
  if (id === "resource-search") return second === user && (group === "resource-search" || (group === "download-providers" && third === "resource-search"));
  if (id === "magnet-player") return second === user && group === "magnet-player";
  if (id === "nas-library") return second === user && (group === "nas-library" ||
    (group === "provider-catalogue" && (key.includes("nas-metadata") || key.includes("nas-detail"))));
  if (id === "douban-catalog") return (
    (group === "provider-catalogue" && second === user && third === "douban") ||
    (group === "/api/home/douban" && second === user) ||
    (group === "nas-library" && second === user && third === "items")
  );
  if (id.startsWith("cms:")) {
    if (
      [
        "source-search",
        "viewed-search-titles",
        "search-return",
      ].includes(group)
    )
      return true;
    const path = group === "catalog-page" ? key[3] :
      group === "discovery" || group === "integrations" ? second : group;
    if (typeof path !== "string" || !path.startsWith("/api/")) return false;
    const { pathname, searchParams } = new URL(path, location.origin);
    if (["/api/sources", "/api/tracking", "/api/source-test/sources", "/api/source-weights",
      "/api/discovery/providers", "/api/shortdrama/list", "/api/shortdrama/search",
      "/api/tvbox/status"].includes(pathname)) return true;
    if (!/^\/api\/(?:detail|search|source-browser|source-test|tvbox\/search)(?:\/|$)/.test(pathname)) return false;
    const source = searchParams.get("source");
    return source === null || source === id.slice(4);
  }
  if (id.startsWith("iptv:"))
    return (
      group === "/api/live/sources" ||
      (group.startsWith("/api/live/") &&
        new URL(group, location.origin).searchParams.get("source") ===
          id.slice(5))
    );
  if (id.startsWith("emby:"))
    return (
      group === "integrations" &&
      typeof second === "string" &&
      second.startsWith("/api/emby/")
    );
  if (id === "smart-source") return group.includes("smart-source");
  return false; // ProviderRouteSettings owns its provider-specific queries.
}

function applyChange(user: string, change: Change, local: boolean) {
  if (activeUser() !== user) return;
  const queryKey = listKey(user);
  const contentIds = change.id === "content-source" ? (client.getQueryData<Catalog>(queryKey)?.plugins ?? []).filter(p => p.id.startsWith("cms:content-source:")).map(p => p.id) : [];
  void client.cancelQueries({ queryKey }, { revert: false });
  // A remote enable is verified against the server before it grants access.
  if (local || !change.enabled)
    client.setQueryData<Catalog>(
      queryKey,
      (previous) =>
        previous && {
          ...previous,
          plugins: previous.plugins.map((p) =>
            p.id === change.id || (!change.enabled && contentIds.includes(p.id)) ? { ...p, enabled: change.enabled } : p,
          ),
        },
    );
  const predicate = (q: { queryKey: QueryKey }) =>
    related(q.queryKey, change.id, user) || contentIds.some(id => related(q.queryKey, id, user));
  if (change.id === "ai-recommend")
    void client.resetQueries({ queryKey: ["/api/discovery/providers", user] });
  if (["nas-library", "douban-catalog", "remote-backup", "qbittorrent", "resource-search", "magnet-player", "dropbox", "pan123"].includes(change.id)) {
    void client.cancelQueries({ predicate }, { revert: false });
    client.removeQueries({ predicate });
    if (change.id === "douban-catalog") void client.resetQueries({queryKey: ["/api/discovery/providers"]});
  } else if (change.id.startsWith("cms:") || change.id === "content-source") {
    // Invalidation leaves old rows visible while a refetch is pending or offline.
    client.removeQueries({ predicate: q => !q.getObserversCount() && predicate(q) });
    void client.resetQueries({ predicate });
  } else {
    void client.cancelQueries({ predicate });
    client.removeQueries({ predicate, type: "inactive" });
    void client.invalidateQueries({ predicate, refetchType: "none" });
  }
  // Tool plugins can add download providers, including ones absent from a prior discovery.
  if (client.getQueryData<Catalog>(queryKey)?.plugins.some(p => p.id === change.id && p.kind === "tool"))
    void client.invalidateQueries({ queryKey: ["download-providers", user] });
  void client.invalidateQueries({ queryKey });
}

function recheckCatalog() {
  const queryKey = [endpoint];
  void client.cancelQueries({ queryKey }, { revert: false });
  client.removeQueries({ queryKey, type: "inactive" });
  client.setQueriesData<Catalog>({ queryKey, type: "active" }, (previous) =>
    previous && { ...previous, checkingCmsAccess: true },
  );
  return client.invalidateQueries({ queryKey });
}

function broadcast(data: object) {
  if (channel) channel.postMessage(data);
  else
    try {
      localStorage.setItem(syncKey, JSON.stringify(data));
      localStorage.removeItem(syncKey);
    } catch {
      /* Optional when this browser disallows local storage. */
    }
}

export function refreshPluginCatalog() {
  const refreshed = recheckCatalog();
  broadcast({ catalog: true });
  return refreshed;
}

export async function fetchCatalogPage<T>(url: string, signal: AbortSignal, user: string, configVersion?: string) {
  try {
    return await api<T>(url, { signal, cache: "no-store" });
  } catch (error) {
    // A response under newer permissions must never populate this configuration's cache.
    if (error instanceof ApiError && error.status === 412 && configVersion) {
      const current = client.getQueryData<Catalog>(listKey(user));
      if (current?.configVersion === configVersion && !current.checkingCmsAccess) void recheckCatalog();
    }
    throw error;
  }
}

function useCatalog(user: string, child: boolean) {
  const list = useQuery({
    queryKey: child ? ["/api/sources", user, "child"] : listKey(user),
    queryFn: async ({ signal }): Promise<Catalog> => {
      if (!child) return fetchForUser<Catalog>(user, { signal });
      // The child player needs CMS permissions, which the basic sources API already scopes.
      const sources = await api<Source[]>(query("/api/sources", { expectedUser: user }), { signal, cache: "no-store" });
      return { plugins: sources.map(({ key, name }) => ({ id: `cms:${key}`, name, kind: "playback", enabled: true })) };
    },
    refetchOnWindowFocus: true,
    networkMode: "always",
  });
  useEffect(() => {
    if (child) return;
    function receive(data: unknown) {
      if (!data || typeof data !== "object") return;
      if ("catalog" in data && data.catalog === true) {
        void recheckCatalog();
        return;
      }
      if (
        !("user" in data) ||
        data.user !== user ||
        !("id" in data) ||
        typeof data.id !== "string" ||
        !("enabled" in data) ||
        typeof data.enabled !== "boolean"
      )
        return;
      applyChange(user, { id: data.id, enabled: data.enabled }, false);
    }
    const onMessage = (event: MessageEvent) => receive(event.data);
    function storage(event: StorageEvent) {
      if (event.key !== syncKey || !event.newValue) return;
      try {
        receive(JSON.parse(event.newValue));
      } catch {
        /* Ignore malformed notifications. */
      }
    }
    channel?.addEventListener("message", onMessage);
    window.addEventListener("storage", storage);
    return () => {
      channel?.removeEventListener("message", onMessage);
      window.removeEventListener("storage", storage);
    };
  }, [user, child]);
  const catalog = list.isSuccess ? list.data.plugins : undefined;
  const checkingCmsAccess = list.isSuccess && list.data.checkingCmsAccess === true;
  const permissions = useMemo(() => {
    if (!catalog) return;
    const confirmed = checkingCmsAccess ? catalog.filter(({ id }) => !id.startsWith("cms:")) : catalog;
    const enabled = new Set(confirmed.filter((p) => p.enabled).map((p) => p.id));
    const rows = (prefix: string) =>
      confirmed.filter((p) => p.id.startsWith(prefix));
    const sourceGroup = (prefix: string) => {
      const plugins = rows(prefix);
      const sources: Source[] = plugins
        .filter((p) => p.enabled)
        .map((p) => ({
          key: p.id.slice(prefix.length),
          name: p.name || p.id.slice(prefix.length),
          providerPlugin: p.providerPlugin,
        }));
      return {
        sources,
        keys: new Set(sources.map((s) => s.key)),
        available: plugins.length,
      };
    };
    return {
      enabled,
      playback: sourceGroup("cms:"),
      iptv: sourceGroup("iptv:"),
      emby: sourceGroup("emby:"),
    };
  }, [catalog, checkingCmsAccess]);
  const configVersion = list.isSuccess && !checkingCmsAccess ? list.data.configVersion : undefined;
  return { list, permissions, user, configVersion, checkingCmsAccess };
}
const Context = createContext<ReturnType<typeof useCatalog> | null>(null);
export function PluginSettings({
  username,
  child = false,
  children,
}: {
  username: string;
  child?: boolean;
  children: ReactNode;
}) {
  const value = useCatalog(username, child);
  return createElement(Context.Provider, { value }, children);
}
export function usePlugins() {
  const context = useContext(Context);
  if (!context) throw new Error("Plugin settings are unavailable");
  return context;
}
export function usePluginEnabled(id: string): boolean | undefined {
  return useContext(Context)?.permissions?.enabled.has(id);
}
export function useEnabledSourceKeys(
  kind: SourceKind,
): ReadonlySet<string> | undefined {
  const context = useContext(Context);
  return kind === "playback" && context?.checkingCmsAccess ? undefined : context?.permissions?.[kind].keys;
}
export function usePluginSources(kind: SourceKind) {
  const { list, permissions, checkingCmsAccess } = usePlugins();
  const checking = kind === "playback" && checkingCmsAccess;
  return {
    data: permissions?.[kind].sources,
    available: permissions?.[kind].available || 0,
    isPending: list.isPending || checking,
    isSuccess: list.isSuccess && !checking,
    isError: list.isError,
    error: list.error,
    refetch: list.refetch,
  };
}

async function fetchForUser<T>(user: string, options: RequestInit) {
  try {
    return await api<T>(query(endpoint, { expectedUser: user }), options);
  } catch (error) {
    // Another tab may have replaced the shared cookie. Remount with fresh account data.
    if (
      error instanceof ApiError &&
      error.status === 409 &&
      activeUser() === user
    ) {
      if (/^\/(downloads|resources)\/?$/.test(location.pathname) && isChangedDownloadAccount(error)) {
        recordDownloadAccountChange(user);
      } else {
        location.reload();
      }
    }
    throw error;
  }
}
export async function setPluginEnabled(
  user: string,
  id: string,
  enabled: boolean,
) {
  let change: Change;
  try {
    change = await fetchForUser<Change>(user, {
      method: "PUT",
      body: JSON.stringify({ id, enabled }),
    });
  } catch (error) {
    // If a response was lost after commit, refresh before the viewer retries.
    if (activeUser() === user)
      void client.invalidateQueries({ queryKey: listKey(user) });
    throw error;
  }
  if (change.id !== id || change.enabled !== enabled) throw new SyntaxError();
  applyChange(user, change, true);
  broadcast({ user, ...change });
}
