import { useQueryClient } from "@tanstack/react-query";
import { PluginSettings, usePluginEnabled } from "./plugins";
import {
  createContext,
  useContext,
  useEffect,
  useSyncExternalStore,
  type ReactNode,
} from "react";

export type Catalogue = "douban" | "bangumi";
export type Group = `${Catalogue}${"Data" | "Image"}`;
export type Choice = { mode: string; address?: string };
export type Overrides = Partial<Record<Group, Choice>>;
export type SiteRoutes = Record<Group, string>;
export const defaults: SiteRoutes = {
  doubanData: "direct",
  doubanImage: "server",
  bangumiData: "cmliussss",
  bangumiImage: "server",
};
const tencent = "cmliussss-cdn-tencent",
  ali = "cmliussss-cdn-ali";
export const modes: Record<Group, string[]> = {
  doubanData: [
    "auto",
    "direct",
    "cors-proxy-zwei",
    tencent,
    ali,
    "cmliussss-unified",
    "custom",
  ],
  doubanImage: ["auto", "direct", "server", "img3", tencent, ali, "baidu", "custom"],
  bangumiData: ["auto", "server", "cmliussss", "corsapi", "sakura", "custom"],
  bangumiImage: [
    "auto",
    "server",
    "cmliussss",
    "corsapi",
    "sakura",
    "direct",
    "custom",
  ],
};
const siteChoice: Choice = { mode: "site" };
export function isCatalogue(id: string): id is Catalogue {
  return id === "douban" || id === "bangumi";
}

export function customAddress(value: string, group: Group): string {
  try {
    const url = new URL(value.trim());
    const local = ["127.0.0.1", "localhost", "[::1]"].includes(url.hostname);
    if (
      (url.protocol !== "https:" && !(local && url.protocol === "http:")) ||
      url.origin === location.origin ||
      url.username ||
      url.password ||
      url.hash ||
      (group === "bangumiData" && url.search && !url.search.endsWith("=")) ||
      value.length > 2048
    )
      return "";
    return url.href;
  } catch {
    return "";
  }
}
function read(key: string) {
  try {
    return localStorage.getItem(key) || "";
  } catch {
    return "";
  }
}
function parse(value: string): Overrides {
  try {
    const data = JSON.parse(value),
      result: Overrides = {};
    for (const [group, options] of Object.entries(modes)) {
      const choice = data?.[group];
      if (
        !choice ||
        !(
          options.includes(choice.mode) ||
          (group === "doubanData" && choice.mode === "cors-anywhere")
        )
      )
        continue;
      if (choice.mode === "custom") {
        if (typeof choice.address !== "string") continue;
        const address = customAddress(choice.address, group as Group);
        if (address) result[group as Group] = { mode: "custom", address };
      } else result[group as Group] = { mode: choice.mode };
    }
    return result;
  } catch {
    return {};
  }
}
function subscribe(update: () => void) {
  window.addEventListener("storage", update);
  window.addEventListener("lune-provider-routes", update);
  return () => {
    window.removeEventListener("storage", update);
    window.removeEventListener("lune-provider-routes", update);
  };
}
type Routes = {
  doubanCatalog: boolean | undefined;
  choices: Overrides;
  site: SiteRoutes;
  acceleration: Record<Group, boolean | undefined>;
  username: string;
  save: (group?: Group, choice?: Choice) => void;
};
const Context = createContext<Routes | null>(null);
export function useProviderRoutes() {
  const routes = useContext(Context);
  if (!routes) throw new Error("Provider route context is missing");
  return routes;
}
function useDataAcceleration(provider: Catalogue, username: string) {
  const enabled = usePluginEnabled(`${provider}-data`);
  const client = useQueryClient();
  useEffect(() => {
    // Moving between modes cancels in-flight work and requires fresh results on return.
    const unused = enabled === true ? "official" : "selected";
    client.removeQueries({ queryKey: ["provider-catalogue", username, provider, unused] });
  }, [client, enabled, provider, username]);
  return enabled;
}
export function dataRoute(routes: Routes, provider: Catalogue) {
  const group = `${provider}Data` as const;
  const enabled = routes.acceleration[group] === true;
  const choice = enabled
    ? routes.choices[group] || siteChoice
    : { mode: provider === "douban" ? "direct" : "server" };
  const key = [
    "provider-catalogue",
    routes.username,
    provider,
    enabled ? "selected" : "official",
    choice,
    routes.site[group],
  ];
  return { choice, key };
}
type RouteSettingsProps = { username: string; site?: Partial<SiteRoutes>; children: ReactNode };
export function ProviderRouteSettings(props: RouteSettingsProps) {
  return <PluginSettings username={props.username}><AccountProviderRoutes {...props} /></PluginSettings>;
}
export function ChildProviderRouteSettings({ username, children }: Pick<RouteSettingsProps, "username" | "children">) {
  return <PluginSettings username={username} child>
    <Context.Provider value={{
      username,
      doubanCatalog: false,
      choices: {},
      site: defaults,
      acceleration: { doubanData: false, doubanImage: false, bangumiData: false, bangumiImage: false },
      save: () => {},
    }}>
      {children}
    </Context.Provider>
  </PluginSettings>;
}
function AccountProviderRoutes({ username, site, children }: RouteSettingsProps) {
  const doubanCatalog = usePluginEnabled("douban-catalog");
  const acceleration = {
    doubanData: useDataAcceleration("douban", username),
    doubanImage: usePluginEnabled("douban-image"),
    bangumiData: useDataAcceleration("bangumi", username),
    bangumiImage: usePluginEnabled("bangumi-image"),
  };
  const key = `lune.provider-routes.v1.${encodeURIComponent(username || "")}`;
  const snapshot = useSyncExternalStore(subscribe, () =>
    username ? read(key) : "",
  );
  useEffect(() => {
    // LunaTV stored these four overrides at browser scope. Adopt them once on this device.
    const legacy = {
      doubanData: ["doubanDataSource", "doubanProxyUrl"],
      doubanImage: ["doubanImageProxyType", "doubanImageProxyUrl"],
      bangumiData: ["bangumiApiType", "bangumiApiProxy"],
      bangumiImage: ["bangumiImageProxyType", "bangumiImageProxyUrl"],
    };
    try {
      const marker = "lune.provider-routes.legacy-imported";
      if (read(marker)) return;
      const current = parse(read(key));
      const old: Overrides = {};
      for (const [group, [type, prefix]] of Object.entries(legacy)) {
        const stored = localStorage.getItem(type);
        const mode =
          group === "bangumiData" && stored === "direct" ? "server" : stored;
        if (mode)
          old[group as Group] = {
            mode,
            address: localStorage.getItem(prefix) || "",
          };
      }
      if (!Object.keys(old).length) return;
      const migrated = { ...parse(JSON.stringify(old)), ...current };
      if (Object.keys(migrated).length)
        localStorage.setItem(key, JSON.stringify(migrated));
      localStorage.setItem(marker, "1");
      window.dispatchEvent(new Event("lune-provider-routes"));
    } catch {
      /* Storage can be disabled by the browser. */
    }
  }, [key]);
  function save(group?: Group, choice?: Choice) {
    if (!username) throw new Error("Session unavailable");
    const current = parse(read(key));
    if (group && choice) current[group] = choice;
    else if (group) delete current[group];
    if (group && Object.keys(current).length)
      localStorage.setItem(key, JSON.stringify(current));
    else localStorage.removeItem(key);
    window.dispatchEvent(new Event("lune-provider-routes"));
  }
  return (
    <Context.Provider
      value={{
        doubanCatalog,
        choices: parse(snapshot),
        acceleration,
        site: { ...defaults, ...site },
        save,
        username,
      }}
    >
      {children}
    </Context.Provider>
  );
}

