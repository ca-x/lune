import { useRef, useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { Button, Dialog, DialogTrigger, Popover, Tooltip, TooltipTrigger } from "react-aria-components";
import { ArrowDownToLine, ArrowUpCircle, Check, LockKeyhole, LockKeyholeOpen, RefreshCw, Search, ShieldCheck, Trash2, Tv } from "lucide-react";
import { ApiError, api, client, message, query } from "./api";
import { useText } from "./preferences";
import { refreshPluginCatalog } from "./plugins";
import { parentalLogin } from "./sessionScope";
import { ListSkeleton } from "./ListSkeleton";
import { Empty, Problem } from "./ui";

const endpoint = "/api/plugins/market";
const retryInterval = 15_000;
const refreshInterval = 5 * 60_000;

type Release = {
  id: string;
  name: string;
  description: string;
  repository: string;
  release: string;
  version: string;
  supported: boolean;
  license: "free" | "professional";
  update_available: boolean;
};
type Network = { download: string[]; githubRelease: string[] };
function NetworkSettings({
  user,
  network,
}: {
  user: string;
  network?: Network;
}) {
  const t = useText();
  const [download, setDownload] = useState(network?.download.join("\n") ?? "");
  const [release, setRelease] = useState(
    network?.githubRelease.join("\n") ?? "",
  );
  const lines = (value: string) =>
    value
      .split(/\r?\n/)
      .map((s) => s.trim())
      .filter(Boolean);
  const save = useMutation({
    mutationFn: () =>
      api<Network>(query(`${endpoint}/network`, { expectedUser: user }), {
        method: "PUT",
        body: JSON.stringify({
          download: lines(download),
          githubRelease: lines(release),
        }),
      }),
    onSuccess: (next) => {
      client.setQueryData([endpoint, "network", user], next);
      void client.invalidateQueries({queryKey:[endpoint,user]});
    },
  });
  return (
    <details className="market-network">
      <summary>{t("下载代理设置", "Download proxy settings")}</summary>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          save.mutate();
        }}
      >
        <p>
          {t(
            "每行一个服务器。下载代理使用 HTTP 或 HTTPS 正向代理；GitHub Release 加速地址使用 HTTPS 前缀。插件包先尝试加速地址，再按顺序尝试下载代理，最后直连。",
            "Enter one server per line. Use HTTP or HTTPS forward proxies for downloads and HTTPS URL prefixes for GitHub release mirrors. Release assets try mirrors first, then download proxies, then a direct connection.",
          )}
        </p>
        <label>
          {t("下载代理", "Download proxies")}
          <textarea
            rows={3}
            value={download}
            onChange={(e) => {
              save.reset();
              setDownload(e.target.value);
            }}
          />
        </label>
        <label>
          {t("GitHub Release 加速代理", "GitHub release mirrors")}
          <textarea
            rows={3}
            value={release}
            onChange={(e) => {
              save.reset();
              setRelease(e.target.value);
            }}
          />
        </label>
        <button className="secondary" disabled={save.isPending}>
          {t("保存代理设置", "Save proxy settings")}
        </button>
        {save.isSuccess && (
          <span role="status">
            {t("代理设置已保存", "Proxy settings saved")}
          </span>
        )}
        {save.isError && <Problem>{message(save.error)}</Problem>}
      </form>
    </details>
  );
}

type Market = {
  plugins: Release[];
  installed: Release[];
  licensed: boolean;
  unavailable: boolean;
  topicUnavailable: boolean;
};
type Change = { plugin: Release; remove?: boolean };

function pluginInfo(plugin: Release, t: ReturnType<typeof useText>) {
  if (plugin.id === "hls-ad-filter") return {
    name: t("HLS 去广告", "HLS ad filter"),
    description: t("自动跳过受支持的 HLS 插播，也可为片源设置分片匹配规则。", "Skip supported HLS ad breaks automatically or add matching rules per source."),
    Icon: Tv,
  };
  if (plugin.id === "parental-control") return {
    name: t("家长控制", "Parental controls"),
    description: t("管理儿童账号的观看时间和内容范围。", "Set viewing time and content rules for child accounts."),
    Icon: ShieldCheck,
  };
  return { name: plugin.name, description: plugin.description, Icon: ArrowDownToLine };
}

