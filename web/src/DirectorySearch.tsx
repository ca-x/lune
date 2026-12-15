import { useState } from "react";
import { query, useApi } from "./api";
import { usePlugins } from "./plugins";
import { useText } from "./preferences";
import { Problem } from "./ui";
import "./directory-search.css";

const endpoint = "/api/search/directories";
type Directory = { key: string; name: string };
type Match = { path: string; title: string };

export function DirectorySearch({ term }: { term: string }) {
  const t = useText();
  const { user, configVersion } = usePlugins();
  const scope = { expectedUser: user, expectedConfigVersion: configVersion };
  const sites = useApi<{ sites: Directory[] }>(query(endpoint, scope), !!user);
  const [source, setSource] = useState("");
  const [path, setPath] = useState("");
  const active = sites.data?.sites?.find((site) => site.key === source);
  const results = useApi<{ rows: Match[] }>(
    query(endpoint, { ...scope, source, q: term }), !!active,
  );
  const selected = results.data?.rows?.find((item) => item.path === path);
  const shares = useApi<{ links: string[] }>(
    query(endpoint, { ...scope, source, path }), !!active && !!selected,
  );
  if (!sites.data?.sites?.length) return null;
  return (
    <details className="cloud-directory">
      <summary>{t("搜索网盘目录", "Search cloud directories")}</summary>
      <p>{t("选择站点后才会发送片名。分享链接在网盘官网打开，可能需要登录。", "Only the selected site receives your search. Shares open on the provider’s website and may require sign-in.")}</p>
      <div className="filter-row">
        {sites.data.sites.map((site) => (
          <button key={site.key} type="button" aria-pressed={source === site.key}
            onClick={() => { setSource(site.key); setPath(""); }}>
            {site.name}
          </button>
        ))}
      </div>
      {active && (results.isError ? (
        <Problem retry={() => results.refetch()}>{t("目录暂时不可用", "Directory unavailable")}</Problem>
      ) : results.isPending ? (
        <p role="status">{t("正在查询目录…", "Searching directory…")}</p>
      ) : !results.data.rows.length ? (
        <p role="status">{t("没有找到匹配的条目", "No matching entries")}</p>
      ) : (
        <div className="filter-row">
          {results.data.rows.map((item) => (
            <button type="button" key={item.path} aria-pressed={item.path === path}
              onClick={() => setPath(item.path)}>{item.title}</button>
          ))}
        </div>
      ))}
      {active && selected && (shares.isError ? (
        <Problem retry={() => shares.refetch()}>{t("无法读取分享链接", "Could not load shares")}</Problem>
      ) : shares.isPending ? (
        <p role="status">{t("正在读取分享链接…", "Loading shares…")}</p>
      ) : !shares.data.links.length ? (
        <p role="status">{t("未找到可识别的分享链接", "No supported share links found")}</p>
      ) : (
        <div className="cloud-shares">
          {shares.data.links.map((link, i) => {
            const host = new URL(link).hostname;
            const provider = host === "pan.baidu.com" ? t("百度网盘", "Baidu") :
              host === "pan.quark.cn" ? t("夸克网盘", "Quark") : t("UC 网盘", "UC");
            return <a key={link} href={link} target="_blank" rel="noreferrer noopener">
              {provider} · {i + 1} ↗
            </a>;
          })}
        </div>
      ))}
    </details>
  );
}
