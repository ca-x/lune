import { useEffect, useRef, useState } from "react";
import {
  Dialog,
  DialogTrigger,
  Heading,
  Modal,
  ModalOverlay,
} from "react-aria-components";
import { Link, Navigate, useLocation, useNavigate } from "react-router-dom";
import { ArrowLeft, Check, ChevronRight, ListVideo, X } from "lucide-react";
import { client, message, query, useApi, type Film, type Site } from "./api";
import { matchingEpisode } from "./sourceEpisodes";
import { useSourceSearch } from "./useSourceSearch";
import { useText } from "./preferences";
import { Button, Problem, Waiting } from "./ui";
import "./source-choice.css";

function normalized(title: string) {
  return title
    .normalize("NFKC")
    .toLowerCase()
    .replace(/[\s\p{P}]+/gu, "");
}
function matches(item: Film, title: string, year?: string) {
  const known = (value?: string) => /^\d{4}$/.test(value || "");
  return (
    normalized(item.title) === normalized(title) &&
    (!known(year) || !known(item.year) || item.year === year)
  );
}
function useMatches(term: string) {
  const site = client.getQueryData<Site>(["/api/server-config"]);
  return useSourceSearch(term, site?.FluidSearch !== false);
}
type SwitchProps = {
  film: Film;
  episode: number;
  video: HTMLVideoElement | null;
};
function SourceList({
  film,
  episode,
  video,
  close,
}: SwitchProps & { close: () => void }) {
  const t = useText();
  const nav = useNavigate();
  const location = useLocation();
  const { progress, retry } = useMatches(film.title);
  const [selected, select] = useState<Film>();
  const detail = useApi<Film>(
    query("/api/detail", { source: selected?.source, id: selected?.id }),
    !!selected,
  );
  const episodeToPlay =
    detail.data && matchingEpisode(film, episode, detail.data);
  const committed = useRef(false);
  function play(index: number) {
    if (!selected || committed.current) return;
    committed.current = true;
    const time =
      episodeToPlay && video && Number.isFinite(video.currentTime)
        ? Math.floor(video.currentTime)
        : 0;
    close();
    nav(
      query("/play", {
        source: selected.source,
        id: selected.id,
        episode: index,
        t: time,
      }),
      {
        replace: true,
        state: {
          searchFrom: location.state?.searchFrom,
          autoplay: !!video && !video.paused,
        },
      },
    );
  }
  useEffect(() => {
    if (episodeToPlay) play(episodeToPlay);
  }, [episodeToPlay, selected, video]);
  const options = progress.results.filter(
    (f) => f.source !== film.source && matches(f, film.title, film.year),
  );
  return (
    <>
      <header className="picker-head">
        <div>
          <p>{film.title}</p>
          <Heading slot="title">
            {selected
              ? t("匹配剧集", "Match episode")
              : t("切换片源", "Switch source")}
          </Heading>
        </div>
        <Button
          className="icon-btn picker-close"
          aria-label={t("关闭", "Close")}
          onPress={close}
        >
          <X size={19} />
        </Button>
      </header>
      {selected ? (
        <section className="picker-body">
          <Button
            className="text-action picker-back"
            onPress={() => select(undefined)}
          >
            <ArrowLeft size={16} />
            {t("全部片源", "All sources")}
          </Button>
          <h3>{selected.source_name}</h3>
          {detail.isPending && (
            <Waiting>{t("正在读取剧集…", "Loading episodes…")}</Waiting>
          )}
          {detail.isError && (
            <Problem retry={() => detail.refetch()}>
              {message(detail.error)}
            </Problem>
          )}
          {detail.data &&
            !episodeToPlay &&
            (detail.data.episodes?.length ? (
              <>
                <p className="picker-note">
                  {t(
                    "集号不同，请选择要从头播放的剧集。",
                    "The episodes differ. Choose one to play from the beginning.",
                  )}
                </p>
                <div className="picker-episodes">
                  {detail.data.episodes.map((_, i) => (
                    <Button key={i} onPress={() => play(i + 1)}>
                      {detail.data?.episodes_titles?.[i] ||
                        t(`第 ${i + 1} 集`, `Episode ${i + 1}`)}
                    </Button>
                  ))}
                </div>
              </>
            ) : (
              <p className="picker-note">
                {t(
                  "这个片源暂无可播放剧集。",
                  "This source has no playable episodes.",
                )}
              </p>
            ))}
        </section>
      ) : (
        <section className="picker-body">
          <div className="picker-current">
            <Check size={18} aria-hidden />
            <strong>{film.source_name}</strong>
            <small>{t("当前片源", "Current source")}</small>
          </div>
          {options.map((f) => (
            <Button
              className="picker-row"
              key={`${f.source}+${f.id}`}
              onPress={() => select(f)}
            >
              <span>
                <strong>{f.source_name}</strong>
                <small>
                  {[
                    f.year?.match(/^\d{4}$/)?.[0],
                    f.remarks ||
                      (f.episodes?.length && f.episodes.length > 1
                        ? t(
                            `${f.episodes.length} 集`,
                            `${f.episodes.length} episodes`,
                          )
                        : undefined),
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </small>
              </span>
              <ChevronRight size={17} />
            </Button>
          ))}
          {!progress.finished && (
            <Waiting>
              {t("正在查找其他片源…", "Looking for other sources…")}
            </Waiting>
          )}
          {(progress.error || progress.failures > 0) && (
            <Problem retry={retry}>
              {progress.error ||
                t("部分片源暂时无法连接", "Some sources are unavailable")}
            </Problem>
          )}
          {progress.finished &&
            !progress.error &&
            !progress.failures &&
            !options.length && (
              <p className="picker-note">
                {t(
                  "暂时没有其他匹配的片源。",
                  "No other matching sources found.",
                )}
              </p>
            )}
        </section>
      )}
    </>
  );
}
export function SwitchSource(props: SwitchProps) {
  const t = useText();
  return (
    <DialogTrigger>
      <Button className="text-action source-trigger">
        <ListVideo size={17} aria-hidden />
        {t("切换片源", "Switch source")}
      </Button>
      <ModalOverlay className="source-scrim" isDismissable>
        <Modal className="source-sheet">
          <Dialog className="source-picker">
            {({ close }) => <SourceList {...props} close={close} />}
          </Dialog>
        </Modal>
      </ModalOverlay>
    </DialogTrigger>
  );
}
export function ResolveTitle({ params }: { params: URLSearchParams }) {
  const t = useText(),
    title = params.get("title") || params.get("stitle") || "",
    term = params.get("stitle") || title,
    year = params.get("year") || undefined,
    { progress, retry } = useMatches(term),
    match = progress.results.find(
      (f) => matches(f, title, year) || matches(f, term, year),
    );
  if (match) {
    const next = new URLSearchParams(params);
    next.set("source", match.source);
    next.set("id", match.id);
    return <Navigate replace to={`/play?${next}`} />;
  }
  return (
    <>
      <header className="page-intro">
        <h1>{title}</h1>
      </header>
      {!progress.finished && (
        <Waiting>{t("正在匹配播放源…", "Finding a playback source…")}</Waiting>
      )}
      {(progress.error || progress.failures > 0) && (
        <Problem retry={retry}>
          {progress.error ||
            t("部分片源暂时无法连接", "Some sources are unavailable")}
        </Problem>
      )}
      {progress.finished && !progress.error && (
        <p>{t("找不到匹配的播放源", "No matching playback source found")}</p>
      )}
      <Link className="text-action" to={query("/search", { q: term })}>
        {t("查看全部搜索结果", "See all search results")}
      </Link>
    </>
  );
}
