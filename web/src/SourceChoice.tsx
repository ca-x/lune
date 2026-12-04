import { useEffect, useRef, useState } from "react";
import {
  Dialog,
  DialogTrigger,
  Heading,
  Modal,
  ModalOverlay,
} from "react-aria-components";
import { useLocation, useNavigate } from "react-router-dom";
import { ArrowLeft, Check, ChevronRight, ListVideo, X } from "lucide-react";
import { client, message, query, useApi, type Film, type Site, type Session } from "./api";
import { candidateHints, candidateKey, matchingCandidates, type SourceCandidate } from "./sourceCandidates";
import { useEnabledSourceKeys, usePluginEnabled } from "./plugins";
import { rememberSource, sampleLabel } from "./smartSources";
import { matchingEpisode } from "./sourceEpisodes";
import { useSourceSearch } from "./useSourceSearch";
import { useText } from "./preferences";
import { Button, Problem, Waiting } from "./ui";
import { ListSkeleton } from "./ListSkeleton";
import type { AggregateMatches } from "./AggregatePlayer";
import "./source-choice.css";

function useMatches(term: string) {
  const site = client.getQueryData<Site>(["/api/server-config"]);
  return useSourceSearch(term, site?.FluidSearch !== false);
}
type SwitchProps = {
  film: Film;
  episode: number;
  video: HTMLVideoElement | null;
  matches?: AggregateMatches;
};
function SearchedList(props: SwitchProps & { close: () => void }) {
  const search = useMatches(props.film.title);
  const loc = useLocation();
  const { title, year } = props.film;
  const candidates = matchingCandidates([...candidateHints(loc.state?.candidates), ...search.progress.results], title, title, year);
  return <SourceList {...props} matches={{ ...search, candidates }} />;
}
function SourceList({
  film,
  episode,
  video,
  close,
  matches,
}: SwitchProps & { close: () => void; matches: NonNullable<SwitchProps["matches"]> }) {
  const t = useText();
  const nav = useNavigate();
  const location = useLocation();
  const { progress, retry, findMore } = matches;
  useEffect(() => { findMore?.(); }, [findMore]);
  const permitted = useEnabledSourceKeys("playback");
  const [selected, select] = useState<SourceCandidate>();
  const detail = useApi<Film>(
    query("/api/detail", { source: selected?.source, id: selected?.id }),
    !!selected && !!permitted?.has(selected.source),
  );
  useEffect(() => { if (selected && !permitted?.has(selected.source)) select(undefined); }, [selected, permitted]);
  const episodeToPlay =
    selected && permitted?.has(selected.source) && detail.data && matchingEpisode(film, episode, detail.data);
  const committed = useRef(false);
  function play(index: number) {
    if (!selected || committed.current || !permitted?.has(selected.source)) return;
    const user = client.getQueryData<Session>(["/api/session"])?.username;
    if (user) rememberSource(user, selected);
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
          candidates: location.state?.candidates,
          searchFrom: location.state?.searchFrom,
          autoplay: !!video && !video.paused,
          directPlaybackKey: JSON.stringify([selected.source, selected.id, location.key]),
        },
      },
    );
  }
  useEffect(() => {
    if (episodeToPlay) play(episodeToPlay);
  }, [episodeToPlay, selected, video]);
  const options = matches.candidates.filter((f) => permitted?.has(f.source) && candidateKey(f) !== candidateKey(film));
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
            <ListSkeleton className="picker-episodes picker-episodes-loading" count={5}
              label={t("正在读取剧集…", "Loading episodes…")} />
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
          <dl className="source-current">
            <dt>{t("当前片源", "Current source")}</dt>
            <dd><strong>{film.source_name}</strong><Check size={18} aria-hidden /></dd>
          </dl>
          {options.length > 0 && <>
            <h3 className="source-alternatives">{t("其他片源", "Other sources")}</h3>
            <ul className="source-options">
              {options.map((f) => (
                <li key={`${f.source}+${f.id}`}>
                  <Button
                    className="picker-row"
                    onPress={() => select(f)}
                  >
                    <span>
                      <strong>{f.source_name}</strong>
                      <small>
                        {f.year?.match(/^\d{4}$/)?.[0]}
                      </small>
                    </span>
                    <ChevronRight size={17} />
                  </Button>
                </li>
              ))}
            </ul>
          </>}
          {matches.samples && options.some(item => matches.samples!.has(candidateKey(item))) && <details className="aggregate-measurements"><summary>{t("本次实测", "Measured this session")}</summary>
            <dl>{options.map(item => {
              const sample = matches.samples?.get(candidateKey(item))?.sample;
              if (!sample) return null;
              return <div key={candidateKey(item)}><dt>{item.source_name}</dt><dd>{sampleLabel(sample,t)}</dd></div>;
            })}</dl>
          </details>}
          {!progress.finished && (options.length === 0 ? (
            <ListSkeleton count={3} label={t("正在查找其他片源…", "Looking for other sources…")} />
          ) : (
            <Waiting>
              {t("正在查找其他片源…", "Looking for other sources…")}
            </Waiting>
          ))}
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
export function SwitchSource({ onOpenChange, ...props }: SwitchProps & { onOpenChange?: (open: boolean) => void }) {
  const smart = usePluginEnabled("smart-source") === true;
  const t = useText();
  return (
    <DialogTrigger onOpenChange={onOpenChange}>
      <Button className="text-action source-trigger">
        <ListVideo size={17} aria-hidden />
        {t("切换片源", "Switch source")}
      </Button>
      <ModalOverlay className="source-scrim" isDismissable>
        <Modal className="source-sheet">
          <Dialog className="source-picker">
            {({ close }) => props.matches && (smart || props.matches.findMore)
              ? <SourceList {...props} matches={props.matches} close={close} />
              : <SearchedList {...props} close={close} />}
          </Dialog>
        </Modal>
      </ModalOverlay>
    </DialogTrigger>
  );
}
