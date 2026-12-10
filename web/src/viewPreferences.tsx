import { useMutation, useQuery } from "@tanstack/react-query";
import { createContext, useContext, useLayoutEffect, type ReactNode } from "react";
import { api, client, query, type Session } from "./api";
import { sessionKey } from "./sessionScope";

export type ViewModes = {
  catalogView: "standard" | "posters";
  playerView: "standard" | "compact";
};
type Overrides = { [K in keyof ViewModes]?: ViewModes[K] | null };
type Choice = { [K in keyof ViewModes]: { setting: K; mode: ViewModes[K] | null } }[keyof ViewModes];

const defaults: ViewModes = { catalogView: "standard", playerView: "standard" };
const ViewPreferences = createContext<{
  views: ViewModes;
  overrides: Overrides;
  disabled: boolean;
  choose: (choice: Choice) => void;
  error: unknown;
  retry?: () => void;
} | null>(null);

export function useViewPreferences() {
  return useContext(ViewPreferences);
}

export function ViewPreferencesProvider({ username, site, children }: {
  username: string;
  site?: Partial<ViewModes>;
  children: ReactNode;
}) {
  const path = "/api/user/view-preferences";
  const key = [path, username];
  const url = query(path, { expectedUser: username });
  const preference = useQuery({
    queryKey: key,
    queryFn: ({ signal }) => api<Overrides>(url, { signal }),
    refetchOnWindowFocus: true,
  });
  const change = useMutation({
    mutationFn: (choice: Choice) => api<Overrides>(url, { method: "PATCH", body: JSON.stringify(choice) }),
    async onSuccess(overrides) {
      await client.cancelQueries({ queryKey: key, exact: true });
      if (client.getQueryData<Session>(sessionKey)?.username === username) {
        client.setQueryData(key, overrides);
      }
    },
  });
  const overrides = preference.data ?? {};
  const views: ViewModes = {
    catalogView: overrides.catalogView ?? site?.catalogView ?? defaults.catalogView,
    playerView: overrides.playerView ?? site?.playerView ?? defaults.playerView,
  };
  useLayoutEffect(() => {
    const root = document.documentElement;
    root.dataset.catalogView = views.catalogView;
    return () => { delete root.dataset.catalogView; };
  }, [views.catalogView]);

  return <ViewPreferences.Provider value={{
    views,
    overrides,
    disabled: preference.data === undefined || change.isPending,
    choose: change.mutate,
    error: change.error ?? preference.error,
    retry: preference.isError ? () => void preference.refetch() : undefined,
  }}>{children}</ViewPreferences.Provider>;
}
