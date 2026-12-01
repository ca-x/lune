import { useId, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { Link, useNavigate } from "react-router-dom";
import {
  ArrowUpRight,
  Copy,
  Disc3,
  Download,
  Film,
  Magnet,
  Play,
  Search,
} from "lucide-react";
import { ApiError, message, query } from "./api";
import { downloadApi, DownloadAccountChanged, useDownloadAction } from "./DownloadAction";
import { useDownloadAccountChanged } from "./downloadAccount";
import { usePlugins } from "./plugins";
import { useLang, useText } from "./preferences";
import { Problem, Waiting } from "./ui";
import "./resource-search.css";

type Kind = "movie" | "magnet" | "music";
type Variant = {
  magnet: string;
  quality?: string;
  codec?: string;
  size?: string;
  seeds?: number;
  peers?: number;
};
type Resource = {
  id: string;
  provider: string;
  title: string;
  variants: Variant[];
  year?: number;
  language?: string;
  imdbId?: string;
  rating?: number;
  artist?: string;
  releaseDate?: string;
  trackCount?: number;
  officialUrl?: string;
};
type SearchResponse = { kind: Kind; partial: boolean; results: Resource[] };
type SearchParams = { kind: Kind; q: string; limit: number; quality?: string };
type Text = (zh: string, en: string) => string;
const kinds = [
  { id: "movie", zh: "电影", en: "Movies", icon: Film },
  { id: "magnet", zh: "磁力", en: "Magnets", icon: Magnet },
  { id: "music", zh: "音乐", en: "Music", icon: Disc3 },
] as const;
const qualities = ["480p", "720p", "1080p", "1080p.x265", "2160p", "3D"];

function searchError(error: unknown, t: Text) {
  const status = error instanceof ApiError ? error.status : 0;
  switch (status) {
    case 400:
      return t(
        "请检查关键词和筛选条件。",
        "Check the keywords and search filters.",
      );
    case 401:
    case 409:
      return t(
        "登录账号已变更，请刷新页面。",
        "Your session has changed. Reload this page.",
      );
    case 403:
      return t(
        "此账号当前无法使用资源搜索。",
        "Resource search is unavailable for this account.",
      );
    case 502:
      return t(
        "资源来源暂时无法返回结果。",
        "The source could not return search results.",
      );
    case 503:
      return t(
        "搜索服务正忙，请稍后重试。",
        "Search is busy. Try again shortly.",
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

function albumUrl(value?: string) {
  if (!value) return;
  try {
    const url = new URL(value);
    if (url.protocol === "https:" && !url.username && !url.password)
      return url.href;
  } catch {
    /* An album can still be listed without a link. */
  }
}

function ResourceResults({ user }: { user: string }) {
  const t = useText(),
    lang = useLang(),
    navigate = useNavigate(),
    formId = useId();
  const { permissions } = usePlugins();
  const download = useDownloadAction("resource-search");
  const [kind, setKind] = useState<Kind>("movie");
  const [submitted, setSubmitted] = useState<SearchParams>();
  const search = useQuery({
    queryKey: ["resource-search", user, submitted, lang],
    enabled: !!submitted && !download.accountChanged,
    queryFn: ({ signal }) =>
      downloadApi<SearchResponse>(
        user,
        query("/api/resource-search", {
          ...submitted,
          expectedUser: user,
          lang,
        }),
        { signal },
      ),
    retry: false,
  });
  const inputLabel =
    kind === "movie"
      ? t("电影名称", "Movie title")
      : kind === "music"
        ? t("艺人或专辑", "Artist or album")
        : t("磁力搜索关键词", "Magnet search keywords");
  const results =
    submitted && search.isSuccess ? search.data.results : undefined;

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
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
    const quality = String(filters.get("quality") || "") || undefined;
    if (
      submitted?.q === q &&
      submitted.kind === kind &&
      submitted.limit === limit &&
      submitted.quality === quality
    ) {
      if (!search.isFetching) void search.refetch();
    } else setSubmitted({ kind, q, limit, quality });
  }

  if (download.accountChanged) return download.controls;

  return (
    <>
      <search aria-label={t("资源搜索", "Resource search")}>
        <form className="resource-form" onSubmit={submit}>
          <fieldset className="resource-kinds">
            <legend className="sr-only">
              {t("资源类型", "Resource type")}
            </legend>
            {kinds.map((item) => (
              <label key={item.id}>
                <input
                  type="radio"
                  className="sr-only"
                  name="kind"
                  value={item.id}
                  checked={kind === item.id}
                  onChange={() => {
                    setKind(item.id);
                    setSubmitted(undefined);
                  }}
                />
                <span>
                  <item.icon size={18} aria-hidden />
                  {t(item.zh, item.en)}
                </span>
              </label>
            ))}
          </fieldset>
          <div className="resource-fields">
            <label className="resource-query" htmlFor={formId}>
              {inputLabel}
              <input
                id={formId}
                type="search"
                name="q"
                dir="auto"
                required
                enterKeyHint="search"
                autoComplete="off"
                onChange={(event) => event.target.setCustomValidity("")}
              />
            </label>
            {kind === "movie" && (
              <label>
                {t("清晰度", "Quality")}
                <select name="quality" defaultValue="">
                  <option value="">{t("全部清晰度", "All qualities")}</option>
                  {qualities.map((value) => (
                    <option key={value}>{value}</option>
                  ))}
                </select>
              </label>
            )}
            <label className="resource-limit">
              {t("结果上限", "Result limit")}
              <input
                type="number"
                name="limit"
                min={1}
                max={20}
                required
                defaultValue={10}
                inputMode="numeric"
              />
            </label>
            <button type="submit" className="primary">
              <Search size={17} aria-hidden />
              {t("搜索", "Search")}
            </button>
          </div>
        </form>
      </search>
      {submitted && (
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
          {search.isFetching && (
            <Waiting>{t("正在搜索资源…", "Searching resources…")}</Waiting>
          )}
          {search.isError && (
            <Problem retry={() => void search.refetch()}>
              {searchError(search.error, t)}
            </Problem>
          )}
          {search.isSuccess && search.data.partial && (
            <p role="status">
              {t(
                "部分资源详情暂时不可用，已显示可用结果。",
                "Some details could not be loaded. Available results are shown below.",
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
              {results.map((item) => {
                const official =
                  kind === "music" ? albumUrl(item.officialUrl) : undefined;
                const info = [
                  item.artist,
                  item.releaseDate || item.year,
                  item.language,
                  item.rating != null &&
                    t(`评分 ${item.rating}/10`, `Rated ${item.rating}/10`),
                  item.imdbId,
                  item.trackCount != null &&
                    t(
                      `${item.trackCount} 首`,
                      `${item.trackCount} ${item.trackCount === 1 ? "track" : "tracks"}`,
                    ),
                  item.provider,
                ].filter(Boolean);
                return (
                  <li key={JSON.stringify([item.provider, item.id])}>
                    <header>
                      <div>
                        <h3 dir="auto">{item.title}</h3>
                        <p className="resource-meta">{info.join(" · ")}</p>
                      </div>
                      {official && (
                        <a
                          className="text-action"
                          href={official}
                          target="_blank"
                          rel="noopener noreferrer"
                        >
                          {t("打开专辑", "Open album")}
                          <ArrowUpRight size={16} aria-hidden />
                        </a>
                      )}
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
                          aria-label={[
                            item.title,
                            variant.quality,
                            variant.codec,
                            variant.size,
                          ]
                            .filter(Boolean)
                            .join(" · ")}
                        >
                          <div className="resource-version">
                            {(variant.quality || variant.codec) && (
                              <strong>
                                {[variant.quality, variant.codec]
                                  .filter(Boolean)
                                  .join(" · ")}
                              </strong>
                            )}
                            {details.length > 0 && (
                              <small>{details.join(" · ")}</small>
                            )}
                          </div>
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
                        </div>
                      );
                    })}
                  </li>
                );
              })}
            </ul>
          )}
        </section>
      )}
      {download.controls}
    </>
  );
}

export default function ResourceSearch() {
  const t = useText(),
    { user, list, permissions } = usePlugins();
  const accountChanged = useDownloadAccountChanged(user);
  return (
    <div className="resource-page">
      <header className="page-intro">
        <h1>{t("资源搜索", "Resource search")}</h1>
      </header>
      {accountChanged ? (
        <DownloadAccountChanged />
      ) : list.isPending ? (
        <Waiting />
      ) : list.isError ? (
        <Problem retry={list.refetch}>{message(list.error)}</Problem>
      ) : permissions?.enabled.has("resource-search") ? (
        <ResourceResults key={user} user={user} />
      ) : (
        <p>
          {t(
            "启用资源搜索插件即可搜索电影、磁力和音乐。",
            "Enable the Resource search plugin to search movies, magnets and music.",
          )}{" "}
          <Link className="text-action" to="/plugins">
            {t("管理插件", "Manage plugins")}
          </Link>
        </p>
      )}
    </div>
  );
}
