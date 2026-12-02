import { useEffect, useRef, useState } from "react";
import type Artplayer from "artplayer";
import type { Mode, Result as Danmuku } from "artplayer-plugin-danmuku";
import { api, query } from "../api";
import { overlay, type Comment } from "./overlay";
import type { PlayerToolsProps, Text } from "../PlayerTools";

type Episode = {
  episodeId: number;
  episodeTitle: string;
  number: number | null;
};
type Show = { animeId: number; animeTitle: string; episodes: Episode[] };
export function DanmuPanel({
  art,
  title,
  episode,
  t,
  open,
}: PlayerToolsProps & { art: Artplayer; t: Text; open: boolean }) {
  const [term, setTerm] = useState(title),
    [shows, setShows] = useState<Show[]>([]),
    [show, setShow] = useState(0);
  const [episodes, setEpisodes] = useState<Episode[]>([]),
    [pick, setPick] = useState(0),
    [items, setItems] = useState<Comment[]>([]);
  const [visible, setVisible] = useState(true),
    [busy, setBusy] = useState(false),
    [status, setStatus] = useState("");
  const controller = useRef<AbortController | null>(null);
  const renderQueue = useRef(Promise.resolve());
  const [renderer, setRenderer] = useState<Danmuku>();
  const [opacity, setOpacity] = useState(0.8);
  const [fontSize, setFontSize] = useState(24);
  const [antiOverlap, setAntiOverlap] = useState(true);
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
          danmuku: items.map((comment) => ({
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
  }, [art, renderer, items]);
  useEffect(() => {
    if (!renderer) return;
    renderer.config({ ...renderer.option, opacity, fontSize, antiOverlap });
    if (visible) renderer.show();
    else renderer.hide();
  }, [renderer, visible, opacity, fontSize, antiOverlap]);
  const trackName = t("弹幕", "Danmu");
  useEffect(() => {
    const video = art.video as HTMLVideoElement & { webkitDisplayingFullscreen?: boolean };
    if (!visible || !items.length || !("webkitDisplayingFullscreen" in video)) return;
    let cleanup: ReturnType<typeof overlay>;
    function enter() { cleanup ??= overlay(video, items, trackName); }
    function exit() { cleanup?.(); cleanup = undefined; }
    video.addEventListener("webkitbeginfullscreen", enter);
    video.addEventListener("webkitendfullscreen", exit);
    if (video.webkitDisplayingFullscreen) enter();
    return () => {
      video.removeEventListener("webkitbeginfullscreen", enter);
      video.removeEventListener("webkitendfullscreen", exit);
      exit();
    };
  }, [art, items, trackName, visible]);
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
    setItems(data.danmu);
    setVisible(true);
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
  if (!open) return null;
  return (
    <div className="pt-body">
      <div className="pt-row">
        <button
          disabled={busy}
          onClick={() => void run((signal) => comments(signal))}
        >
          {t("匹配本集", "Match this episode")}
        </button>
        {!!items.length && (
          <label className="pt-check">
            <input
              type="checkbox"
              checked={visible}
              onChange={(e) => setVisible(e.target.checked)}
            />
            {t("显示弹幕", "Show comments")}
          </label>
        )}
      </div>
      {renderer && visible && (
        <div className="art-danmu-style">
          <label>{t(`不透明度 ${Math.round(opacity * 100)}%`, `Opacity ${Math.round(opacity * 100)}%`)}
            <input type="range" min="0.1" max="1" step="0.1" value={opacity} onChange={(event) => setOpacity(Number(event.target.value))} />
          </label>
          <label>{t(`字号 ${fontSize} px`, `Text size ${fontSize} px`)}
            <input type="range" min="14" max="36" value={fontSize} onChange={(event) => setFontSize(Number(event.target.value))} />
          </label>
          <label className="pt-check"><input type="checkbox" checked={antiOverlap} onChange={(event) => setAntiOverlap(event.target.checked)} />
            {t("防止弹幕重叠", "Prevent overlapping comments")}
          </label>
        </div>
      )}
      <form
        onSubmit={(e) => {
          e.preventDefault();
          search();
        }}
      >
        <label>
          {t("按片名查找弹幕", "Find comments by title")}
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
                    `已载入 ${items.length} 条弹幕。`,
                    items.length === 1
                      ? "1 comment loaded."
                      : `${items.length} comments loaded.`,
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
    </div>
  );
}
