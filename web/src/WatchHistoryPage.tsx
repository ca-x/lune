import { useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Link, useSearchParams } from "react-router-dom";
import { Check, ChevronRight, Play, Trash2 } from "lucide-react";
import { api, client, deleteMedia, message, query, savedFilm, useApi, watchHistoryPath, type Film, type Site } from "./api";
import { useSavedFilmArt } from "./catalogPosters";
import { ListSkeleton } from "./ListSkeleton";
import { useEnabledSourceKeys } from "./plugins";
import { useText } from "./preferences";
import { useTabListLimit } from "./TabProgress";
import { Button, Empty, Poster, Problem } from "./ui";
import { finishedEpisode, groupWatchHistory, historyContinuations, watchEpisode, type WatchCollection, type WatchEntry, type WatchRecord } from "./watchHistory";
import "./watch-timeline.css";

const pageSize = 48;
const playrecords = "/api/playrecords";

function watchTime(record: WatchRecord) {
  const date = new Date(record.save_time);
  return record.save_time > 0 && Number.isFinite(date.getTime()) ? date : undefined;
}

function watchProgress(record: WatchRecord) {
  const { play_time: position, total_time: duration } = record;
  return typeof duration === "number" && Number.isFinite(duration) && duration > 0 &&
    typeof position === "number" && Number.isFinite(position)
    ? Math.round(Math.min(1, Math.max(0, position / duration)) * 100)
    : undefined;
}

function resumePath(film: Film, record: Pick<WatchRecord, "index" | "play_time" | "total_time">) {
  const seconds = record.play_time;
  const position = typeof seconds === "number" && Number.isFinite(seconds) && seconds >= 0
    ? (record.total_time && seconds >= record.total_time ? 0 : seconds)
    : undefined;
  return query("/play", {
    source: film.source,
    id: film.id,
    episode: record.index,
    t: position,
  });
}

function HistoryEntry({ entries, film, manage, available, remove, formatTime, continuations, percent }: {
  percent: number;
  continuations: ReturnType<typeof historyContinuations>;
  entries: WatchEntry[];
  film: Film;
  manage: boolean;
  available: ReadonlySet<string> | undefined;
  remove: (record: WatchRecord) => void;
  formatTime: Intl.DateTimeFormat;
}) {
  const t = useText();
  const { record } = entries[0];
  const episode = watchEpisode(record);
  const label = [!episode.movie && episode.ordinal && t(`第 ${episode.ordinal} 集`, `Episode ${episode.ordinal}`), episode.label]
    .filter(Boolean).join(" · ");
  const canPlay = available?.has(film.source);
  const progress = watchProgress(record);
  const finished = finishedEpisode(record, percent);
  const target = continuations.get(record);
  const replay = (row: WatchRecord) => ({ autoplay: true, replayKey: row.media_key, replayEpisode: row.index });
  const action = target ? t(`续播第 ${target.index} 集`, `Continue to episode ${target.index}`) : t("重看本集", "Replay episode");
  const progressLabel = (value: number | undefined) => value === undefined ? "" : t(`已看 ${value}%`, `${value}% watched`);
  const meta = [record.source_name, finished ? t("已看完", "Watched") : progressLabel(progress)].filter(Boolean).join(" · ");
  const copy = (
    <>
      <Poster film={film} />
      <div className="watch-copy">
        <strong>{film.title}</strong>
        {label && <span className="watch-episode">{label}</span>}
        {meta && <small>{meta}</small>}
        {finished && canPlay && <span className="watch-continue">{action}</span>}
        {!finished && progress !== undefined && <progress aria-label={t("观看进度", "Watch progress")} max={100} value={progress} />}
        {!canPlay && <small>{t("片源不可用", "Source unavailable")}</small>}
      </div>
      {canPlay && <span className="watch-play" aria-hidden><Play size={17} fill="currentColor" /></span>}
    </>
  );
  const removeButton = (row: WatchRecord) => (
    <Button className="icon-btn watch-remove" aria-label={t(`移除 ${row.title} 的 ${row.source_name} 记录`, `Remove ${row.title} from ${row.source_name}`)} onPress={() => remove(row)}>
      <Trash2 size={17} aria-hidden />
    </Button>
  );
  return (
    <div className="watch-entry">
      <div className="watch-entry-main">
        {canPlay ? (
          <Link className="watch-card" to={resumePath(film, target ?? (finished ? { index: record.index, play_time: 0 } : record))}
            state={finished && !target ? replay(record) : { autoplay: true }}>{copy}</Link>
        ) : (
          <div className="watch-card">{copy}</div>
        )}
        {target && canPlay && !manage && <Link className="watch-replay" to={resumePath(film, { index: record.index, play_time: 0 })} state={replay(record)}>{t("重看本集", "Replay episode")}</Link>}
        {manage && entries.length === 1 && removeButton(record)}
      </div>
      {entries.length > 1 && (
        <details className="watch-sources" open={manage || undefined}>
          <summary>
            <ChevronRight size={16} aria-hidden />
            {t(`${entries.length} 条片源记录`, `${entries.length} source records`)}
          </summary>
          <ul role="list">
            {entries.map(({ key, record: row }, index) => {
              const sourceFilm = savedFilm(row.media_key, row);
              const time = watchTime(row);
              const enabled = available?.has(sourceFilm.source);
              const progress = progressLabel(watchProgress(row));
              const info = (
                <>
                  <span>{row.source_name || sourceFilm.source}</span>
                  <small>
                    {index === 0 && <span>{t("最近播放", "Last played")}</span>}
                    {time && <time dateTime={time.toISOString()}>{formatTime.format(time)}</time>}
                    {progress && <span>{progress}</span>}
                    {!enabled && <span>{t("片源不可用", "Source unavailable")}</span>}
                  </small>
                </>
              );
              return (
                <li key={key}>
                  {enabled ? <Link to={resumePath(sourceFilm, row)} state={finishedEpisode(row, percent) ? replay(row) : { autoplay: true }}>{info}</Link> : <div>{info}</div>}
                  {manage && removeButton(row)}
                </li>
              );
            })}
          </ul>
        </details>
      )}
    </div>
  );
}

