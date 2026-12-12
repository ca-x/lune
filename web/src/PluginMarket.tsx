import { useRef, useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { Button, Dialog, DialogTrigger, Popover, Tooltip, TooltipTrigger } from "react-aria-components";
import { ArrowDownToLine, ArrowUpCircle, Check, FileUp, LockKeyhole, LockKeyholeOpen, RefreshCw, Search, ShieldCheck, Trash2, Tv } from "lucide-react";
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
type Schedule = { hours: number; selected: Record<string, string> };
type UpdateSettings = { schedule: Schedule; checked: number; results: Record<string, string> };

function AutomaticUpdates({ user, installed }: { user: string; installed: Release[] }) {
  const t = useText();
  const url = query(`${endpoint}/updates`, { expectedUser: user });
  const queryKey = [endpoint, "updates", user];
  const [draft, setDraft] = useState<Schedule>();
  const settings = useQuery({ queryKey, queryFn: ({ signal }) => api<UpdateSettings>(url, { signal, cache: "no-store" }), refetchInterval: 60_000 });
  const save = useMutation({
    mutationFn: (value: Schedule) => api<UpdateSettings>(url, { method: "PUT", body: JSON.stringify(value) }),
    onSuccess: (value) => {
      client.setQueryData(queryKey, value);
      setDraft(undefined);
    },
  });
  const value = draft ?? settings.data?.schedule;
  const statuses: Record<string, string> = {
    current: t("已是最新", "Up to date"), unsupported: t("平台或授权不支持", "Platform or license unsupported"),
    catalog_failed: t("获取或验证目录失败", "Catalog fetch or verification failed"), install_failed: t("下载或安装失败", "Download or installation failed"),
  };
  return <details className="market-network market-updates">
    <summary>{t("插件自动更新", "Automatic plugin updates")}</summary>
    {settings.isError && <Problem retry={settings.refetch}>{message(settings.error)}</Problem>}
    {value && <form onSubmit={event => { event.preventDefault(); save.mutate(value); }}>
      <label>{t("检查频率", "Check frequency")}
        <select value={value.hours} disabled={save.isPending} onChange={event => setDraft({ ...value, hours: Number(event.target.value) })}>
          <option value={0}>{t("关闭", "Off")}</option>
          <option value={24}>{t("每天", "Daily")}</option>
          {[12, 6].map(hours => <option key={hours} value={hours}>{t(`每 ${hours} 小时`, `Every ${hours} hours`)}</option>)}
        </select>
      </label>
      {value.hours > 0 && <>
        <small>{t("只更新勾选的插件。手动上传后需重新勾选。", "Only selected plugins update. Select again after uploading from files.")}</small>
        {installed.map(plugin => {
          const result = settings.data?.results[plugin.id];
          return <label className="market-update-choice" key={plugin.id}>
            <input type="checkbox" disabled={save.isPending} checked={value.selected[plugin.id] === plugin.repository} onChange={event => {
              const selected = { ...value.selected };
              if (event.target.checked) selected[plugin.id] = plugin.repository;
              else delete selected[plugin.id];
              setDraft({ ...value, selected });
            }} />
            {pluginInfo(plugin, t).name}
            {result && <small>{statuses[result] ?? result}</small>}
          </label>;
        })}
        {!!settings.data?.checked && <small>{t("上次检查：", "Last checked: ")}{new Date(settings.data.checked * 1000).toLocaleString()}</small>}
      </>}
      <button disabled={!draft || save.isPending || (value.hours > 0 && !Object.keys(value.selected).length)}>{t("保存", "Save")}</button>
      {save.isSuccess && !draft && <span role="status">{t("设置已保存", "Settings saved")}</span>}
      {save.isError && <Problem>{message(save.error)}</Problem>}
    </form>}
  </details>;
}
function ProxyTest({ user, addresses, mirror = false }: { user: string; addresses: string[]; mirror?: boolean }) {
  const t = useText();
  const test = useMutation({
    mutationFn: () => api<(number | null)[]>(query(`${endpoint}/network/test`, { expectedUser: user }), {
      method: "POST",
      body: JSON.stringify({ addresses, mirror }),
    }),
  });
  return <div>
    <button type="button" className="secondary" disabled={!addresses.length || addresses.length > 12 || test.isPending}
      onClick={() => test.mutate()}>
      {test.isPending ? t("正在测试…", "Testing…") : mirror ? t("测试加速代理", "Test mirrors") : t("测试下载代理", "Test download proxies")}
    </button>
    {addresses.length > 12 && <Problem>{t("最多 12 个地址", "Up to 12 addresses")}</Problem>}
    <div role="status">
      {test.data?.map((ms, index) => <div key={index}>
        {t(`第 ${index + 1} 个地址`, `Server ${index + 1}`)} · {ms === null ? t("测试失败", "Test failed") : `${ms} ms`}
      </div>)}
      {mirror && test.data?.includes(null) && t("部分加速代理只允许 GitHub，测试失败不代表无法下载插件。", "GitHub-only mirrors may block Cloudflare but still work for downloads.")}
    </div>
    {test.isError && <Problem>{message(test.error)}</Problem>}
  </div>;
}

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
            "每行一个地址。下载代理支持 HTTP、HTTPS、SOCKS5 和 SOCKS5H。GitHub 加速地址使用 HTTPS 前缀，可带 /https://github.com。下载时先尝试加速地址，再按顺序尝试下载代理，最后直连。测试通过各地址访问 Cloudflare，不保存设置。",
            "One address per line. Downloads support HTTP, HTTPS, SOCKS5 and SOCKS5H. Release assets try HTTPS mirror prefixes first, then download proxies, then a direct connection. Tests contact Cloudflare through each address without saving changes.",
          )}
        </p>
        <label>
          {t("下载代理", "Download proxies")}
          <textarea
            rows={3}
            value={download}
            placeholder="socks5://127.0.0.1:1080"
            onChange={(e) => {
              save.reset();
              setDownload(e.target.value);
            }}
          />
        </label>
        <ProxyTest key={`download:${download}`} user={user} addresses={lines(download)} />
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
        <ProxyTest key={`mirror:${release}`} user={user} addresses={lines(release)} mirror />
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
type Change = { plugin: Release; remove?: boolean; operation?: string };
type Transfer = {received:number;total:number|null;verifying:boolean};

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

