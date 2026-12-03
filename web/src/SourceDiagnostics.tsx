import { useState } from "react";
import { RefreshCw } from "lucide-react";
import { useMutation, useQuery } from "@tanstack/react-query";
import {
  api,
  ApiError,
  client,
  message,
  post,
  query,
  useApi,
  type Session,
  type Source,
} from "./api";
import { useLang, useText } from "./preferences";
import { usePlugins } from "./plugins";
import { ListSkeleton } from "./ListSkeleton";
import "./diagnostics.css";
import { Problem } from "./ui";

type Probe = {
  sourceName: string;
  durationMs: number;
  resultCount: number;
  matchRate: number;
  topMatches: string[];
};
type CacheStats = {
  total: number;
  bytes: number;
  maxBytes: number;
  expired: number;
  search?: number;
  live?: number;
  vod?: number;
  backend?: "memory" | "redis";
  remoteHits?: number;
  remoteErrors?: number;
};
type Refreshed = {
  sources: { key: string; channelNumber?: number; error?: string }[];
};

function SourceTest() {
  const t = useText();
  const { user, permissions, list: plugins } = usePlugins();
  const sources = useApi<{ sources: (Source & { disabled: boolean })[] }>(
    "/api/source-test/sources",
  );
  const [key, setKey] = useState("");
  const [term, setTerm] = useState("");
  const visible = sources.data?.sources.filter(s => permissions?.playback.keys.has(s.key)) ?? [];
  const selected = visible.find(s => s.key === key)?.key ?? visible[0]?.key ?? "";
  const path = query("/api/source-test", { source: selected, q: term.trim() });
  const probe = useQuery({
    queryKey: [path, user],
    queryFn: ({ signal }) => api<Probe>(path, { signal }),
    enabled: false,
    retry: false,
    gcTime: 0,
  });
  return (
    <section className="admin-section">
      <h2>{t("影视源检测", "Test a video source")}</h2>
      {sources.isPending || plugins.isPending ? (
        <ListSkeleton count={1} label={t("正在读取可检测的影视源…", "Loading video sources to test…")} />
      ) : plugins.isError ? (
        <Problem retry={plugins.refetch}>{message(plugins.error)}</Problem>
      ) : sources.isError ? (
        <Problem retry={() => sources.refetch()}>
          {message(sources.error)}
        </Problem>
      ) : visible.length === 0 ? (
        <p>
          {t(
            "当前账号没有可检测的影视源。",
            "This account has no video sources available to test.",
          )}
        </p>
      ) : (
        <form
          className="inline-form"
          onSubmit={(e) => {
            e.preventDefault();
            if (selected && term.trim()) void probe.refetch();
          }}
        >
          <label>
            {t("影视源", "Video source")}{" "}
            <select
              value={selected}
              onChange={(e) => setKey(e.target.value)}
              disabled={probe.isFetching}
            >
              {visible.map((s) => (
                <option key={s.key} value={s.key}>
                  {s.name}
                  {s.disabled ? t("（已停用）", " (disabled)") : ""}
                </option>
              ))}
            </select>
          </label>
          <label>
            {t("搜索词", "Search term")}{" "}
            <input
              required
              value={term}
              onChange={(e) => setTerm(e.target.value)}
              disabled={probe.isFetching}
            />
          </label>
          <button
            className="secondary"
            disabled={probe.isFetching || !term.trim() || !selected}
          >
            {probe.isFetching
              ? t("正在检测…", "Testing…")
              : t("测试搜索", "Test search")}
          </button>
        </form>
      )}
      {probe.isError && <Problem>{message(probe.error)}</Problem>}
      {probe.isSuccess && (
        <div className="diagnostic-result" role="status">
          <p>
            {probe.data.sourceName} · {probe.data.durationMs} {t("毫秒", "ms")}{" "}
            · {probe.data.resultCount}{" "}
            {t("条结果", probe.data.resultCount === 1 ? "result" : "results")} ·{" "}
            {Math.round(probe.data.matchRate * 100)}%{" "}
            {t("标题匹配", "title match")}
          </p>
          {probe.data.topMatches.length > 0 && (
            <p>{probe.data.topMatches.join(" · ")}</p>
          )}
        </div>
      )}
    </section>
  );
}
function Cache() {
  const t = useText();
  const stats = useApi<{ data: CacheStats }>("/api/admin/cache");
  const data = stats.data?.data;
  const number = new Intl.NumberFormat(useLang(), { maximumFractionDigits: 2 });
  const clear = useMutation({
    mutationFn: (kind: string) =>
      api(query("/api/admin/cache", { type: kind }), { method: "DELETE" }),
    onSettled: () => {
      void client.invalidateQueries({ queryKey: ["/api/admin/cache"] });
    },
  });
  const [kind, setKind] = useState("expired");
  const unavailable =
    clear.error instanceof ApiError && clear.error.status === 503;
  return (
    <section className="admin-section catalog-cache">
      <h2>{t("目录缓存", "Catalog cache")}</h2>
      {stats.isPending && <ListSkeleton variant="cards" count={2} label={t("正在读取目录缓存统计…", "Loading catalog cache metrics…")} />}
      {stats.isError && (
        <Problem retry={() => stats.refetch()}>{message(stats.error)}</Problem>
      )}
      {data && (
        <>
          <h3>{t("本进程内存缓存", "In-process memory cache")}</h3>
          <dl className="cache-metrics">
            {[
              [t("条目总数", "Total entries"), data.total],
              [t("已过期", "Expired"), data.expired],
              [t("搜索", "Search"), data.search],
              [t("直播", "Live TV"), data.live],
              [t("点播", "Video catalog"), data.vod],
            ].map(
              ([label, value]) =>
                typeof value === "number" && (
                  <div key={label}>
                    <dt>{label}</dt>
                    <dd>{number.format(value)}</dd>
                  </div>
                ),
            )}
            <div>
              <dt>{t("已用 / 上限", "Used / limit")}</dt>
              <dd>
                {number.format(data.bytes / 1048576)} /{" "}
                {number.format(data.maxBytes / 1048576)} {t("兆字节", "MiB")}
              </dd>
            </div>
          </dl>
          <h3>{t("共享缓存", "Shared cache")}</h3>
          <p>
            {data.backend === "redis"
              ? t(
                  "已配置 Redis。Redis 不可用时，目录查询回退到本进程内存缓存。",
                  "Redis is configured. Catalog lookups fall back to this process’s memory cache when Redis is unavailable.",
                )
              : data.backend === "memory"
                ? t(
                    "仅使用本进程内存缓存。",
                    "This server uses only the in-process memory cache.",
                  )
                : t(
                    "此版本的服务端未提供共享缓存信息。",
                    "This server version does not report shared cache details.",
                  )}
          </p>
          {data.backend === "redis" && (
            <dl className="cache-metrics">
              <div>
                <dt>{t("Redis 累计命中", "Total Redis hits")}</dt>
                <dd>
                  {data.remoteHits == null
                    ? "—"
                    : number.format(data.remoteHits)}
                </dd>
              </div>
              <div>
                <dt>{t("Redis 累计错误", "Total Redis errors")}</dt>
                <dd>
                  {data.remoteErrors == null
                    ? "—"
                    : number.format(data.remoteErrors)}
                </dd>
              </div>
            </dl>
          )}
          <form
            className="inline-form"
            onSubmit={(e) => {
              e.preventDefault();
              clear.mutate(kind);
            }}
          >
            <label>
              {t("清理范围", "Clear cache entries")}{" "}
              <select
                value={kind}
                onChange={(e) => {
                  setKind(e.target.value);
                  clear.reset();
                }}
                disabled={clear.isPending}
              >
                <option value="expired">{t("已过期", "Expired")}</option>
                <option value="search">{t("搜索", "Search")}</option>
                <option value="vod">{t("点播目录", "Video catalog")}</option>
                <option value="live">
                  {t("直播与节目单", "Live TV and guides")}
                </option>
                <option value="all">
                  {t("全部缓存", "All catalog entries")}
                </option>
              </select>
            </label>
            <button className="secondary" disabled={clear.isPending}>
              {clear.isPending
                ? t("正在清理…", "Clearing…")
                : clear.isError
                  ? t("重试清理", "Retry clearing")
                  : t("清理缓存", "Clear cache")}
            </button>
          </form>
        </>
      )}
      {clear.isError && (
        <Problem>
          {unavailable
            ? data?.backend === "redis"
              ? t(
                  "未能确认清理完成（503）。请检查 Redis 连接后重试。",
                  "Could not confirm the clear operation (503). Check the Redis connection and retry.",
                )
              : t(
                  "缓存清理服务暂不可用（503），请稍后重试。",
                  "Cache clearing is temporarily unavailable (503). Try again shortly.",
                )
            : message(clear.error)}
        </Problem>
      )}
      {clear.isSuccess && (
        <p role="status">
          {t(
            "已完成所选范围的缓存清理。",
            "Finished clearing the selected cache scope.",
          )}
        </p>
      )}
    </section>
  );
}
type HttpMetrics = {
  requests: number;
  headers: number;
  statuses: number[];
  headerMicros: number;
  maxHeaderMicros: number;
  bytes: number;
};
type UpstreamMetrics = {
  ok: number;
  failed: number;
  bytes: number;
  cacheHits: number;
  joined: number;
};
type PerformanceData = {
  bucketCount: number;
  bucketSeconds: number;
  domainLimit: number;
  http: HttpMetrics;
  routes: Record<string, HttpMetrics>;
  upstreams: Record<string, UpstreamMetrics>;
};
function Performance() {
  const t = useText(),
    lang = useLang();
  const metrics = useApi<{ data: PerformanceData }>("/api/admin/performance");
  const labels: Record<string, string> = {
    media: t("媒体中继", "Media relay"),
    live: t("直播", "Live TV"),
    catalog: t("目录与搜索", "Catalog and search"),
    admin: t("管理", "Administration"),
    health: t("健康检查", "Health checks"),
    api: t("其他接口", "Other API endpoints"),
    web: t("网页与静态文件", "Web and assets"),
  };
  const number = new Intl.NumberFormat(lang, { maximumFractionDigits: 1 });
  const bytes = (n: number) =>
    n < 1024
      ? `${number.format(n)} ${t("字节", "B")}`
      : n < 1048576
        ? `${number.format(n / 1024)} ${t("千字节", "KiB")}`
        : n < 1073741824
          ? `${number.format(n / 1048576)} ${t("兆字节", "MiB")}`
          : `${number.format(n / 1073741824)} ${t("吉字节", "GiB")}`;
  const latency = (row: HttpMetrics) =>
    row.headers
      ? `${number.format(row.headerMicros / row.headers / 1000)} ${t("毫秒", "ms")}`
      : "—";
  const data = metrics.data?.data;
  const routes = Object.entries(data?.routes ?? {}).sort(
    (a, b) => b[1].requests - a[1].requests,
  );
  const domains = Object.entries(data?.upstreams ?? {}).sort(
    (a, b) =>
      b[1].ok +
      b[1].failed +
      b[1].cacheHits +
      b[1].joined -
      (a[1].ok + a[1].failed + a[1].cacheHits + a[1].joined),
  );
  return (
    <section className="admin-section monitoring">
      <div className="section-head">
        <div>
          <h2>{t("性能与流量", "Performance and traffic")}</h2>
          {data && (
            <p className="monitoring-period">
              {t(
                `最近 ${number.format((data.bucketCount * data.bucketSeconds) / 60)} 分钟，服务重启后重新统计。`,
                `Last ${number.format((data.bucketCount * data.bucketSeconds) / 60)} minutes. Totals reset on restart.`,
              )}
            </p>
          )}
        </div>
        <button
          className="secondary"
          disabled={metrics.isFetching}
          onClick={() => metrics.refetch()}
        >
          <RefreshCw size={15} aria-hidden="true" />
          {t("刷新统计", "Refresh metrics")}
        </button>
      </div>
      {metrics.isPending ? (
        <ListSkeleton variant="cards" count={2} label={t("正在读取性能与流量统计…", "Loading performance and traffic metrics…")} />
      ) : metrics.isError ? (
        <Problem retry={() => metrics.refetch()}>
          {message(metrics.error)}
        </Problem>
      ) : (
        data && (
          <>
            <dl className="monitoring-overview">
              {[
                [
                  t("请求总数", "HTTP requests"),
                  number.format(data.http.requests),
                ],
                [
                  t("平均响应头延迟", "Mean header latency"),
                  latency(data.http),
                ],
                [
                  t("最大响应头延迟", "Max header latency"),
                  `${number.format(data.http.maxHeaderMicros / 1000)} ${t("毫秒", "ms")}`,
                ],
                [
                  t("响应体流量", "Response body traffic"),
                  bytes(data.http.bytes),
                ],
              ].map(([label, value]) => (
                <div key={label}>
                  <dt>{label}</dt>
                  <dd>{value}</dd>
                </div>
              ))}
            </dl>
            <p className="monitoring-status">
              {data.http.statuses.map((n, i) => (
                <span key={i}>
                  {
                    [
                      t("信息", "Informational"),
                      t("成功", "Success"),
                      t("重定向", "Redirect"),
                      t("客户端错误", "Client error"),
                      t("服务端错误", "Server error"),
                    ][i]
                  }{" "}
                  <strong>{number.format(n)}</strong>
                </span>
              ))}
            </p>
            {!!routes.length && (
              <div
                className="monitoring-table"
                tabIndex={0}
                role="region"
                aria-label={t("按路由分类", "By route class")}
              >
                <table>
                  <caption>{t("按路由分类", "By route class")}</caption>
                  <thead>
                    <tr>
                      {[
                        t("类别", "Class"),
                        t("请求", "Requests"),
                        t("平均延迟", "Mean latency"),
                        t("响应体", "Body traffic"),
                      ].map((s) => (
                        <th key={s} scope="col">
                          {s}
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {routes.map(([key, row]) => (
                      <tr key={key}>
                        <th scope="row">{labels[key] || key}</th>
                        <td>{number.format(row.requests)}</td>
                        <td>{latency(row)}</td>
                        <td>{bytes(row.bytes)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
            <div
              className="monitoring-table"
              tabIndex={0}
              role="region"
              aria-label={t("目录上游", "Catalog upstreams")}
            >
              <table>
                <caption>{t("目录上游", "Catalog upstreams")}</caption>
                <thead>
                  <tr>
                    {[
                      t("请求域名", "Requested host"),
                      t("成功", "OK"),
                      t("失败", "Failed"),
                      t("已读取", "Body read"),
                      t("缓存命中", "Cache hits"),
                      t("合并等待", "Coalesced"),
                    ].map((s) => (
                      <th key={s} scope="col">
                        {s}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {domains.map(([host, row]) => (
                    <tr key={host}>
                      <th scope="row">
                        {host === "(other)"
                          ? t("其他域名", "Other hosts")
                          : host}
                      </th>
                      <td>{number.format(row.ok)}</td>
                      <td>{number.format(row.failed)}</td>
                      <td>{bytes(row.bytes)}</td>
                      <td>{number.format(row.cacheHits)}</td>
                      <td>{number.format(row.joined)}</td>
                    </tr>
                  ))}
                  {!domains.length && (
                    <tr>
                      <td colSpan={6}>
                        {t(
                          "本窗口暂无目录访问。",
                          "No catalog reads in this window.",
                        )}
                      </td>
                    </tr>
                  )}
                </tbody>
              </table>
            </div>
            <details className="monitoring-note">
              <summary>{t("统计口径", "How traffic is counted")}</summary>
              <p>
                {t(
                  "流量为服务器发出的响应正文大小，启用压缩时按压缩后的大小统计。浏览器直连、双向连接的消息帧和传输开销不计入。目录请求完成后按最初请求的域名统计，包含重定向。",
                  "Traffic counts response body bytes after compression. Browser connections to sources, WebSocket frames and transfer overhead are excluded. Completed catalog reads count towards the original host, including redirects.",
                )}
              </p>
            </details>
          </>
        )
      )}
    </section>
  );
}
export default function SourceDiagnostics() {
  const t = useText();
  const session = useApi<Session>("/api/session");
  const sources = useApi<{ data: Source[] }>("/api/live/sources");
  const refresh = useMutation({
    mutationFn: () => post<Refreshed>("/api/admin/live/refresh", {}),
    onSuccess: () =>
      client.invalidateQueries({
        predicate: (q) => String(q.queryKey[0]).startsWith("/api/live/"),
      }),
  });
  return (
    <div className="diagnostics-view">
      <Performance />
      <div className="diagnostic-tools">
        <SourceTest />
        {sources.isPending ? (
          <ListSkeleton count={1} label={t("正在读取直播源…", "Loading live TV sources…")} />
        ) : sources.isError ? (
          <Problem retry={() => sources.refetch()}>
            {message(sources.error)}
          </Problem>
        ) : (
          !!sources.data?.data.length && (
            <section className="admin-section">
              <h2>{t("直播源", "Live TV sources")}</h2>
              <p>
                {t(
                  `已配置 ${sources.data.data.length} 个直播源。`,
                  `${sources.data.data.length} live ${sources.data.data.length === 1 ? "source" : "sources"} configured.`,
                )}
              </p>
              <button
                className="secondary"
                onClick={() => refresh.mutate()}
                disabled={refresh.isPending}
              >
                {refresh.isPending
                  ? t("正在刷新…", "Refreshing…")
                  : t("刷新频道列表", "Refresh channel lists")}
              </button>
              {refresh.isError && <Problem>{message(refresh.error)}</Problem>}
              {refresh.isSuccess && (
                <ul aria-live="polite">
                  {refresh.data.sources.map((s) => (
                    <li key={s.key}>
                      {sources.data.data.find((source) => source.key === s.key)
                        ?.name || s.key}{" "}
                      ·{" "}
                      {s.error
                        ? t("刷新失败", "Refresh failed")
                        : `${s.channelNumber ?? 0} ${t("个频道", "channels")}`}
                    </li>
                  ))}
                </ul>
              )}
            </section>
          )
        )}
        {session.data?.role === "owner" && <Cache />}
      </div>
    </div>
  );
}
