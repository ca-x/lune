import { useId, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { Link, useNavigate } from "react-router-dom";
import { Copy, Download, Play, Search } from "lucide-react";
import { ApiError, message, query } from "./api";
import { downloadApi, DownloadAccountChanged, useDownloadAction } from "./DownloadAction";
import { useDownloadAccountChanged } from "./downloadAccount";
import { usePlugins } from "./plugins";
import { useLang, useText } from "./preferences";
import { Problem, Waiting } from "./ui";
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
  title: string;
  variants: Variant[];
};
type SearchResponse = { partial: boolean; results: Resource[] };
type SearchParams = { q: string; limit: number };
type Text = (zh: string, en: string) => string;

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

function ResourceResults({ user }: { user: string }) {
  const t = useText(),
    lang = useLang(),
    navigate = useNavigate(),
    formId = useId();
  const { permissions } = usePlugins();
  const download = useDownloadAction("resource-search");
  const [submitted, setSubmitted] = useState<SearchParams>();
  const search = useQuery({
    queryKey: ["resource-search", user, submitted, lang],
    enabled: !!submitted && !download.accountChanged,
    queryFn: ({ signal }) =>
      downloadApi<SearchResponse>(
        user,
        query("/api/resource-search", {
          ...submitted,
          kind: "magnet",
          expectedUser: user,
          lang,
        }),
        { signal },
      ),
    retry: false,
  });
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
    if (submitted?.q === q && submitted.limit === limit) {
      if (!search.isFetching) void search.refetch();
    } else setSubmitted({ q, limit });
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
                required
                enterKeyHint="search"
                autoComplete="off"
                onChange={(event) => event.target.setCustomValidity("")}
              />
            </label>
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
            <Waiting>{t("正在搜索磁力…", "Searching for magnets…")}</Waiting>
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
              {results.map((item) => (
                <li key={JSON.stringify([item.provider, item.id])}>
                  <header>
                    <h3 dir="auto">{item.title}</h3>
                    <p className="resource-meta">{item.provider}</p>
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
                      </div>
                    );
                  })}
                </li>
              ))}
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
            "启用资源搜索插件即可搜索磁力链接。",
            "Enable the Resource search plugin to search for magnets.",
          )}{" "}
          <Link className="text-action" to="/plugins">
            {t("管理插件", "Manage plugins")}
          </Link>
        </p>
      )}
    </div>
  );
}
