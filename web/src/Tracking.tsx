import { useEnabledSourceKeys } from "./plugins";
import { useProviderPoster } from "./useProviderPoster";
import { useRef, useState } from "react";
import { Bell, BellRing, CalendarDays, Check, Clapperboard, Play, Search } from "lucide-react";
import { Link } from "react-router-dom";
import { useMutation, useQuery } from "@tanstack/react-query";
import {
  api,
  client,
  deleteMedia,
  filmLink,
  query,
  safeMedia,
  useApi,
  type Saved,
  type Collection,
} from "./api";
import { useLang, useText } from "./preferences";
import { Problem, Waiting } from "./ui";
import { ListSkeleton } from "./ListSkeleton";

type Followed = {
  title: string;
  source_name: string;
  episodes?: number;
  releaseDate?: string | null;
  save_time: number;
};
type Notice = {
  title: string;
  source_name: string;
  titleKey: string;
  type: "release" | "scheduled" | "episodes";
  date?: string;
  previous?: number;
  latest?: number;
  episode?: number;
  time: number;
  read: boolean;
  revision: string;
};
type Dashboard = {
  series: Record<string, Followed>;
  releases: Record<string, Followed>;
  notifications: Record<string, Notice>;
};
type ReleaseItem = { id: string; title: string; date?: string; image?: string };
const tracking = "/api/tracking";
export function useTracking(enabled = true) {
  return useQuery({
    queryKey: [tracking],
    queryFn: ({ signal }) => api<Dashboard>(tracking, { signal }),
    enabled,
    refetchInterval: 60_000,
    networkMode: "always",
  });
}

type Change =
  | { removeHistory: string }
  | { url: string; method: "PUT" | "DELETE"; body?: object };
