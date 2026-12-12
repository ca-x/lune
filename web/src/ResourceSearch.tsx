import { useCallback, useEffect, useId, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { Link, useNavigate, useSearchParams } from "react-router-dom";
import { Activity, ArrowLeft, Copy, Download, Play, Search, Settings } from "lucide-react";
import { ApiError, message, query } from "./api";
import { downloadApi, DownloadAccountChanged, useDownloadAction } from "./DownloadAction";
import { useDownloadAccountChanged } from "./downloadAccount";
import { usePlugins } from "./plugins";
import { useLang, useText } from "./preferences";
import { ListSkeleton } from "./ListSkeleton";
import ResourceSearchSettings from "./ResourceSearchSettings";
import { Problem, Waiting } from "./ui";
import {
  refreshResourceSearchSettings,
  resourceEngineName,
  resourceSearchKey,
  useResourceSearchSettings,
  type ResourceEngine,
} from "./useResourceSearchSettings";
import "./resource-search.css";

type Variant = {
  magnet: string;
  size?: string;
  seeds?: number;
  peers?: number;
};
type Resource = {
  id: string;
  provider: string;
  sources?: string[];
  title: string;
  variants: Variant[];
};
type SearchResponse = { partial: boolean; results: Resource[] };
type SearchParams = { q: string; limit: number; provider?: string };
type Text = (zh: string, en: string) => string;
type Health = { trackersTried: number; trackersReporting: number; seeds: number | null; peers: number | null };

function searchError(error: unknown, t: Text) {
  const status = error instanceof ApiError ? error.status : 0;
  switch (status) {
    case 400:
      return t(
        "请检查关键词和筛选条件。",
        "Check the keywords and search filters.",
      );
    case 401:
      return t(
        "登录账号已变更，请刷新页面。",
        "Your session has changed. Reload this page.",
      );
    case 409:
      return t("请在搜索设置中选择可用引擎。", "Select an available engine in search settings.");
    case 403:
      return t(
        "此账号当前无法使用资源搜索。",
        "Resource search is unavailable for this account.",
      );
    case 502:
      return t(
        "磁力来源暂时无法返回结果。",
        "The magnet source could not return search results.",
      );
    case 503:
      return t(
        "磁力搜索暂不可用，请稍后重试。",
        "Magnet search is temporarily unavailable. Try again shortly.",
      );
    case 504:
      return t(
        "来源响应超时，请重试或缩小搜索范围。",
        "The source timed out. Try again or narrow your search.",
      );
    default:
      return t(
        "未能完成搜索，请检查连接后重试。",
        "Search could not finish. Check your connection and try again.",
      );
  }
}

function CopyMagnet({ magnet }: { magnet: string }) {
  const t = useText();
  const [status, setStatus] = useState<"copied" | "manual">();
  async function copy() {
    try {
      await navigator.clipboard.writeText(magnet);
      setStatus("copied");
    } catch {
      setStatus("manual");
    }
  }
  return (
    <>
      <button type="button" className="text-action" onClick={copy}>
        <Copy size={16} aria-hidden />
        {t("复制磁力链接", "Copy magnet")}
      </button>
      {status === "copied" && (
        <small role="status">{t("已复制", "Copied")}</small>
      )}
      {status === "manual" && (
        <label className="resource-copy-field">
          {t("请手动复制链接", "Copy the link manually")}
          <input
            readOnly
            autoFocus
            value={magnet}
            onFocus={(event) => event.target.select()}
            dir="ltr"
          />
        </label>
      )}
    </>
  );
}

function TorrentHealth({ user, magnet }: { user: string; magnet: string }) {
  const t = useText();
  const result = useQuery({
    queryKey: [...resourceSearchKey(user), "health", magnet],
    enabled: false,
    retry: false,
    gcTime: 0,
    networkMode: "always",
    queryFn: ({ signal }) => downloadApi<Health>(user, query("/api/resource-search/health", { expectedUser: user }), {
      method: "POST", body: JSON.stringify({ magnet }), signal,
    }),
  });
  const health = result.data;
  return (
    <div className="resource-health">
      <button type="button" className="text-action" aria-disabled={result.isFetching}
        onClick={() => { if (!result.isFetching) void result.refetch(); }}>
        <Activity size={16} aria-hidden />
        {t("检查种子健康度", "Check torrent health")}
      </button>
      <small role="status" className="resource-meta">
        {result.isFetching ? t("正在查询 Tracker…", "Checking trackers…")
          : result.isError ? t("检查失败，可再次尝试。", "Check failed. You can try again.")
            : health && (health.seeds === null
              ? t("Tracker 暂无响应，健康度未知。", "No tracker report. Health is unknown.")
              : t(
                `Tracker 报告做种 ${health.seeds}、下载节点 ${health.peers}（${health.trackersReporting}/${health.trackersTried} 响应）`,
                `Trackers report ${health.seeds} seeds and ${health.peers} leechers (${health.trackersReporting}/${health.trackersTried} answered).`,
              ))}
      </small>
    </div>
  );
}

function ResourceResults({ user, engines, revision, checking, onSettingsChanged, onSearch }: {
  user: string;
  engines: ResourceEngine[];
  revision: string;
  checking: boolean;
  onSettingsChanged: () => void;
  onSearch: () => void;
}) {
  const t = useText(),
    lang = useLang(),
    navigate = useNavigate(),
    formId = useId();
  const { permissions } = usePlugins();
  const download = useDownloadAction("resource-search");
  const [submitted, setSubmitted] = useState<SearchParams>();
  const search = useQuery({
    queryKey: [...resourceSearchKey(user), "results", revision, engines.map((engine) => engine.id), submitted, lang],
    enabled: !!submitted && !checking && !download.accountChanged,
    queryFn: ({ signal }) =>
      downloadApi<SearchResponse>(
        user,
        query("/api/resource-search", {
          ...submitted,
          kind: "magnet",
          expectedUser: user,
          settingsRevision: revision,
          lang,
        }),
        { signal, cache: "no-store" },
      ),
    staleTime: Infinity,
    gcTime: 0,
    retry: false,
  });
  const settingsChanged = search.error instanceof ApiError && search.error.status === 412;
  useEffect(() => {
    if (settingsChanged) onSettingsChanged();
  }, [settingsChanged, onSettingsChanged]);
  const results = search.isError || search.isFetching ? undefined : search.data?.results;

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (checking || settingsChanged || download.accountChanged) return;
    const form = event.currentTarget;
    const input = form.elements.namedItem("q") as HTMLInputElement;
    const q = input.value.trim();
    const invalid = /magnet:\?/i.test(q)
      ? t(
          "请输入资源名称或关键词。磁力链接无需搜索。",
          "Enter a title or keywords. A magnet link already identifies the resource.",
        )
      : !q || Array.from(q).length > 120
        ? t(
            "请输入 1 至 120 字的搜索关键词。",
            "Enter 1–120 characters of search keywords.",
          )
        : "";
    if (invalid) {
      input.setCustomValidity(invalid);
      input.reportValidity();
      return;
    }
    const filters = new FormData(form);
    const limit = Number(filters.get("limit"));
    const provider = String(filters.get("provider") || "") || undefined;
    if (provider && !engines.some((engine) => engine.id === provider)) return;
    onSearch();
    if (submitted?.q === q && submitted.limit === limit && submitted.provider === provider) {
      if (!search.isFetching) void search.refetch();
    } else setSubmitted({ q, limit, provider });
  }

  if (download.accountChanged) return download.controls;

  return (
    <>
      <search aria-label={t("磁力搜索", "Magnet search")}>
        <form className="resource-form" onSubmit={submit}>
          <div className="resource-fields">
            <label className="resource-query" htmlFor={formId}>
              {t("磁力搜索关键词", "Magnet search keywords")}
              <input
                id={formId}
                type="search"
                name="q"
                dir="auto"
                disabled={checking}
                required
                enterKeyHint="search"
                autoComplete="off"
                onChange={(event) => event.target.setCustomValidity("")}
              />
            </label>
            <label className="resource-source">
              {t("搜索引擎", "Search engine")}
              <select name="provider" defaultValue="" disabled={checking}>
                <option value="">{t("全部引擎", "All engines")}</option>
                {engines.map((engine) => <option key={engine.id} value={engine.id}>{resourceEngineName(engine, t)}</option>)}
              </select>
            </label>
            <label className="resource-limit">
              {t("结果上限", "Result limit")}
              <input
                type="number"
                name="limit"
                min={1}
                max={20}
                disabled={checking}
                required
                defaultValue={10}
                inputMode="numeric"
              />
            </label>
            <button type="submit" className="primary" disabled={checking || settingsChanged}>
              <Search size={17} aria-hidden />
              {t("搜索", "Search")}
            </button>
          </div>
        </form>
      </search>
      {checking && <Waiting>{t("正在核对搜索设置…", "Checking search settings…")}</Waiting>}
      {!checking && !settingsChanged && submitted && (
        <section
          className="resource-results"
          aria-labelledby={`${formId}-results`}
        >
          <header>
            <h2 id={`${formId}-results`}>
              {t(`“${submitted.q}”的搜索结果`, `Results for “${submitted.q}”`)}
            </h2>
            {results && (
              <small role="status">
                {t(
                  `${results.length} 条结果`,
                  `${results.length} ${results.length === 1 ? "result" : "results"}`,
                )}
              </small>
            )}
          </header>
          {search.isPending && (
            <ListSkeleton variant="cards" count={Math.min(submitted.limit, 3)}
              label={t("正在搜索磁力…", "Searching for magnets…")} />
          )}
          {search.isError && (
            <Problem retry={() => void search.refetch()}>
              {searchError(search.error, t)}
            </Problem>
          )}
          {results && search.data?.partial && (
            <p role="status">
              {t(
                "部分来源或资源详情暂时不可用，已显示可用结果。",
                "Some sources or details could not be loaded. Available results are shown below.",
              )}
            </p>
          )}
          {results?.length === 0 && (
            <p>
              {t(
                "没有找到匹配资源。请更换关键词或调整筛选条件。",
                "No matches found. Try different keywords or adjust the filters.",
              )}
            </p>
          )}
          {!!results?.length && (
            <ul className="resource-list" role="list">
              {results.map((item) => (
                <li key={JSON.stringify([item.provider, item.id])}>
                  <header>
                    <h3 dir="auto">{item.title}</h3>
                    <p className="resource-meta">{[item.provider, ...item.sources ?? []]
                      .map((name) => name === "DMHY" ? t("动漫花园", "DMHY") : name === "Mikan" ? t("蜜柑计划", "Mikan") : name)
                      .join(" · ")}</p>
                  </header>
                  {item.variants.map((variant) => {
                    const { magnet } = variant;
                    const details = [
                      variant.size,
                      variant.seeds != null &&
                        t(`做种 ${variant.seeds}`, `${variant.seeds} seeds`),
                      variant.peers != null &&
                        t(`节点 ${variant.peers}`, `${variant.peers} peers`),
                    ].filter(Boolean);
                    return (
                      <div
                        className="resource-variant"
                        key={magnet}
                        role="group"
                        aria-label={[item.title, variant.size]
                          .filter(Boolean)
                          .join(" · ")}
                      >
                        {details.length > 0 && (
                          <small className="resource-meta">
                            {details.join(" · ")}
                          </small>
                        )}
                        <div className="resource-actions">
                          <CopyMagnet magnet={magnet} />
                          {permissions?.enabled.has("magnet-player") && (
                            <button
                              type="button"
                              className="text-action"
                              onClick={() =>
                                navigate("/magnet", { state: { magnet } })
                              }
                            >
                              <Play size={16} aria-hidden />
                              {t("打开播放器", "Open player")}
                            </button>
                          )}
                          {download.targets.length > 0 && (
                            <button
                              type="button"
                              className="secondary"
                              disabled={download.busy}
                              onClick={(event) => {
                                // A fast acknowledgement can arrive between the two clicks of a double-click.
                                if (event.detail <= 1) download.start(magnet);
                              }}
                              onKeyDown={(event) => {
                                if (event.repeat && event.key === "Enter")
                                  event.preventDefault();
                              }}
                            >
                              <Download size={16} aria-hidden />
                              {download.targets.length === 1
                                ? t(
                                    `下载到「${download.targets[0].name}」`,
                                    `Download to ${download.targets[0].name}`,
                                  )
                                : t(
                                    "选择下载实例",
                                    "Choose download instance",
                                  )}
                            </button>
                          )}
                        </div>
                        <TorrentHealth user={user} magnet={magnet} />
                      </div>
                    );
                  })}
                </li>
              ))}
            </ul>
          )}
        </section>
      )}
      {!checking && !settingsChanged && download.controls}
    </>
  );
}

