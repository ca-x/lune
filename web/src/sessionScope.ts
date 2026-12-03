import { api, ApiError, client, post, type Session } from "./api";
import { clearVideoTasks } from "./player-tools/videoDownloadTasks";

export const sessionKey = ["/api/session"] as const;
export const parentalLogin = "/api/parental-control/login";
const publicQueries = new Set<string>([sessionKey[0], "/api/server-config", parentalLogin]);
const syncKey = "lune.session.changed";
const channel = typeof BroadcastChannel === "undefined" ? undefined : new BroadcastChannel(syncKey);

function clearViewerData() {
  clearVideoTasks();
  const filters = { predicate: ({ queryKey }: { queryKey: readonly unknown[] }) => !publicQueries.has(String(queryKey[0])) };
  void client.cancelQueries(filters);
  client.removeQueries(filters);
  client.getMutationCache().clear();
}

export async function readSession(signal?: AbortSignal) {
  let next: Session | null;
  try {
    next = await api<Session>(sessionKey[0], { cache: "no-store", signal });
  } catch (error) {
    if (!(error instanceof ApiError) || error.status !== 401) throw error;
    next = null;
  }
  signal?.throwIfAborted();
  const current = client.getQueryData<Session | null>(sessionKey);
  if (current?.username !== next?.username || current?.role !== next?.role) clearViewerData();
  return next;
}

function notifySessionChanged() {
  if (channel) channel.postMessage(null);
  else {
    try {
      localStorage.setItem(syncKey, "1");
      localStorage.removeItem(syncKey);
    } catch {
      // The child session is also checked when the tab becomes visible.
    }
  }
}

export function onExternalSessionChange(callback: () => void) {
  function storage(event: StorageEvent) {
    if (event.key === syncKey && event.newValue) callback();
  }
  channel?.addEventListener("message", callback);
  window.addEventListener("storage", storage);
  return () => {
    channel?.removeEventListener("message", callback);
    window.removeEventListener("storage", storage);
  };
}

export async function signIn(endpoint: string, credentials: (
  { username: FormDataEntryValue } | { profileId: string }
) & { password: FormDataEntryValue }) {
  await post(endpoint, credentials);
  notifySessionChanged();
  await client.cancelQueries({ queryKey: sessionKey, exact: true });
  const session = await readSession();
  if (!session) throw new ApiError("Unauthorized", 401);
  if ((endpoint === parentalLogin) !== (session.role === "child")) throw new ApiError("Active account changed", 409);
  client.setQueryData(sessionKey, session);
  return session;
}

export async function signOut() {
  try {
    await post("/api/logout", {});
  } catch (error) {
    if (!(error instanceof ApiError) || error.status !== 401) throw error;
  }
  await client.cancelQueries({ queryKey: sessionKey, exact: true });
  clearViewerData();
  client.setQueryData(sessionKey, null);
  notifySessionChanged();
}