function LicenseTip({ paid, name }: { paid: boolean; name: string }) {
  const t = useText();
  const license = paid ? t("需要 Professional 或 Ultimate", "Requires Professional or Ultimate") : t("免费", "Free");
  const Icon = paid ? LockKeyhole : LockKeyholeOpen;
  return (
    <DialogTrigger>
      <Button type="button" className="icon-btn plugin-action" aria-label={`${name} · ${license}`}>
        <Icon size={17} aria-hidden />
      </Button>
      <Popover className="plugin-tip" placement="bottom end" offset={5}>
        <Dialog aria-label={t("授权要求", "License requirements")}><p>{license}</p></Dialog>
      </Popover>
    </DialogTrigger>
  );
}

export default function PluginMarket({ user, owner }: { user: string; owner: boolean }) {
  const t = useText();
  const [search, setSearch] = useState("");
  const refreshRequested = useRef(false);
  const market = useQuery({
    queryKey: [endpoint, user],
    queryFn: ({ signal }) => {
      const refresh = refreshRequested.current ? "true" : undefined;
      refreshRequested.current = false;
      return api<Market>(query(endpoint, { expectedUser: user, refresh }), { signal, cache: "no-store" });
    },
    retry: false,
    refetchOnWindowFocus: true,
    refetchOnReconnect: "always",
    refetchInterval: ({ state: { data, error } }) => {
      if (error instanceof ApiError && error.status < 500) return false;
      return error || data?.unavailable || data?.topicUnavailable ? retryInterval : refreshInterval;
    },
  });
  const network = useQuery({queryKey:[endpoint,"network",user],enabled:owner,queryFn:({signal})=>api<Network>(query(`${endpoint}/network`,{expectedUser:user}),{signal,cache:"no-store"})});
  const refreshMarket = () => {
    if (market.isFetching) return;
    refreshRequested.current = true;
    void market.refetch({ cancelRefetch: false });
  };
  const change = useMutation({
    mutationFn: async ({ plugin, remove }: Change) => {
      if (remove) {
        await api<void>(query(`${endpoint}/${encodeURIComponent(plugin.id)}`, { expectedUser: user }), { method: "DELETE" });
        return;
      }
      const { id, repository, release } = plugin;
      await api<Release>(query(endpoint, { expectedUser: user }), { method: "POST", body: JSON.stringify({ id, repository, release }) });
    },
    onSettled: () => Promise.all([
      market.refetch(),
      refreshPluginCatalog(),
      client.invalidateQueries({ queryKey: [parentalLogin] }),
    ]),
  });
  if (market.isPending) return <ListSkeleton count={2} label={t("正在读取插件市场…", "Loading plugin market…")} />;
  if (market.isError && !market.data) return <Problem retry={refreshMarket}>{message(market.error)}</Problem>;
  const data = market.data;
  if (!data) return null;
  const remote = data.plugins;
  const installed = new Map(data.installed.map((plugin) => [plugin.id, plugin]));
  const rows = [
    ...data.installed.filter((plugin) => !remote.some((listing) => listing.id === plugin.id && listing.repository === plugin.repository)),
    ...remote,
  ];
  const unavailable = data.unavailable || data.topicUnavailable || market.isError;
  const words = search.trim().toLocaleLowerCase().split(/\s+/);
  const results = rows.filter((plugin) => {
    const info = pluginInfo(plugin, t);
    const terms = [plugin.id, plugin.name, info.name, info.description, plugin.repository].join(" ").toLocaleLowerCase();
    return words.every((word) => terms.includes(word));
  });
  return (
    <section className="plugin-market" aria-label={t("插件市场", "Plugin market")}>
      {owner && network.data && <NetworkSettings key={user} user={user} network={network.data} />}
      {owner && network.isError && <Problem retry={network.refetch}>{message(network.error)}</Problem>}
      <div className="plugin-market-toolbar">
        <label className="plugin-market-search">
          <Search size={18} aria-hidden />
          <span className="sr-only">{t("搜索插件", "Search plugins")}</span>
          <input type="search" value={search} onChange={(event) => setSearch(event.target.value)} placeholder={t("搜索插件", "Search plugins")} />
        </label>
        <TooltipTrigger delay={350}>
          <Button type="button" className="icon-btn plugin-action" aria-label={t("刷新市场", "Refresh market")} isPending={market.isFetching} onPress={refreshMarket}>
            <RefreshCw size={17} aria-hidden />
          </Button>
          <Tooltip className="plugin-tip" offset={5}>{t("刷新市场", "Refresh market")}</Tooltip>
        </TooltipTrigger>
      </div>
      <p className={unavailable ? "plugin-market-notice" : "sr-only"} role="status">
        {unavailable ? t("插件目录暂时无法完整刷新，稍后会自动重试。", "The plugin catalog could not fully refresh. Retrying automatically.") : ""}
      </p>
      {results.length ? <ul className="plugin-market-list">
        {results.map((plugin) => {
          const { name, description, Icon } = pluginInfo(plugin, t);
          const current = installed.get(plugin.id);
          const active = current?.repository === plugin.repository ? current : undefined;
          const paid = plugin.license === "professional";
          const pending = change.isPending && change.variables?.plugin.id === plugin.id;
          const failed = change.isError && change.variables?.plugin.id === plugin.id && change.variables.plugin.repository === plugin.repository;
          const action = plugin.update_available && active ? t("更新", "Update") : t("安装", "Install");
          const ActionIcon = active ? ArrowUpCircle : ArrowDownToLine;
          return (
            <li className="plugin-market-row" key={`${plugin.repository}/${plugin.id}`}>
              <span className="plugin-market-glyph"><Icon size={22} strokeWidth={1.7} aria-hidden /></span>
              <div className="plugin-market-text">
                <div className="plugin-market-name">
                  <h2>{name}</h2>
                  <LicenseTip paid={paid} name={name} />
                </div>
                <p>{description}</p>
                <small><a href={`https://github.com/${plugin.repository}/releases/tag/${plugin.release}`} target="_blank" rel="noreferrer">{plugin.repository}</a> <span>{active?.version ?? plugin.version}</span></small>
              </div>
              <div className="plugin-market-actions">
                {active && <span className="plugin-market-installed"><Check size={15} aria-hidden />{t("已安装", "Installed")}</span>}
                {owner && plugin.supported && (!current || plugin.update_available && active) && (
                  <Button type="button" className="plugin-market-install" aria-label={`${action} ${name}`} isPending={pending && !change.variables?.remove} isDisabled={change.isPending && !pending || paid && !data.licensed} onPress={() => change.mutate({ plugin })}>
                    <ActionIcon size={17} aria-hidden /> {action}
                  </Button>
                )}
                {!plugin.supported && !active && <small>{t("当前服务器暂不支持", "Unavailable on this server")}</small>}
                {owner && active && (
                  <DialogTrigger>
                    <Button type="button" className="icon-btn plugin-action" aria-label={`${t("卸载", "Uninstall")} ${name}`} isDisabled={change.isPending}>
                      <Trash2 size={17} aria-hidden />
                    </Button>
                    <Popover className="plugin-tip" placement="bottom end" offset={5}>
                      <Dialog aria-label={t("确认卸载", "Confirm uninstall")}>
                        {({ close }) => <>
                          <p>{t(`卸载 ${name}？`, `Uninstall ${name}?`)}</p>
                          <Button className="plugin-market-install" onPress={() => { close(); change.mutate({ plugin, remove: true }); }}>{t("卸载", "Uninstall")}</Button>
                        </>}
                      </Dialog>
                    </Popover>
                  </DialogTrigger>
                )}
              </div>
              {failed && <p className="plugin-error" role="alert">{message(change.error)}</p>}
            </li>
          );
        })}
      </ul> : (!unavailable || rows.length > 0) && <Empty figure="plugins" title={search.trim() ? t("没有匹配的插件", "No matching plugins") : t("暂无可用插件", "No plugins available")} />}
      <p className="sr-only" role="status">{change.isPending ? t("正在处理插件…", "Updating plugins…") : change.isSuccess ? t("插件变更已保存", "Plugin change saved") : ""}</p>
    </section>
  );
}