function ResourceSearchPage({ user }: { user: string }) {
  const t = useText();
  const { list, permissions } = usePlugins();
  const [params] = useSearchParams();
  const showSettings = params.get("tab") === "settings";
  const accountChanged = useDownloadAccountChanged(user);
  const enabled = permissions?.enabled.has("resource-search") === true;
  const { settings, saving, version } = useResourceSearchSettings(user, !accountChanged && (showSettings || enabled));
  const [searchSettingsChanged, setSearchSettingsChanged] = useState(false);
  const onSettingsChanged = useCallback(() => {
    setSearchSettingsChanged(true);
    refreshResourceSearchSettings(user);
  }, [user]);
  const config = settings.data;
  const engines = config?.engines.filter((engine) => engine.available &&
    (!engine.adult || config.adultConfirmed) && config.selectedEngines.includes(engine.id)) ?? [];
  const configProblem = settings.isError && (
    <Problem retry={() => void settings.refetch()}>
      {t("无法读取搜索设置。请重试。", "Could not load search settings. Try again.")}
    </Problem>
  );
  const reading = <Waiting>{t("正在读取搜索设置…", "Loading search settings…")}</Waiting>;

  function renderContent() {
    if (accountChanged) return <DownloadAccountChanged />;
    if (showSettings) return config ? (
      <>
        <ResourceSearchSettings user={user} config={config} saving={saving} blocked={settings.isFetching || settings.isError} />
        {configProblem}
      </>
    ) : configProblem || (
      <section className="resource-engines">
        <h2>{t("搜索引擎", "Search engines")}</h2>
        <ListSkeleton label={t("正在读取搜索设置…", "Loading search settings…")} />
      </section>
    );
    if (list.isPending) return <Waiting />;
    if (list.isError) return <Problem retry={list.refetch}>{message(list.error)}</Problem>;
    if (!enabled) return (
      <p>
        {t(
          "启用资源搜索插件即可搜索磁力链接。",
          "Enable the Resource search plugin to search for magnets.",
        )}{" "}
        <Link className="text-action" to="/plugins">
          {t("管理插件", "Manage plugins")}
        </Link>
      </p>
    );
    if (saving) return <Waiting>{t("正在同步搜索设置…", "Syncing search settings…")}</Waiting>;
    if (!config || settings.isError) return configProblem || reading;
    if (!engines.length) return settings.isFetching ? reading : (
      <p>
        {t("请先在搜索设置中勾选至少一个可用引擎。", "Select at least one available engine in search settings.")}
      </p>
    );
    return <ResourceResults
      key={JSON.stringify([config.revision, version, engines.map((engine) => engine.id)])}
      user={user}
      revision={config.revision}
      engines={engines}
      checking={settings.isFetching}
      onSettingsChanged={onSettingsChanged}
      onSearch={() => setSearchSettingsChanged(false)}
    />;
  }

  return (
    <div className="resource-page">
      <header className="page-intro">
        <h1>{showSettings ? t("资源搜索设置", "Resource search settings") : t("资源搜索", "Resource search")}</h1>
        {!accountChanged && (showSettings ? (
          <Link className="text-action" to="/resources">
            <ArrowLeft size={17} aria-hidden />{t("返回搜索", "Back to search")}
          </Link>
        ) : (
          <Link className="text-action" to="/resources?tab=settings">
            <Settings size={17} aria-hidden />{t("搜索设置", "Search settings")}
          </Link>
        ))}
      </header>
      {!showSettings && !accountChanged && enabled && searchSettingsChanged && (
        <p className="resource-settings-changed" role="status">
          {t("搜索设置已更新。请重新搜索。", "Search settings have changed. Run the search again.")}
        </p>
      )}
      {renderContent()}
    </div>
  );
}

export default function ResourceSearch() {
  const { user } = usePlugins();
  return <ResourceSearchPage key={user} user={user} />;
}