export function imageProvider(value?: string): Catalogue | undefined {
  if (!value) return;
  try {
    const url = new URL(value);
    if (
      !["https:", "http:"].includes(url.protocol) ||
      url.username ||
      url.password ||
      url.port ||
      url.hash
    )
      return;
    if (/^(img\d+|qnmob\d+-sign)\.doubanio\.com$/.test(url.hostname)) return "douban";
    if (["lain.bgm.tv", "lain.bangumi.tv"].includes(url.hostname))
      return "bangumi";
  } catch {
    /* Not a provider image. */
  }
}
export function resolveImage(
  value: string,
  routes: Routes,
  expected?: Catalogue,
) {
  if (routes.doubanCatalog !== true) {
    if (expected === "douban") return { src: "", custom: false };
    // Favorites and watch history can contain the original or a previously resolved URL.
    try {
      const url = new URL(value, location.origin);
      if (/(^|\.)(doubanio\.com|douban\.com)$/.test(url.hostname) ||
          /^img\.doubanio\.cmliussss\.(com|net)$/.test(url.hostname) ||
          (url.origin === location.origin && url.pathname === "/api/provider-image/douban"))
        return { src: "", custom: false };
    } catch { /* Other artwork follows its usual rendering path. */ }
  }
  const provider = imageProvider(value);
  if (!provider || (expected && provider !== expected))
    return { src: expected ? "" : value, custom: false };
  const group = `${provider}Image` as const;
  const choice = routes.choices[group] || siteChoice;
  const original = new URL(value);
  original.protocol = "https:";
  const mode = choice.mode === "site" ? routes.site[group] : choice.mode;
  if (routes.acceleration[group] !== true || mode === "direct")
    return { src: original.href, custom: false };
  if (choice.mode === "custom")
    return {
      src: choice.address + encodeURIComponent(original.href),
      custom: true,
    };
  const params = new URLSearchParams({
    url: original.href,
    route: choice.mode,
  });
  return { src: `/api/provider-image/${provider}?${params}`, custom: false };
}