function useAction() {
  return useMutation({
    networkMode: "always",
    mutationFn: (change: Change) => {
      if ("removeHistory" in change)
        return deleteMedia("/api/playrecords", change.removeHistory);
      const { url, method, body } = change;
      return api(url, {
        method,
        body: body ? JSON.stringify(body) : undefined,
      });
    },
    onSuccess: async (_, change) => {
      const paths =
        "removeHistory" in change
          ? ["/api/playrecords", "/api/user/my-stats"]
          : [tracking, "/api/reminders"];
      await Promise.all(
        paths.map((path) => client.invalidateQueries({ queryKey: [path] })),
      );
    },
  });
}
export function useSeriesFollow(source: string, id: string, user: string, enabled: boolean) {
  const saved = useTracking(enabled);
  const action = useAction();
  const key = `${source}+${id}`;
  const followed = !!saved.data?.series?.[key];
  return {
    followed,
    saving: action.isPending,
    loading: saved.isPending && saved.isFetching,
    needsRetry: !saved.data && saved.isError,
    error: action.isError || (action.isSuccess && saved.isRefetchError),
    success: action.isSuccess && !saved.isRefetchError,
    toggle: () => {
      if (action.isPending) return;
      if (!saved.data) {
        if (!saved.isFetching) void saved.refetch();
        return;
      }
      action.mutate({
        url: query(`${tracking}/series`, { key, expectedUser: user }),
        method: followed ? "DELETE" : "PUT",
      });
    },
  };
}
function friendlyDate(date: string | undefined | null, lang: string) {
  if (!date) return "";
  const instant = new Date(`${date}T00:00:00Z`);
  return Number.isNaN(instant.getTime())
    ? date
    : instant.toLocaleDateString(lang === "zh" ? "zh-CN" : "en", {
        year: "numeric",
        month: "short",
        day: "numeric",
        timeZone: "UTC",
      });
}
function play(key: string, episode?: number) {
  const split = key.indexOf("+");
  const film = { source: key.slice(0, split), id: key.slice(split + 1) };
  return episode ? query("/play", { ...film, episode }) : filmLink(film);
}
function canPlay(key: string, allowed?: ReadonlySet<string>) {
  const split = key.indexOf("+");
  return split > 0 && split < key.length - 1 && !!allowed?.has(key.slice(0, split));
}
function ActionFeedback({ action }: { action: ReturnType<typeof useAction> }) {
  const t = useText();
  if (action.isPending)
    return <Waiting>{t("正在保存更改…", "Saving changes…")}</Waiting>;
  if (!action.isError) return null;
  return (
    <Problem>
      {t(
        "未能确认更改。请检查连接后重试。",
        "Could not confirm the change. Check your connection and try again.",
      )}
    </Problem>
  );
}
function Loading({ paused, count }: { paused: boolean; count?: number }) {
  const t = useText();
  return paused ? (
    <Waiting>{t("当前离线，联网后将继续加载。", "Offline. Loading will resume when you reconnect.")}</Waiting>
  ) : <ListSkeleton count={count} />;
}
function Cover({ src }: { src?: string }) {
  const url = useProviderPoster(safeMedia(src));
  const [failed, setFailed] = useState("");
  return (
    <span className="track-cover" aria-hidden="true">
      {url && failed !== url ? (
        <img
          src={url}
          alt=""
          loading="lazy"
          decoding="async"
          referrerPolicy="no-referrer"
          onError={() => setFailed(url)}
        />
      ) : (
        <Clapperboard aria-hidden size={24} />
      )}
    </span>
  );
}
function savedCover(key: string, record: Saved, allowed?: ReadonlySet<string>) {
  const source = key.split("+", 1)[0];
  if (allowed?.has(source) && allowed.has(record.cover_source || source))
    return record.cover || record.poster;
}
function percentWatched(r: Saved) {
  return r.total_time && r.total_time > 0
    ? Math.max(
        0,
        Math.min(100, Math.round((100 * (r.play_time || 0)) / r.total_time)),
      )
    : null;
}
function newest(records: Collection) {
  return Object.entries(records).sort(
    (a, b) => b[1].save_time - a[1].save_time,
  );
}
export function ContinueWatching() {
  const allowed = useEnabledSourceKeys("playback");
  const t = useText(),
    records = useApi<Collection>("/api/playrecords");
  if (records.isPending) return <Loading paused={records.isPaused} count={1} />;
  if (!records.data)
    return (
      <Problem retry={records.refetch}>
        {t("无法加载续播记录。", "Could not load your last watch.")}
      </Problem>
    );
  const recent = newest(records.data).find(
    ([key, r]) => allowed?.has(key.split("+")[0]) && percentWatched(r) !== 100,
  );
  if (!recent) return null;
  const [key, r] = recent,
    percent = percentWatched(r);
  return (
    <section
      className="profile-continue"
      aria-labelledby="profile-continue-label"
    >
      <Cover src={savedCover(key, r, allowed)} />
      <div className="profile-continue-body">
        <h2 id="profile-continue-label">
          {t("继续观看", "Continue watching")}
        </h2>
        <h3>{r.title}</h3>
        <p>
          {[
            r.source_name,
            r.index ? t(`第 ${r.index} 集`, `Episode ${r.index}`) : "",
            percent !== null ? `${percent}%` : "",
          ]
            .filter(Boolean)
            .join(" · ")}
        </p>
        {percent !== null && (
          <progress
            aria-label={t("观看进度", "Watch progress")}
            value={percent}
            max={100}
          />
        )}
        <Link
          className="primary"
          to={play(key)}
          aria-label={`${t("继续观看", "Resume")} · ${r.title}`}
        >
          <Play size={16} fill="currentColor" aria-hidden />
          {t("继续播放", "Resume")}
        </Link>
      </div>
    </section>
  );
}

