import { skipToken, useQuery } from "@tanstack/react-query";
import { client, query, type Session } from "./api";
import { downloadApi } from "./DownloadAction";

export type ResourceEngine = { id: string; name: string; adult: boolean; available: boolean };
export type ResourceSearchSelection = {
  adultConfirmed: boolean;
  selectedEngines: string[];
  revision: string;
};
export type ResourceSearchConfig = ResourceSearchSelection & { engines: ResourceEngine[] };

const endpoint = "/api/resource-search/settings";
const settingsKey = (user: string) => [endpoint, user] as const;
export const resourceSearchKey = (user: string) => ["resource-search", user] as const;

type SettingsSync = { version: number; saving: string[] };
type SettingsChange = { user: string; attempt: string; saving: boolean };
const syncKey = (user: string) => ["resource-search-settings-sync", user] as const;
const idle: SettingsSync = { version: 0, saving: [] };
const syncName = "lune.resource-search.settings.changed";
const channel = typeof BroadcastChannel === "undefined" ? undefined : new BroadcastChannel(syncName);
const saveTimeout = 20_000;

function isActiveUser(user: string) {
  return client.getQueryData<Session>(["/api/session"])?.username === user;
}

function clearResults(user: string) {
  const queryKey = resourceSearchKey(user);
  void client.cancelQueries({ queryKey });
  client.removeQueries({ queryKey });
}

function rereadSettings(user: string) {
  const queryKey = settingsKey(user);
  void client.cancelQueries({ queryKey });
  void client.invalidateQueries({ queryKey });
}

export function refreshResourceSearchSettings(user: string) {
  if (!isActiveUser(user)) return;
  client.setQueryData<SettingsSync>(syncKey(user), ({ version, saving } = idle) => ({ version: version + 1, saving }));
  clearResults(user);
  rereadSettings(user);
}

function applyChange({ user, attempt, saving }: SettingsChange) {
  if (!isActiveUser(user)) return;
  client.setQueryData<SettingsSync>(syncKey(user), (current = idle) => ({
    version: current.version + 1,
    saving: saving ? [...current.saving, attempt] : current.saving.filter((id) => id !== attempt),
  }));
  clearResults(user);
  if (!saving) rereadSettings(user);
}

function receive(change: unknown) {
  if (!change || typeof change !== "object" ||
    !("user" in change) || typeof change.user !== "string" || !isActiveUser(change.user) ||
    !("attempt" in change) || typeof change.attempt !== "string" ||
    !("saving" in change) || typeof change.saving !== "boolean") return;
  const { user, attempt, saving } = change;
  applyChange({ user, attempt, saving });
  if (saving) {
    // A closed tab may miss sending the completion notice. Recheck the server.
    window.setTimeout(() => {
      if (client.getQueryData<SettingsSync>(syncKey(user))?.saving.includes(attempt)) {
        applyChange({ user, attempt, saving: false });
      }
    }, saveTimeout + 5_000);
  }
}

channel?.addEventListener("message", (event) => receive(event.data));
window.addEventListener("storage", (event) => {
  if (event.key !== syncName || !event.newValue) return;
  try {
    receive(JSON.parse(event.newValue));
  } catch {
    // Ignore malformed notifications.
  }
});

function notify(change: SettingsChange) {
  applyChange(change);
  if (channel) channel.postMessage(change);
  else {
    try {
      localStorage.setItem(syncName, JSON.stringify(change));
      localStorage.removeItem(syncName);
    } catch {
      // Settings are also checked when the page regains focus.
    }
  }
}

function settingsRequest(user: string, options: RequestInit) {
  return downloadApi<ResourceSearchConfig>(user, query(endpoint, { expectedUser: user }), {
    ...options,
    cache: "no-store",
  });
}

export function useResourceSearchSettings(user: string, enabled: boolean) {
  const { data: sync = idle } = useQuery({ queryKey: syncKey(user), queryFn: skipToken, initialData: idle, staleTime: Infinity });
  const settings = useQuery({
    queryKey: settingsKey(user),
    queryFn: ({ signal }) => settingsRequest(user, { signal }),
    enabled,
    staleTime: 0,
    retry: false,
    networkMode: "always",
    refetchOnMount: "always",
    refetchOnWindowFocus: "always",
    refetchOnReconnect: "always",
  });
  return { settings, version: sync.version, saving: sync.saving.length > 0 };
}

export async function saveResourceSearchSettings(user: string, selection: ResourceSearchSelection) {
  const attempt = Array.from(crypto.getRandomValues(new Uint32Array(4))).join("-");
  notify({ user, attempt, saving: true });
  try {
    const saved = await settingsRequest(user, {
      method: "PUT",
      body: JSON.stringify(selection),
      signal: AbortSignal.timeout?.(saveTimeout),
    });
    if (isActiveUser(user)) client.setQueryData(settingsKey(user), saved);
    return saved;
  } finally {
    // Reconcile even if the response was lost after the server accepted the save.
    notify({ user, attempt, saving: false });
  }
}

export function resourceEngineName(engine: ResourceEngine, t: (zh: string, en: string) => string) {
  if (engine.id === "mikan") return t("蜜柑计划", engine.name);
  if (engine.id === "dmhy") return t("动漫花园", engine.name);
  return engine.name;
}
