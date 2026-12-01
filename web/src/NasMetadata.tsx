import { useState, type FormEvent } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { api, ApiError, query } from "./api";
import { anonymousFetch, providerDetail } from "./providerData";
import { dataRoute, useProviderRoutes, type Choice } from "./providerRoutes";
import { useProviderPoster } from "./useProviderPoster";
import { useText } from "./preferences";
import { usePluginEnabled } from "./plugins";
import { Link } from "react-router-dom";
import "./nas-metadata.css";

type Item = {
  id: string;
  sourceId: string;
  name: string;
  kind: "video" | "audio" | "folder";
  metadata?: { doubanId: string } | null;
};
type Props = { item: Item; owner: boolean; onMatchChanged: () => void };
type Candidate = {
  id: string;
  title: string;
  alias: string;
  year: string;
  kind: string;
};
type Lookup = {
  search: { title: string; year: string | null; kind: string };
  boundId: string | null;
  matchId: string | null;
  suppressed: boolean;
  browserSearch: boolean;
  candidates: Candidate[];
};
const validId = /^[1-9]\d{0,15}$/;
const fold = (name: string) =>
  name.toLowerCase().replace(/[^\p{L}\p{N}]/gu, "");

// A personal proxy belongs to this browser. Only the fixed Douban target is sent to it.
async function personalSuggestions(
  result: Lookup,
  choice: Choice,
  signal: AbortSignal,
) {
  if (!result.browserSearch || !choice.address) return result;
  const url = new URL("https://movie.douban.com/j/subject_suggest");
  url.searchParams.set("q", result.search.title);
  const response = await anonymousFetch(
    choice.address + encodeURIComponent(url.href),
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
  const rows: unknown = JSON.parse(text + decoder.decode());
  if (!Array.isArray(rows) || rows.length > 32)
    throw new Error("Invalid Douban suggestions");
  const choices = new Map<string, Candidate>();
  for (const row of rows) {
    if (!row || typeof row !== "object" || !["movie", "tv"].includes(row.type))
      continue;
    const id = String(row.id),
      title =
        typeof row.title === "string" ? row.title.trim().slice(0, 160) : "";
    if (!validId.test(id) || !title || choices.has(id)) continue;
    choices.set(id, {
      id,
      title,
      kind: row.type,
      alias: String(row.sub_title || "").slice(0, 160),
      year: String(row.year || "").slice(0, 8),
    });
  }
  const candidates = Array.from(choices.values()),
    title = fold(result.search.title);
  const exact = candidates.filter(
    (c) =>
      title &&
      [fold(c.title), fold(c.alias)].includes(title) &&
      (!result.search.year || result.search.year === c.year),
  );
  return {
    ...result,
    candidates,
    matchId:
      result.boundId ||
      (!result.suppressed && exact.length === 1 ? exact[0].id : null),
  };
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
function VideoMetadata({ item, owner, onMatchChanged }: Props) {
  const t = useText(),
    routes = useProviderRoutes(),
    { key, choice } = dataRoute(routes, "douban");
  const [editing, edit] = useState(false),
    [id, setId] = useState("");
  const endpoint = `/api/nas/items/${encodeURIComponent(item.id)}/metadata`;
  const params = { source: item.sourceId, expectedUser: routes.username };
  const lookup = useQuery({
    queryKey: [
      ...key,
      "nas-metadata",
      item.id,
      item.metadata?.doubanId || null,
      editing,
    ],
    enabled: routes.acceleration.doubanData !== undefined,
    retry: false,
    gcTime: 0,
    staleTime: 0,
    queryFn: async ({ signal }) => {
      const result = await api<Lookup>(
        query(endpoint, {
          ...params,
          route: choice.mode,
          candidates: editing ? "true" : undefined,
        }),
        { signal },
      );
      return result.browserSearch
        ? personalSuggestions(result, choice, signal)
        : result;
    },
  });
  const result = lookup.data,
    match = result?.matchId,
    hit = result?.candidates.find((c) => c.id === match),
    kind = hit?.kind || result?.search.kind || "movie";
  const detail = useQuery({
    queryKey: [...key, "nas-detail", item.id, match, kind],
    enabled: !!match && lookup.isSuccess,
    retry: false,
    gcTime: 0,
    staleTime: 0,
    queryFn: ({ signal }) => detailFor(match!, kind, choice, signal),
  });
  const poster = useProviderPoster(detail.data?.image || "", "douban");
  const change = useMutation({
    mutationFn: (doubanId: string | null) =>
      api(query(endpoint, params), {
        method: "POST",
        body: JSON.stringify({ doubanId }),
      }),
    onSuccess: async () => {
      setId("");
      onMatchChanged();
      await lookup.refetch();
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