/** Also used on TMDB release and calendar results in Discovery. */
export function TrackRelease({
  kind,
  item,
}: {
  kind: string;
  item: ReleaseItem;
}) {
  const t = useText(),
    saved = useApi<Dashboard>(tracking),
    action = useAction();
  const key = `tmdb-${kind}+${item.id}`;
  const followed = !!saved.data?.releases[key];
  if (kind !== "movie" && kind !== "tv") return null;
  const label = followed
    ? t("取消提醒", "Remove reminder")
    : t("提醒我", "Remind me");
  return (
    <div className="track-action">
      <button
        type="button"
        className="secondary"
        disabled={!saved.data || action.isPending}
        aria-label={`${label} · ${item.title}`}
        aria-pressed={followed}
        aria-busy={action.isPending}
        onClick={() =>
          action.mutate(
            followed
              ? {
                  url: query(`${tracking}/releases`, { key }),
                  method: "DELETE",
                }
              : {
                  url: query(`${tracking}/releases`, { kind, id: item.id }),
                  method: "PUT",
                },
          )
        }
      >
        {followed ? (
          <BellRing size={16} aria-hidden />
        ) : (
          <Bell size={16} aria-hidden />
        )}
        {action.isPending ? t("正在保存…", "Saving…") : label}
      </button>
      {action.isError && <ActionFeedback action={action} />}
      {saved.isError && (
        <Problem retry={saved.refetch}>
          {t("无法读取提醒。", "Could not load reminders.")}
        </Problem>
      )}
    </div>
  );
}

function localDay(offset: number) {
  const d = new Date();
  d.setDate(d.getDate() + offset);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}

function ReleasePicker() {
  const t = useText(),
    lang = useLang(),
    availability = useApi<{ tmdbReleases: boolean }>(
      "/api/discovery/providers",
    );
  const [kind, setKind] = useState("movie"),
    [page, setPage] = useState(1);
  const [from, setFrom] = useState(() => localDay(0));
  const [to, setTo] = useState(() => localDay(30));
  const valid = !!from && !!to && from <= to;
  const listing = useApi<{ items: ReleaseItem[]; next?: string }>(
    query("/api/release-calendar", {
      type: kind,
      dateFrom: from,
      dateTo: to,
      page,
    }),
    valid && availability.data?.tmdbReleases === true,
  );
  if (availability.isPending) return <Loading paused={availability.isPaused} />;
  if (availability.isError)
    return (
      <Problem retry={availability.refetch}>
        {t("无法读取日历设置。", "Could not load calendar settings.")}
      </Problem>
    );
  if (!availability.data.tmdbReleases)
    return (
      <p>
        {t(
          "管理员启用 TMDB 发行日历后，可在此添加上映提醒。",
          "Premiere reminders are available when your administrator enables the TMDB release calendar.",
        )}
      </p>
    );
  return (
    <div className="track-stack">
      <div className="track-filters">
        <label>
          {t("类型", "Type")}
          <select
            value={kind}
            onChange={(e) => {
              setKind(e.target.value);
              setPage(1);
            }}
          >
            <option value="movie">{t("电影", "Movies")}</option>
            <option value="tv">{t("剧集", "TV series")}</option>
          </select>
        </label>
        <label>
          {t("开始日期", "From")}
          <input
            type="date"
            value={from}
            onChange={(e) => {
              setFrom(e.target.value);
              setPage(1);
            }}
          />
        </label>
        <label>
          {t("结束日期", "Through")}
          <input
            type="date"
            value={to}
            min={from}
            onChange={(e) => {
              setTo(e.target.value);
              setPage(1);
            }}
          />
        </label>
      </div>
      {!valid ? (
        <p role="alert">
          {t("请选择有效的日期范围。", "Choose a valid date range.")}
        </p>
      ) : listing.isPending ? (
        <Loading paused={listing.isPaused} />
      ) : listing.isError ? (
        <Problem retry={listing.refetch}>
          {t("TMDB 日历暂不可用。", "The TMDB calendar is unavailable.")}
        </Problem>
      ) : (
        <>
          {listing.data.items.length ? (
            <ul className="track-list track-calendar">
              {listing.data.items.map((item) => (
                <li key={item.id}>
                  <Cover src={item.image} />
                  <div className="track-info">
                    <strong>{item.title}</strong>
                    <small>{friendlyDate(item.date, lang)}</small>
                  </div>
                  <TrackRelease kind={kind} item={item} />
                </li>
              ))}
            </ul>
          ) : (
            <p>
              {t(
                "此日期范围内没有上映条目。",
                "No premieres in this date range.",
              )}
            </p>
          )}
          {(page > 1 || listing.data.next) && (
            <div className="track-actions">
              <button
                className="secondary"
                disabled={page === 1}
                onClick={() => setPage(page - 1)}
              >
                {t("上一页", "Previous")}
              </button>
              <span>{t(`第 ${page} 页`, `Page ${page}`)}</span>
              <button
                className="secondary"
                disabled={!listing.data.next}
                onClick={() => setPage(page + 1)}
              >
                {t("下一页", "Next")}
              </button>
            </div>
          )}
        </>
      )}
    </div>
  );
}

