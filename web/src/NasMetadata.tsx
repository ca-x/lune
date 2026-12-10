import { useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { api, ApiError, query } from "./api";
import { anonymousFetch, providerDetail } from "./providerData";
import { dataRoute, useProviderRoutes, type Choice } from "./providerRoutes";
import { useProviderPoster } from "./useProviderPoster";
import { useText } from "./preferences";
import { usePluginEnabled } from "./plugins";
import { Link } from "react-router-dom";
import "./nas-metadata.css";

import type { Item } from "./nas/api";
type Props = { item: Item; owner: boolean; onMatchChanged: () => void };
type Candidate = {
  id: string;
  title: string;
  alias: string;
  year: string;
  kind: string;
  image?: string;
};
type Lookup = {
  search: { title: string; year: string | null; kind: string };
  boundId: string | null;
  matchId: string | null;
  suppressed: boolean;
  browserSearch: boolean;
  browserTarget: string | null;
  browserFallback: string | null;
  candidates: Candidate[];
};
const validId = /^[1-9]\d{0,15}$/;

// A personal proxy belongs to this browser. Only the fixed Douban target is sent to it.
async function personalSuggestions(
  result: Lookup,
  choice: Choice,
  matchPath: string,
  signal: AbortSignal,
) {
  if (!result.browserTarget || !choice.address) return result;
  let primary: Lookup;
  try {
    primary = await readPersonalSuggestions(choice.address, result.browserTarget, matchPath, signal);
  } catch (error) {
    if (signal.aborted || !result.browserFallback) throw error;
    return readPersonalSuggestions(choice.address, result.browserFallback, matchPath, signal);
  }
  if (primary.matchId || !result.browserFallback) return primary;
  try {
    const secondary = await readPersonalSuggestions(choice.address, result.browserFallback, matchPath, signal);
    const candidates = new Map(primary.candidates.map((candidate) => [candidate.id, candidate]));
    for (const candidate of secondary.candidates) candidates.set(candidate.id, candidate);
    return { ...secondary, candidates: [...candidates.values()] };
  } catch (error) {
    if (signal.aborted || primary.candidates.length === 0) throw error;
    return primary;
  }
}

async function readPersonalSuggestions(address: string, target: string, matchPath: string, signal: AbortSignal) {
  const response = await anonymousFetch(
    address + encodeURIComponent(target),
    signal,
  );
  const reader = response.body?.getReader();
  if (!reader) throw new Error("Empty Douban response");
  const decoder = new TextDecoder();
  let text = "",
    bytes = 0;
  try {
    for (;;) {
      const chunk = await reader.read();
      if (chunk.done) break;
      bytes += chunk.value.length;
      if (bytes > 256 * 1024) {
        await reader.cancel();
        throw new Error("Douban response too large");
      }
      text += decoder.decode(chunk.value, { stream: true });
    }
  } finally {
    reader.releaseLock();
  }
  return api<Lookup>(matchPath, { method: "POST", body: text + decoder.decode(), signal });
}
function isMissing(e: unknown) {
  return e instanceof ApiError
    ? e.status === 404
    : e instanceof Error && e.message === "Provider HTTP 404";
}
async function detailFor(
  id: string,
  kind: string,
  choice: Choice,
  signal: AbortSignal,
) {
  try {
    return await providerDetail("douban", id, kind, choice, signal);
  } catch (e) {
    if (!isMissing(e)) throw e;
    return providerDetail(
      "douban",
      id,
      kind === "tv" ? "movie" : "tv",
      choice,
      signal,
    );
  }
}
export default function NasMetadata(props: Props) {
  const permitted = usePluginEnabled("douban-catalog");
  return permitted === true && props.item.kind === "video" ? (
    <VideoMetadata key={props.item.id} {...props} />
  ) : null;
}
export function useNasMetadata(item: Item, active: boolean, editing = false, preview = false) {
  const routes = useProviderRoutes();
  const { key, choice } = dataRoute(routes, "douban");
  const endpoint = `/api/nas/items/${encodeURIComponent(item.id)}/metadata`;
  const folderPreview = preview && item.kind === "folder";
  const params = { source: item.sourceId, expectedUser: routes.username };
  const lookup = useQuery({
    queryKey: [...key, "nas-metadata", item.sourceId, item.id, item.metadata?.doubanId, editing, folderPreview],
    enabled: active && routes.acceleration.doubanData !== undefined,
    retry: false,
    staleTime: 120_000,
    refetchOnWindowFocus: false,
    queryFn: async ({ signal }) => {
      const result = await api<Lookup>(query(endpoint, {
        ...params,
        route: choice.mode,
        candidates: editing ? "true" : undefined,
        preview: folderPreview ? "true" : undefined,
      }), { signal });
      return result.browserSearch ? personalSuggestions(result, choice, query(`${endpoint}/match`, {
        ...params,
        route: choice.mode,
        preview: folderPreview ? "true" : undefined,
      }), signal) : result;
    },
  });
  const result = lookup.data;
  const match = result?.matchId;
  const hit = result?.candidates.find((c) => c.id === match);
  const kind = hit?.kind || result?.search.kind || "movie";
  const detail = useQuery({
    queryKey: [...key, "nas-detail", match, kind],
    enabled: active && !!match && (!preview || !hit?.image),
    retry: false,
    staleTime: 120_000,
    refetchOnWindowFocus: false,
    queryFn: ({ signal }) => detailFor(match!, kind, choice, signal),
  });
  const poster = useProviderPoster(detail.data?.image || hit?.image || "", "douban");
  return { lookup, result, match, kind, detail, poster, hit, endpoint, params };
}

function VideoMetadata({ item, owner, onMatchChanged }: Props) {
  const t = useText();
  const cache = useQueryClient();
  const [editing, edit] = useState(false), [id, setId] = useState("");
  const { lookup, result, match, kind, detail, poster, endpoint, params } = useNasMetadata(item, true, editing);
  const change = useMutation({
    mutationFn: (doubanId: string | null) =>
      api(query(endpoint, params), {
        method: "POST",
        body: JSON.stringify({ doubanId }),
      }),
    onSuccess: async () => {
      setId("");
      onMatchChanged();
      await cache.invalidateQueries({ predicate: ({ queryKey }) => queryKey.includes("nas-metadata") && queryKey.includes(item.id) });
    },
  });
  function save(e: FormEvent) {
    e.preventDefault();
    if (validId.test(id.trim())) change.mutate(id.trim());
  }
  const pending = change.isPending;
  return (
    <section
      className="nas-metadata"
      aria-label={t("豆瓣资料", "Douban metadata")}
    >
      {lookup.isPending && (
        <p role="status">
          {t("正在匹配豆瓣条目…", "Looking up this title on Douban…")}
        </p>
      )}
      {result && !detail.data && (
        <p className="nas-metadata-query">
          {[result.search.title, result.search.year]
            .filter(Boolean)
            .join(" · ")}
        </p>
      )}
      {match && detail.isPending && (
        <p role="status">{t("正在读取影片资料…", "Loading title details…")}</p>
      )}
      {detail.data && (
        <div className="nas-metadata-subject">
          {poster && <img src={poster} alt="" referrerPolicy="no-referrer" />}
          <div>
            <h3>{detail.data.title}</h3>
            <p>
              {[
                detail.data.date,
                detail.data.rating &&
                  t(
                    `豆瓣 ${detail.data.rating} 分`,
                    `Douban rating ${detail.data.rating}`,
                  ),
              ]
                .filter(Boolean)
                .join(" · ")}
            </p>
            {detail.data.summary && <p dir="auto">{detail.data.summary}</p>}
            <a
              className="text-action"
              href={`https://movie.douban.com/subject/${match}/`}
              target="_blank"
              rel="noreferrer"
            >
              {t("在豆瓣查看", "View on Douban")}
            </a>
          </div>
        </div>
      )}
      {(lookup.isError || detail.isError) && (
        <div role="status">
          <p>
            {t(
              "豆瓣资料暂时无法载入，文件仍可播放。",
              "Douban details are unavailable. You can still play the file.",
            )}
          </p>
          <button
            type="button"
            className="text-action"
            onClick={() =>
              void (lookup.isError ? lookup.refetch() : detail.refetch())
            }
          >
            {t("重试", "Retry")}
          </button>
          {" · "}
          <Link className="text-action" to="/play-stats?section=settings">
            {t("本地线路设置", "Local route settings")}
          </Link>
        </div>
      )}
      {result && !match && (
        <p role="status">
          {result.suppressed
            ? t(
                "此文件已解除豆瓣关联。",
                "The Douban link was removed for this file.",
              )
            : result.candidates.length
              ? t("请确认下列候选条目。", "Review the candidate titles below.")
              : t("未找到匹配的豆瓣条目。", "No matching Douban title found.")}
        </p>
      )}
      {!!result?.candidates.length && (editing || !match) && (
        <ul className="nas-metadata-hits">
          {result.candidates.map((c) => (
            <li key={c.id}>
              <a
                href={`https://movie.douban.com/subject/${c.id}/`}
                target="_blank"
                rel="noreferrer"
              >
                {c.title}
                {c.year && ` (${c.year})`}
              </a>
              {owner && (
                <button
                  type="button"
                  className="text-action"
                  disabled={pending}
                  aria-label={t(
                    `关联 ${c.title} ${c.year}`,
                    `Link ${c.title} ${c.year}`,
                  )}
                  onClick={() => change.mutate(c.id)}
                >
                  {t("关联", "Link")}
                </button>
              )}
            </li>
          ))}
        </ul>
      )}
      {owner && (
        <>
          <button
            type="button"
            className="text-action"
            aria-expanded={editing}
            onClick={() => edit(!editing)}
          >
            {editing
              ? t("收起更正选项", "Close correction options")
              : t("更正豆瓣关联", "Correct Douban match")}
          </button>
          {editing && (
            <form onSubmit={save}>
              <label>
                {t("豆瓣条目 ID", "Douban subject ID")}
                <input
                  inputMode="numeric"
                  pattern="[1-9][0-9]{0,15}"
                  maxLength={16}
                  required
                  value={id}
                  onChange={(e) => setId(e.target.value)}
                />
              </label>
              <button className="secondary" disabled={pending} type="submit">
                {t("保存关联", "Save match")}
              </button>
              {(result?.matchId || item.metadata?.doubanId) && (
                <button
                  type="button"
                  className="text-action"
                  disabled={pending}
                  onClick={() => change.mutate(null)}
                >
                  {t("解除关联", "Remove match")}
                </button>
              )}
              <small>
                {t(
                  "此更正适用于所有能查看该文件的账号。",
                  "This correction applies to everyone who can view this file.",
                )}
              </small>
            </form>
          )}
          {change.isError && (
            <p role="alert">
              {t(
                "关联未保存，请重试。",
                "Could not save the match. Try again.",
              )}
            </p>
          )}
          {change.isSuccess && <p role="status">{t("已保存。", "Saved.")}</p>}
        </>
      )}
    </section>
  );
}