function transferSize(bytes: number) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`;
}

function ManualInstall({
  user,
  done,
}: {
  user: string;
  done: () => Promise<unknown>;
}) {
  const t = useText();
  const [files, setFiles] = useState<File[]>([]);
  const input = useRef<HTMLInputElement>(null);
  const upload = useMutation({
    mutationFn: async () => {
      const form = new FormData();
      for (const file of files) form.append("file", file, file.name);
      return api<Release>(query(`${endpoint}/upload`, { expectedUser: user }), {
        method: "POST",
        body: form,
      });
    },
    onSuccess: async () => {
      setFiles([]);
      if (input.current) input.current.value = "";
      await done();
    },
  });
  const required = [
    "plugins.json",
    "plugins.json.sig",
    "plugin-key.json",
    "plugin-key.json.sig",
  ];
  const ready =
    files.length === 5 &&
    required.every((name) => files.some((file) => file.name === name)) &&
    files.some((file) => file.name.endsWith(".so"));
  return (
    <details className="market-network">
      <summary>{t("手动安装插件", "Install from files")}</summary>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (ready) upload.mutate();
        }}
      >
        <div className="market-picker">
          <button type="button" className="secondary" disabled={upload.isPending} onClick={() => input.current?.click()}>
            <FileUp size={18} aria-hidden />
            {files.length ? t("重新选择", "Choose again") : t("选择发行文件", "Choose release files")}
          </button>
          <input
            hidden
            ref={input}
            type="file"
            multiple
            accept=".so,.json,.sig"
            disabled={upload.isPending}
            onChange={(e) => {
              upload.reset();
              setFiles(Array.from(e.target.files ?? []));
            }}
          />
          <span role="status">
            {files.length === 0 ? t("一次选择 5 个文件", "Select 5 files together") : files.length === 1 ? files[0].name :
              t(`已选 ${files.length} 个文件`, `${files.length} files selected`)}
          </span>
        </div>
        <p className="market-file-hint">
          {t(
            "选择与服务器架构匹配的 .so 文件和同一版本的四个签名相关文件：",
            "Choose the .so for this server and these four files from the same release:",
          )}
          <br />{required.join(t("、", ", "))}
        </p>
        <button className="secondary" disabled={!ready || upload.isPending}>
          {upload.isPending
            ? t("正在上传并验签…", "Uploading and verifying…")
            : t("验签并安装", "Verify and install")}
        </button>
        {files.length > 0 && !ready && (
          <span role="status">
            {t("请选择完整的五个文件。", "Select all five release files.")}
          </span>
        )}
        {upload.isError && <Problem>{message(upload.error)}</Problem>}
        {upload.isSuccess && (
          <span role="status">{t("插件已安装", "Plugin installed")}</span>
        )}
      </form>
    </details>
  );
}

export default function PluginMarket({ user, owner }: { user: string; owner: boolean }) {
  const t = useText();
  const [search, setSearch] = useState("");
  const refreshRequested = useRef(false);
  const [refreshing, setRefreshing] = useState(false);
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
    if (market.isFetching || refreshing) return;
    setRefreshing(true);
    refreshRequested.current = true;
    void Promise.all([market.refetch({ cancelRefetch: false }), new Promise(resolve => setTimeout(resolve, 650))])
      .finally(() => setRefreshing(false));
  };
  const change = useMutation({
    mutationFn: async ({ plugin, remove, operation }: Change) => {
      if (remove) {
        await api<void>(query(`${endpoint}/${encodeURIComponent(plugin.id)}`, { expectedUser: user }), { method: "DELETE" });
        return;
      }
      const { id, repository, release } = plugin;
      await api<Release>(query(endpoint, { expectedUser: user }), { method: "POST", body: JSON.stringify({ id, repository, release, operation }) });
    },
    onSettled: () => Promise.all([
      market.refetch(),
      refreshPluginCatalog(),
      client.invalidateQueries({ queryKey: [parentalLogin] }),
    ]),
  });
  const operation=change.isPending ? change.variables?.operation : undefined;
  const progress=useQuery({queryKey:[endpoint,"progress",user,operation],enabled:!!operation,queryFn:({signal})=>api<Transfer|null>(query(`${endpoint}/progress/${operation}`,{expectedUser:user}),{signal,cache:"no-store"}),refetchInterval:operation?500:false,retry:false,gcTime:0});
  const manual=owner && <ManualInstall user={user} done={()=>Promise.all([market.refetch(),refreshPluginCatalog()])} />;
  const settings=owner && network.data && <NetworkSettings key={user} user={user} network={network.data} />;
  const data=market.data;
  if (!data) return <section className="plugin-market">{manual}{settings}{market.isError ? <Problem retry={refreshMarket}>{message(market.error)}</Problem> : <ListSkeleton count={2} label={t("正在读取插件市场…", "Loading plugin market…")} />}</section>;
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
      {manual}
      {settings}
      {owner && data.installed.length > 0 && <AutomaticUpdates key={JSON.stringify(data.installed.map(item => [item.id, item.repository, item.version]))} user={user} installed={data.installed} />}
      {owner && network.isError && <Problem retry={network.refetch}>{message(network.error)}</Problem>}
      <div className="plugin-market-toolbar">
        <label className="plugin-market-search">
          <Search size={18} aria-hidden />
          <span className="sr-only">{t("搜索插件", "Search plugins")}</span>
          <input type="search" value={search} onChange={(event) => setSearch(event.target.value)} placeholder={t("搜索插件", "Search plugins")} />
        </label>
        <TooltipTrigger delay={350}>
          <Button type="button" className="icon-btn plugin-action market-refresh" aria-label={t("刷新市场", "Refresh market")} isPending={refreshing || market.isFetching} onPress={refreshMarket}>
            <RefreshCw size={17} aria-hidden />
          </Button>
          <Tooltip className="plugin-tip" offset={5}>{t("刷新市场", "Refresh market")}</Tooltip>
        </TooltipTrigger>
      </div>
      <p className={unavailable ? "plugin-market-notice" : "sr-only"} role="status">
        {refreshing ? t("正在刷新插件市场…", "Refreshing plugin market…") : unavailable ? t("插件目录暂时无法完整刷新，稍后会自动重试。", "The plugin catalog could not fully refresh. Retrying automatically.") : ""}
      </p>
      {results.length ? <ul className="plugin-market-list">
        {results.map((plugin) => {
          const { name, description, Icon } = pluginInfo(plugin, t);
          const current = installed.get(plugin.id);
          const active = current?.repository === plugin.repository ? current : undefined;
          const paid = plugin.license === "professional";
          const pending = change.isPending && change.variables?.plugin.id === plugin.id;
          const transfer = pending && change.variables?.plugin.repository===plugin.repository && !!operation;
          const bytes=progress.data?.received??0, total=progress.data?.total;
          const transferLabel=progress.data?.verifying?t("正在验签并安装…","Verifying and installing…"):progress.data?t("正在下载","Downloading"):t("正在获取发行信息…","Fetching release details…");
          const failed = change.isError && change.variables?.plugin.id === plugin.id && change.variables.plugin.repository === plugin.repository;
          const action = plugin.update_available && active ? t("更新", "Update") : t("安装", "Install");
          const ActionIcon = active ? ArrowUpCircle : ArrowDownToLine;
          return (
            <li
              className="plugin-market-row"
              key={`${plugin.repository}/${plugin.id}`}
            >
              <span className="plugin-market-glyph">
                <Icon size={22} strokeWidth={1.7} aria-hidden />
              </span>
              <div className="plugin-market-text">
                <div className="plugin-market-name">
                  <h2>{name}</h2>
                  <LicenseTip paid={paid} name={name} />
                </div>
                <p>{description}</p>
                <small>
                  <a
                    href={`https://github.com/${plugin.repository}/releases/tag/${plugin.release}`}
                    target="_blank"
                    rel="noreferrer"
                  >
                    {plugin.repository}
                  </a>{" "}
                  <span>{active?.version ?? plugin.version}</span>
                </small>
              </div>
              <div className="plugin-market-actions">
                {active && (
                  <span className="plugin-market-installed">
                    <Check size={15} aria-hidden />
                    {t("已安装", "Installed")}
                  </span>
                )}
                {owner &&
                  plugin.supported &&
                  (!current || (plugin.update_available && active)) && (
                    <Button
                      type="button"
                      className="plugin-market-install"
                      aria-label={`${action} ${name}`}
                      isPending={pending && !change.variables?.remove}
                      isDisabled={
                        (change.isPending && !pending) ||
                        (paid && !data.licensed)
                      }
                      onPress={() =>
                        change.mutate({
                          plugin,
                          operation: Array.from(
                            crypto.getRandomValues(new Uint8Array(16)),
                            (b) => b.toString(16).padStart(2, "0"),
                          ).join(""),
                        })
                      }
                    >
                      <ActionIcon size={17} aria-hidden /> {action}
                    </Button>
                  )}
                {!plugin.supported && !active && (
                  <small>
                    {t("当前服务器暂不支持", "Unavailable on this server")}
                  </small>
                )}
                {owner && active && (
                  <DialogTrigger>
                    <Button
                      type="button"
                      className="icon-btn plugin-action"
                      aria-label={`${t("卸载", "Uninstall")} ${name}`}
                      isDisabled={change.isPending}
                    >
                      <Trash2 size={17} aria-hidden />
                    </Button>
                    <Popover
                      className="plugin-tip"
                      placement="bottom end"
                      offset={5}
                    >
                      <Dialog aria-label={t("确认卸载", "Confirm uninstall")}>
                        {({ close }) => (
                          <>
                            <p>{t(`卸载 ${name}？`, `Uninstall ${name}?`)}</p>
                            <Button
                              className="plugin-market-install"
                              onPress={() => {
                                close();
                                change.mutate({ plugin, remove: true });
                              }}
                            >
                              {t("卸载", "Uninstall")}
                            </Button>
                          </>
                        )}
                      </Dialog>
                    </Popover>
                  </DialogTrigger>
                )}
              </div>
              {transfer && (
                <div className="market-transfer">
                  <span role="status">{transferLabel}</span>
                  <progress
                    aria-label={transferLabel}
                    max={total || 1}
                    value={
                      total && !progress.data?.verifying ? bytes : undefined
                    }
                  />
                  {!!progress.data && (
                    <small>
                      {transferSize(bytes)}
                      {total
                        ? ` / ${transferSize(total)} · ${Math.min(100, Math.floor((bytes * 100) / total))}%`
                        : ""}
                    </small>
                  )}
                </div>
              )}
              {failed && (
                <p className="plugin-error" role="alert">
                  {message(change.error)}
                </p>
              )}
            </li>
          );
        })}
      </ul> : (!unavailable || rows.length > 0) && <Empty figure="plugins" title={search.trim() ? t("没有匹配的插件", "No matching plugins") : t("暂无可用插件", "No plugins available")} />}
      <p className="sr-only" role="status">{change.isPending ? t("正在处理插件…", "Updating plugins…") : change.isSuccess ? t("插件变更已保存", "Plugin change saved") : ""}</p>
    </section>
  );
}