export default function WatchHistoryPage() {
  const t = useText();
  const available = useEnabledSourceKeys("playback");
  const [params, setParams] = useSearchParams();
  const timeline = params.get("view") !== "list";
  const [limit, setLimit] = useTabListLimit(pageSize);
  const [manage, setManage] = useState(false);
  const [error, setError] = useState("");
  const rows = useQuery({
    queryKey: [watchHistoryPath],
    queryFn: ({ signal }) => api<WatchCollection>(watchHistoryPath, { signal }),
    refetchOnMount: "always",
    refetchOnWindowFocus: "always",
  });
  const groups = useMemo(() => groupWatchHistory(rows.data), [rows.data]);
  const percent = useApi<Site>("/api/server-config").data?.EpisodeWatchedPercent ?? 90;
  const continuations = useMemo(() => historyContinuations(groups, percent), [groups, percent]);
  const primaryFilms = useMemo(() => groups.slice(0, limit).map(([{ record }]) => savedFilm(record.media_key, record)), [groups, limit]);
  const artwork = useSavedFilmArt(primaryFilms);
  const locale = t("zh-CN", "en-US");
  const dayFormat = new Intl.DateTimeFormat(locale, { dateStyle: "full" });
  const timeFormat = new Intl.DateTimeFormat(locale, { timeStyle: "short", ...(!timeline && { dateStyle: "short" }) });
  const sourceTime = new Intl.DateTimeFormat(locale, { dateStyle: "short", timeStyle: "short" });
  const days = new Map<string, { date?: Date; items: { entries: WatchEntry[]; film: Film; time?: Date }[] }>();
  artwork.forEach((film, index) => {
    const entries = groups[index];
    const time = watchTime(entries[0].record);
    const day = timeline ? (time?.toDateString() ?? "unknown") : "list";
    if (!days.has(day)) days.set(day, { date: time, items: [] });
    days.get(day)!.items.push({ entries, film, time });
  });
  async function remove(record: WatchRecord) {
    setError("");
    try {
      await deleteMedia(playrecords, record.media_key, record.index ?? 0);
      await Promise.all([
        client.invalidateQueries({ queryKey: [watchHistoryPath] }),
        client.invalidateQueries({ queryKey: [playrecords] }),
      ]);
    } catch (err) {
      setError(message(err));
    }
  }
  function changeView(list: boolean) {
    setParams((current) => {
      const next = new URLSearchParams(current);
      if (list) next.set("view", "list");
      else next.delete("view");
      return next;
    }, { preventScrollReset: true });
  }
  return (
    <>
      <div className="page-intro watch-intro">
        <h1>{t("观看历史", "Watch history")}</h1>
        {!!groups.length && (
          <div className="inline-actions watch-view-actions">
            <div className="watch-view-switch" role="group" aria-label={t("观看历史视图", "Watch history view")}>
              <Button aria-pressed={timeline} onPress={() => changeView(false)}>{t("时间线", "Timeline")}</Button>
              <Button aria-pressed={!timeline} onPress={() => changeView(true)}>{t("列表", "List")}</Button>
            </div>
            <Button className="secondary" onPress={() => setManage(!manage)}>
              {manage ? <Check size={16} aria-hidden /> : <Trash2 size={16} aria-hidden />}
              {manage ? t("完成", "Done") : t("管理", "Manage")}
            </Button>
          </div>
        )}
      </div>
      {error && <Problem>{error}</Problem>}
      {rows.isPending ? <ListSkeleton variant="rows" /> : rows.isError && !rows.data ? (
        <Problem retry={() => rows.refetch()}>{message(rows.error)}</Problem>
      ) : !groups.length ? (
        <div className="watch-history">
          <Empty
            figure="history"
            title={t("暂无观看记录", "No watch history yet")}
            hint={t("播放影片后，可在此继续观看。", "Resume titles here after you start watching.")}
          />
        </div>
      ) : (
        <div className={`watch-history ${timeline ? "watch-timeline" : "watch-list"}`}>
          {[...days].map(([day, group]) => (
            <section className="watch-day" key={day}>
              {timeline && <h2>{group.date ? dayFormat.format(group.date) : t("日期未知", "Unknown date")}</h2>}
              <ol role="list">
                {group.items.map(({ entries, film, time }) => (
                  <li key={entries[0].key}>
                    {time && <time className="watch-item-time" dateTime={time.toISOString()}>{timeFormat.format(time)}</time>}
                    <HistoryEntry entries={entries} film={film} continuations={continuations} percent={percent} manage={manage} available={available} remove={remove} formatTime={sourceTime} />
                  </li>
                ))}
              </ol>
            </section>
          ))}
          {groups.length > limit && (
            <Button className="secondary watch-earlier" onPress={() => setLimit((count) => count + pageSize)}>
              {t("显示更早记录", "Show earlier history")}
            </Button>
          )}
        </div>
      )}
    </>
  );
}
