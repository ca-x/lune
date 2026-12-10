import { useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { createPortal } from "react-dom";
import Artplayer from "artplayer";
import type { Mode, Result as Danmuku } from "artplayer-plugin-danmuku";
import { api, query } from "../api";
import { overlay, type Comment } from "./overlay";
import { jump, savedValue, storeValue } from "./playback";
import type { PlayerToolsProps, Text } from "../PlayerTools";
import "./danmu-timeline.css";

const PAGE_SIZE = 12;
const DENSITY_BINS = 48;

type Episode = {
  episodeId: number;
  episodeTitle: string;
  number: number | null;
};
type Show = { animeId: number; animeTitle: string; episodes: Episode[] };
type Preferences = {
  visible: boolean;
  opacity: number;
  fontSize: number;
  antiOverlap: boolean;
  blocked: string[];
};

function normalized(text: string) {
  return text.normalize("NFKC").toLowerCase();
}

function keywords(lines: string[]) {
  return [...new Map(lines.map((line) => line.trim()).filter(Boolean)
    .map((line) => [normalized(line).slice(0, 80), line.slice(0, 80)])).values()].slice(0, 24);
}

function preferences(key: string): Preferences {
  const defaults = { visible: true, opacity: 0.8, fontSize: 24, antiOverlap: true, blocked: [] };
  try {
    const data = JSON.parse(savedValue(key) ?? "null");
    return !data ? defaults : {
      visible: data.visible !== false,
      opacity: typeof data.opacity === "number" && data.opacity >= 0.1 && data.opacity <= 1 ? data.opacity : defaults.opacity,
      fontSize: Number.isInteger(data.fontSize) && data.fontSize >= 14 && data.fontSize <= 36 ? data.fontSize : defaults.fontSize,
      antiOverlap: data.antiOverlap !== false,
      blocked: Array.isArray(data.blocked) ? keywords(data.blocked.filter((term: unknown) => typeof term === "string")) : [],
    };
  } catch {
    return defaults;
  }
}

export function DanmuPanel({
  art,
  account,
  title,
  episode,
  t,
  open,
}: PlayerToolsProps & { art: Artplayer; account: string; t: Text; open: boolean }) {
  const [term, setTerm] = useState(title),
    [shows, setShows] = useState<Show[]>([]),
    [show, setShow] = useState(0);
  const [episodes, setEpisodes] = useState<Episode[]>([]),
    [pick, setPick] = useState(0),
    [items, setItems] = useState<Comment[]>([]);
  const [busy, setBusy] = useState(false),
    [status, setStatus] = useState("");
  const controller = useRef<AbortController | null>(null);
  const renderQueue = useRef(Promise.resolve());
  const [renderer, setRenderer] = useState<Danmuku>();
  const preferenceKey = `lune.danmu:${JSON.stringify(account)}`;
  const [settings, setSettings] = useState(() => preferences(preferenceKey));
  const { visible, opacity, fontSize, antiOverlap, blocked } = settings;
  const [draft, setDraft] = useState(() => blocked.join("\n"));
  const [filterSaved, setFilterSaved] = useState(false);
  const [page, setPage] = useState(0);
  const { video } = art;
  const [duration, setDuration] = useState(video.duration);
  const commentsToShow = useMemo(() => {
    if (!blocked.length) return items;
    const filters = blocked.map(normalized);
    return items.filter(({ text }) => {
      const message = normalized(text);
      return !filters.some((filter) => message.includes(filter));
    });
  }, [blocked, items]);
  const hasDuration = Number.isFinite(duration) && duration > 0;
  const timeline = useMemo(() => commentsToShow
    .filter(({ time }) => Number.isFinite(time) && time >= 0 && (!hasDuration || time <= duration))
    .sort((a, b) => a.time - b.time), [commentsToShow, duration, hasDuration]);
  const bins = useMemo(() => {
    if (!hasDuration || !timeline.length || !visible) return [];
    const counts = Array<number>(DENSITY_BINS).fill(0);
    for (const { time } of timeline) {
      counts[Math.min(DENSITY_BINS - 1, Math.floor(time / duration * DENSITY_BINS))]++;
    }
    const peak = Math.max(...counts);
    return counts.map((count) => count / peak);
  }, [duration, hasDuration, timeline, visible]);
  useEffect(() => {
    function update() { setDuration(video.duration); }
    const events = ["loadedmetadata", "durationchange", "emptied"];
    for (const event of events) video.addEventListener(event, update);
    update();
    return () => { for (const event of events) video.removeEventListener(event, update); };
  }, [video]);
  useEffect(() => storeValue(preferenceKey, JSON.stringify(settings)), [preferenceKey, settings]);
  useEffect(() => () => controller.current?.abort(), []);
  const hasComments = items.length > 0;
  useEffect(() => {
    if (!hasComments) return;
    let active = true;
    void import("artplayer-plugin-danmuku").then(async ({ default: plugin }) => {
      if (!active || art.isDestroy) return;
      if (!art.plugins.artplayerPluginDanmuku) {
        // The plugin renders the overlay. Lune supplies bilingual controls and the authorized source.
        await art.plugins.add(plugin({ danmuku: [], emitter: false, mount: document.createElement("div"), margin: [8, "60%"] }));
        // A plugin installed during playback has missed the media's initial `playing` event.
        if (active && !art.isDestroy && art.playing) art.emit("video:playing", new Event("playing"));
      }
      if (active && !art.isDestroy) setRenderer(art.plugins.artplayerPluginDanmuku as Danmuku);
    }).catch(() => { if (active) setStatus("error"); });
    return () => { active = false; };
  }, [art, hasComments]);
  useEffect(() => {
    if (!renderer) return;
    const reduced = matchMedia("(prefers-reduced-motion: reduce)");
    let active = true;
    let revision = 0;
    function load() {
      const request = ++revision;
      renderQueue.current = renderQueue.current.then(async () => {
        if (!active || request !== revision || art.isDestroy || !renderer) return;
        renderer.config({
          ...renderer.option,
          danmuku: commentsToShow.map((comment) => ({
            ...comment,
            mode: (comment.mode === 2 ? 2 : comment.mode === 1 || reduced.matches ? 1 : 0) satisfies Mode,
          })),
        });
        // Passing an array appends in ArtPlayer. Reload the configured array to replace it.
        await renderer.load();
      }).catch(() => { if (active) setStatus("error"); });
    }
    load();
    reduced.addEventListener("change", load);
    return () => {
      active = false;
      reduced.removeEventListener("change", load);
    };
  }, [art, renderer, commentsToShow]);
  useEffect(() => {
    if (!renderer) return;
    renderer.config({ ...renderer.option, opacity, fontSize, antiOverlap });
    if (visible) renderer.show();
    else renderer.hide();
  }, [renderer, visible, opacity, fontSize, antiOverlap]);
  useEffect(() => () => {
    if (!art.isDestroy) renderer?.hide();
  }, [art, renderer]);
  const trackName = t("弹幕", "Danmu");
  useEffect(() => {
    const video = art.video as HTMLVideoElement & { webkitDisplayingFullscreen?: boolean };
    if (!visible || !commentsToShow.length || !("webkitDisplayingFullscreen" in video)) return;
    let cleanup: ReturnType<typeof overlay>;
    function enter() { cleanup ??= overlay(video, commentsToShow, trackName); }
    function exit() { cleanup?.(); cleanup = undefined; }
    video.addEventListener("webkitbeginfullscreen", enter);
    video.addEventListener("webkitendfullscreen", exit);
    if (video.webkitDisplayingFullscreen) enter();
    return () => {
      video.removeEventListener("webkitbeginfullscreen", enter);
      video.removeEventListener("webkitendfullscreen", exit);
      exit();
    };
  }, [art, commentsToShow, trackName, visible]);
  async function run(work: (signal: AbortSignal) => Promise<void>) {
    controller.current?.abort();
    const request = new AbortController();
    controller.current = request;
    setBusy(true);
    setStatus("");
    try {
      await work(request.signal);
    } catch {
      if (!request.signal.aborted) setStatus("error");
    } finally {
      if (!request.signal.aborted) setBusy(false);
    }
  }
  async function comments(signal: AbortSignal, manual?: number) {
    const data = await api<{ danmu: Comment[]; episode_id: number | null }>(
      query(
        "/api/danmu-external",
        manual ? { episode_id: manual } : { title, episode },
      ),
      { signal },
    );
    if (signal.aborted) return;
    setPage(0);
    setItems(data.danmu);
    setStatus(data.episode_id ? "loaded" : "nomatch");
  }
  function search() {
    void run(async (signal) => {
      setShows([]);
      setEpisodes([]);
      setShow(0);
      setPick(0);
      const data = await api<{ animes: Show[] }>(
        query("/api/danmu-external/search", { keyword: term.trim() }),
        { signal },
      );
      if (!signal.aborted) {
        setShows(data.animes);
        setStatus(data.animes.length ? "" : "empty");
      }
    });
  }
  function select(id: number) {
    void run(async (signal) => {
      setShow(id);
      setEpisodes([]);
      setPick(0);
      const choice = shows.find((s) => s.animeId === id);
      if (!choice) return;
      const list = choice.episodes.length
        ? choice.episodes
        : (
            await api<{ episodes: Episode[] }>(
              query("/api/danmu-external/episodes", { anime_id: id }),
              { signal },
            )
          ).episodes;
      if (!signal.aborted) {
        setEpisodes(list);
        setPick(
          list.find((e) => e.number === episode)?.episodeId ||
            list[episode - 1]?.episodeId ||
            list[0]?.episodeId ||
            0,
        );
        if (!list.length) setStatus("empty");
      }
    });
  }
  const progress = art.controls.progress;
  const density = progress && bins.length > 0 && createPortal(
    <div className="art-danmu-density" aria-hidden="true">
      {bins.map((strength, index) => (
        <span key={index} style={{ "--comment-density": strength } as CSSProperties} />
      ))}
    </div>, progress,
  );
  const pages = Math.max(1, Math.ceil(timeline.length / PAGE_SIZE));
  const current = Math.min(page, pages - 1);
  return (
    <>
    {density}
    {open && <div className="pt-body">
      <section className="pt-group" aria-label={t("本集弹幕", "Comments for this episode")}>
        <h3 className="pt-group-title">{t("本集弹幕", "Comments for this episode")}</h3>
        <div className="pt-fields">
          <div className="pt-row">
            <button
              disabled={busy}
              onClick={() => void run((signal) => comments(signal))}
            >
              {t("匹配本集", "Match this episode")}
            </button>
            <label className="pt-switch">
              <span className="pt-switch-text">
                <span>{t("显示弹幕", "Show comments")}</span>
              </span>
              <input
                type="checkbox"
                checked={visible}
                onChange={(event) => setSettings({ ...settings, visible: event.target.checked })}
              />
            </label>
          </div>
        </div>
      </section>
      {timeline.length > 0 && (
        <details className="art-danmu-settings art-danmu-timeline">
          <summary>{t("弹幕时间点", "Comment timestamps")} ({timeline.length})</summary>
          <ol role="list" start={current * PAGE_SIZE + 1}>
            {timeline.slice(current * PAGE_SIZE, (current + 1) * PAGE_SIZE).map((item, index) => {
              const timestamp = Artplayer.utils.secondToTime(item.time);
              return (
                <li key={current * PAGE_SIZE + index}>
                  <button type="button" disabled={!hasDuration}
                    aria-label={t(`跳到 ${timestamp}`, `Seek to ${timestamp}`)}
                    onClick={() => jump(video, item.time - video.currentTime)}>
                    <time dateTime={`PT${item.time}S`}>{timestamp}</time>
                  </button>
                  <span dir="auto">{item.text}</span>
                </li>
              );
            })}
          </ol>
          {pages > 1 && (
            <div className="art-danmu-pages">
              <button type="button" disabled={current === 0} onClick={() => setPage(current - 1)}>
                {t("上一页", "Previous")}
              </button>
              <span role="status">{t(`第 ${current + 1} / ${pages} 页`, `Page ${current + 1} of ${pages}`)}</span>
              <button type="button" disabled={current + 1 === pages} onClick={() => setPage(current + 1)}>
                {t("下一页", "Next")}
              </button>
            </div>
          )}
        </details>
      )}
      <details className="art-danmu-settings">
        <summary>{t("弹幕样式与屏蔽", "Comment style and filters")}</summary>
        <div className="art-danmu-style">
          <label>{t(`不透明度 ${Math.round(opacity * 100)}%`, `Opacity ${Math.round(opacity * 100)}%`)}
            <input type="range" min="0.1" max="1" step="0.1" value={opacity} onChange={(event) => setSettings({ ...settings, opacity: Number(event.target.value) })} />
          </label>
          <label>{t(`字号 ${fontSize} px`, `Text size ${fontSize} px`)}
            <input type="range" min="14" max="36" value={fontSize} onChange={(event) => setSettings({ ...settings, fontSize: Number(event.target.value) })} />
          </label>
          <label className="pt-check"><input type="checkbox" checked={antiOverlap} onChange={(event) => setSettings({ ...settings, antiOverlap: event.target.checked })} />
            {t("防止弹幕重叠", "Prevent overlapping comments")}
          </label>
        </div>
        <form onSubmit={(event) => {
          event.preventDefault();
          const next = keywords(draft.split("\n"));
          setDraft(next.join("\n"));
          setPage(0);
          setSettings({ ...settings, blocked: next });
          setFilterSaved(true);
        }}>
          <label>{t("屏蔽关键词（每行一个）", "Blocked keywords (one per line)")}
            <textarea rows={3} maxLength={1944} value={draft} onChange={(event) => { setDraft(event.target.value); setFilterSaved(false); }} />
          </label>
          <button type="submit">{t("保存屏蔽规则", "Save filters")}</button>
          {filterSaved && <small role="status">{t("已更新屏蔽规则。", "Filters updated.")}</small>}
        </form>
      </details>
      <section className="pt-group" aria-label={t("查找弹幕", "Find comments")}>
      <h3 className="pt-group-title">{t("查找弹幕", "Find comments")}</h3>
      <form
        className="pt-fields pt-fields-form"
        onSubmit={(e) => {
          e.preventDefault();
          search();
        }}
      >
        <label>
          {t("片名", "Title")}
          <input
            type="search"
            required
            maxLength={180}
            value={term}
            onChange={(e) => setTerm(e.target.value)}
          />
        </label>
        <button disabled={busy || !term.trim()}>{t("搜索", "Search")}</button>
      </form>
      {!!shows.length && (
        <label>
          {t("匹配片名", "Matching title")}
          <select
            value={show}
            disabled={busy}
            onChange={(e) => select(Number(e.target.value))}
          >
            <option value="0">{t("选择片名", "Choose a title")}</option>
            {shows.map((s) => (
              <option key={s.animeId} value={s.animeId}>
                {s.animeTitle}
              </option>
            ))}
          </select>
        </label>
      )}
      {!!episodes.length && (
        <div className="pt-row">
          <label>
            {t("弹幕集数", "Comment episode")}
            <select
              value={pick}
              onChange={(e) => setPick(Number(e.target.value))}
            >
              {episodes.map((e, i) => (
                <option value={e.episodeId} key={e.episodeId}>
                  {e.episodeTitle || t(`第 ${i + 1} 集`, `Episode ${i + 1}`)}
                </option>
              ))}
            </select>
          </label>
          <button
            className="pt-primary"
            disabled={busy}
            onClick={() => void run((signal) => comments(signal, pick))}
          >
            {t("载入弹幕", "Load comments")}
          </button>
        </div>
      )}
      </section>
      {busy && (
        <button
          onClick={() => {
            controller.current?.abort();
            setBusy(false);
            setStatus("");
          }}
        >
          {t("取消", "Cancel")}
        </button>
      )}
      <div role="status">
        {busy
          ? t("正在连接弹幕服务…", "Contacting the comment service…")
          : status === "nomatch"
            ? t(
                "未找到唯一匹配，请按片名搜索。",
                "No exact match. Search by title to choose an episode.",
              )
            : status === "loaded"
              ? items.length
                ? t(
                    `已载入 ${items.length} 条弹幕${commentsToShow.length < items.length ? `，已屏蔽 ${items.length - commentsToShow.length} 条` : ""}。`,
                    `${items.length} ${items.length === 1 ? "comment" : "comments"} loaded${commentsToShow.length < items.length ? `, ${items.length - commentsToShow.length} filtered` : ""}.`,
                  )
                : t("本集暂无弹幕。", "No comments for this episode yet.")
              : status === "empty"
                ? t("没有找到结果。", "No results found.")
                : status === "error"
                  ? t(
                      "弹幕暂不可用，请稍后重试。",
                      "Comments are unavailable. Please try again later.",
                    )
                  : null}
      </div>
    </div>}
    </>
  );
}