export function WatchHistory() {
  const allowed = useEnabledSourceKeys("playback");
  const t = useText(),
    lang = useLang(),
    records = useApi<Collection>("/api/playrecords"),
    saved = useTracking(),
    action = useAction();
  const [page, setPage] = useState(0);
  if (records.isPending) return <Loading paused={records.isPaused} />;
  if (!records.data)
    return (
      <Problem retry={records.refetch}>
        {t("无法读取观看记录。", "Could not load watch history.")}
      </Problem>
    );
  const all = newest(records.data);
  const size = 15,
    current = Math.min(page, Math.max(0, Math.ceil(all.length / size) - 1));
  return (
    <section className="track-panel">
      <h2>{t("观看记录", "Watch history")}</h2>
      {records.isRefetchError && (
        <Problem retry={records.refetch}>
          {t(
            "刷新失败，正在显示上次的记录。",
            "Could not refresh. Showing your last history.",
          )}
        </Problem>
      )}
      {!all.length && (
        <p>
          {t(
            "开始播放后，可以在这里继续观看。",
            "Start a title and you can resume it here.",
          )}
        </p>
      )}
      {saved.isError && (
        <Problem retry={saved.refetch}>
          {t("无法读取追更状态。", "Could not load followed titles.")}
        </Problem>
      )}
      {all.length > 0 && (
        <ul className="track-list track-history">
          {all.slice(current * size, (current + 1) * size).map(([key, r]) => {
            const followed = !!saved.data?.series[key];
            const playable = allowed?.has(key.split("+")[0]);
            const percent = percentWatched(r);
            const label = followed
              ? t("停止追更", "Unfollow updates")
              : t("追踪新集", "Follow episodes");
            return (
              <li key={key}>
                <Cover src={savedCover(key, r, allowed)} />
                <div className="track-info">
                  {playable ? <Link className="track-title" to={play(key)}>{r.title}</Link> : <strong>{r.title}</strong>}
                  <small>
                    {[
                      r.source_name,
                      r.index
                        ? t(`第 ${r.index} 集`, `Episode ${r.index}`)
                        : "",
                      percent !== null ? `${percent}%` : "",
                      r.save_time
                        ? new Date(r.save_time).toLocaleDateString(
                            lang === "zh" ? "zh-CN" : "en",
                          )
                        : "",
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  </small>
                  {percent !== null && (
                    <progress
                      aria-label={t("观看进度", "Watch progress")}
                      value={percent}
                      max={100}
                    />
                  )}
                </div>
                <div className="track-actions">
                  {playable && <Link
                    className="primary"
                    to={play(key)}
                    aria-label={`${t("继续观看", "Resume")} · ${r.title}`}
                  >
                    <Play size={15} fill="currentColor" aria-hidden />
                    {t("继续观看", "Resume")}
                  </Link>}
                  <button
                    className="secondary"
                    disabled={action.isPending || !saved.data || (!playable && !followed)}
                    aria-label={`${label} · ${r.title}`}
                    onClick={() =>
                      action.mutate({
                        url: query(`${tracking}/series`, { key }),
                        method: followed ? "DELETE" : "PUT",
                      })
                    }
                  >
                    {label}
                  </button>
                  <button
                    className="text-action"
                    disabled={action.isPending}
                    aria-label={`${t("移除记录", "Remove history")} · ${r.title}`}
                    onClick={() => {
                      if (
                        window.confirm(
                          t(
                            `移除《${r.title}》的观看记录？`,
                            `Remove watch history for “${r.title}”?`,
                          ),
                        )
                      )
                        action.mutate({ removeHistory: key });
                    }}
                  >
                    {t("移除", "Remove")}
                  </button>
                </div>
              </li>
            );
          })}
        </ul>
      )}
      {all.length > size && (
        <div className="track-actions">
          <button
            className="secondary"
            disabled={current === 0}
            onClick={() => setPage(current - 1)}
          >
            {t("上一页", "Previous")}
          </button>
          <span>
            {current + 1} / {Math.ceil(all.length / size)}
          </span>
          <button
            className="secondary"
            disabled={(current + 1) * size >= all.length}
            onClick={() => setPage(current + 1)}
          >
            {t("下一页", "Next")}
          </button>
        </div>
      )}
      <ActionFeedback action={action} />
    </section>
  );
}

export default function Tracking() {
  const allowed = useEnabledSourceKeys("playback");
  const t = useText(),
    lang = useLang(),
    saved = useTracking(),
    read = useAction(),
    unfollow = useAction();
  const [picker, setPicker] = useState(false);
  const followingHeading = useRef<HTMLHeadingElement>(null);
  if (saved.isPending) return <Loading paused={saved.isPaused} />;
  if (!saved.data)
    return (
      <Problem retry={saved.refetch}>
        {t("无法读取追更与提醒。", "Could not load updates and reminders.")}
      </Problem>
    );
  const notices = Object.entries(saved.data.notifications).sort(
    (a, b) => b[1].time - a[1].time,
  );
  const followed = [
    ...Object.entries(saved.data.releases).map(([key, item]) => ({
      key,
      item,
      type: "releases",
    })),
    ...Object.entries(saved.data.series).map(([key, item]) => ({
      key,
      item,
      type: "series",
    })),
  ].sort((a, b) => b.item.save_time - a.item.save_time);
  return (
    <div className="track-stack track-dashboard">
      {saved.isRefetchError && (
        <Problem retry={saved.refetch}>
          {t(
            "刷新失败，正在显示上次的提醒。",
            "Could not refresh. Showing your last updates.",
          )}
        </Problem>
      )}
      <section className="track-panel" aria-labelledby="track-updates">
        <h2 id="track-updates">
          <Bell size={20} aria-hidden />
          {t("更新通知", "Updates")}
        </h2>
        <ActionFeedback action={read} />
        {notices.length ? (
          <ul className="track-list track-dashboard-list">
            {notices.map(([key, n]) => {
              const series = n.type === "episodes";
              const playable = series && canPlay(n.titleKey, allowed);
              const eventDate = new Date(n.time);
              const what =
                series
                  ? t(
                      `新增 ${(n.latest ?? 0) - (n.previous ?? 0)} 集 · 共 ${n.latest} 集`,
                      `${(n.latest ?? 0) - (n.previous ?? 0)} new · ${n.latest} ${n.latest === 1 ? "episode" : "episodes"}`,
                    )
                  : n.type === "release"
                    ? t("已上映", "Released")
                    : t("日历提醒", "Calendar reminder");
              const playLabel = n.episode
                ? t(`播放第 ${n.episode} 集`, `Play episode ${n.episode}`)
                : t("查看剧集", "View series");
              const markLabel = n.read ? t("已读", "Read") : t("标为已读", "Mark as read");
              return (
                <li key={key} className={n.read ? undefined : "track-unread"}>
                  <div className="track-info">
                    <strong dir="auto">{n.title}</strong>
                    <small>
                      {[
                        what,
                        n.source_name,
                        friendlyDate(n.date, lang),
                        series && allowed && !playable && t("片源不可用", "Source unavailable"),
                      ]
                        .filter(Boolean)
                        .join(" · ")}
                    </small>
                    {n.time > 0 && !Number.isNaN(eventDate.valueOf()) && (
                      <time dateTime={eventDate.toISOString()}>
                        {eventDate.toLocaleString(lang === "zh" ? "zh-CN" : "en", {
                          month: "short",
                          day: "numeric",
                          hour: "numeric",
                          minute: "2-digit",
                        })}
                      </time>
                    )}
                  </div>
                  <div className="track-actions">
                    {playable ? (
                      <Link
                        className="secondary"
                        to={play(n.titleKey, n.episode)}
                        aria-label={`${playLabel} · ${n.title}`}
                      >
                        <Play size={15} aria-hidden />
                        {playLabel}
                      </Link>
                    ) : !series && (
                      <Link
                        className="secondary"
                        to={query("/search", { q: n.title })}
                        aria-label={`${t("搜索片库", "Search library")} · ${n.title}`}
                      >
                        <Search size={15} aria-hidden />
                        {t("搜索片库", "Search library")}
                      </Link>
                    )}
                    <button
                      type="button"
                      className="text-action track-read"
                      data-read={n.read || undefined}
                      aria-disabled={n.read || read.isPending}
                      tabIndex={n.read ? -1 : undefined}
                      aria-label={`${markLabel} · ${n.title}`}
                      onClick={() => {
                        if (n.read || read.isPending) return;
                        read.mutate({
                          url: `${tracking}/read`,
                          method: "PUT",
                          body: { key, revision: n.revision },
                        });
                      }}
                    >
                      {n.read && <Check size={15} aria-hidden />}
                      {markLabel}
                    </button>
                  </div>
                </li>
              );
            })}
          </ul>
        ) : (
          <p>
            {t(
              "暂无更新。关注剧集或添加上映提醒后，有新动态会显示在这里。",
              "Updates appear here when a series you follow adds episodes or a title you track is released.",
            )}
          </p>
        )}
      </section>
      <section className="track-panel" aria-labelledby="track-following">
        <div className="track-head">
          <h2 id="track-following" tabIndex={-1} ref={followingHeading}>
            <CalendarDays size={20} aria-hidden />
            {t("已关注", "Following")}
          </h2>
          <button
            type="button"
            className="secondary"
            aria-expanded={picker}
            aria-controls="release-picker"
            onClick={() => setPicker((open) => !open)}
          >
            {picker
              ? t("收起日历", "Close calendar")
              : t("从日历添加", "Add from calendar")}
          </button>
        </div>
        <ActionFeedback action={unfollow} />
        {picker && (
          <section id="release-picker" className="track-stack">
            <h3>{t("发行日历", "Release calendar")}</h3>
            <ReleasePicker />
          </section>
        )}
        {followed.length ? (
          <ul className="track-list track-dashboard-list">
            {followed.map(({ key, item, type }) => (
              <li key={`${type}:${key}`}>
                <div className="track-info">
                  <strong dir="auto">{item.title}</strong>
                  <small>
                    {[
                      item.source_name,
                      type === "series"
                        ? t(
                            `已收录 ${item.episodes} 集`,
                            `${item.episodes} ${item.episodes === 1 ? "episode" : "episodes"} listed`,
                          )
                        : friendlyDate(item.releaseDate, lang) ||
                          t("日期待定", "Date to be announced"),
                      type === "series" && allowed && !canPlay(key, allowed) &&
                        t("片源不可用", "Source unavailable"),
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  </small>
                </div>
                <div className="track-actions">
                  {type === "series" && canPlay(key, allowed) && (
                    <Link
                      className="secondary"
                      to={play(key)}
                      aria-label={`${t("查看剧集", "View series")} · ${item.title}`}
                    >
                      {t("查看剧集", "View series")}
                    </Link>
                  )}
                  <button
                    type="button"
                    className="text-action"
                    aria-disabled={unfollow.isPending}
                    aria-label={`${t("取消关注", "Unfollow")} · ${item.title}`}
                    onClick={(event) => {
                      if (unfollow.isPending) return;
                      const control = event.currentTarget;
                      unfollow.mutate(
                        { url: query(`${tracking}/${type}`, { key }), method: "DELETE" },
                        { onSuccess: () => {
                          if (document.activeElement === control || document.activeElement === document.body)
                            followingHeading.current?.focus();
                        } },
                      );
                    }}
                  >
                    {t("取消关注", "Unfollow")}
                  </button>
                </div>
              </li>
            ))}
          </ul>
        ) : (
          <p>
            {t(
              "在播放页关注剧集，或从日历添加上映提醒。",
              "Follow a series from its player or add a premiere from the calendar.",
            )}
          </p>
        )}
      </section>
    </div>
  );
}
