import { useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { api, ApiError, client, query, type Session } from "./api";
import { usePlugins } from "./plugins";

const endpoint = "/api/live/favorites";
type Favorites = { favorites: string[] };

export function useLiveFavorites(enabled: boolean) {
  const { user } = usePlugins();
  const key = [endpoint, user];
  const url = query(endpoint, { expectedUser: user });
  const status = useQuery({
    queryKey: key,
    queryFn: ({ signal }) => api<Favorites>(url, { signal }),
    enabled,
    refetchOnWindowFocus: true,
  });
  const pending = useRef(new Set<string>());
  const [saving, setSaving] = useState<ReadonlySet<string>>(new Set());
  const [error, setError] = useState<unknown>();
  const selected = new Set(status.data?.favorites);
  const failure = error ?? status.error;
  const accountChanged = failure instanceof ApiError && failure.status === 409;

  async function change(channel: string, saved: boolean) {
    if (pending.current.has(channel) || !status.data || accountChanged)
      return false;
    pending.current.add(channel);
    setSaving(new Set(pending.current));
    setError(undefined);
    try {
      await api(url, {
        method: "PUT",
        body: JSON.stringify({ key: channel, saved }),
      });
      await client.cancelQueries({ queryKey: key, exact: true });
      if (client.getQueryData<Session>(["/api/session"])?.username !== user)
        return false;
      client.setQueryData<Favorites>(key, (data) => {
        const next = new Set(data?.favorites);
        if (saved) next.add(channel);
        else next.delete(channel);
        return { favorites: [...next] };
      });
      return true;
    } catch (reason) {
      setError(reason);
      if (!(reason instanceof ApiError && reason.status === 409))
        void status.refetch();
      return false;
    } finally {
      pending.current.delete(channel);
      setSaving(new Set(pending.current));
    }
  }
  return { selected, status, error, saving, change, accountChanged };
}
