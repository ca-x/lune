import { useEffect, useRef, useState } from "react";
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
  video,
  title,
  episode,
  t,
  open,
}: PlayerToolsProps & { t: Text; open: boolean }) {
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
  useEffect(() => () => controller.current?.abort(), []);
  const trackName = t("弹幕", "Danmu");
  useEffect(
    () =>
      video && visible && items.length
        ? overlay(video, items, trackName)
        : undefined,
    [video, visible, items, trackName],
  );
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
