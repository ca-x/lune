import { PluginSourceIcon } from "./PluginSourceIcon";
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
import { useEnabledSourceKeys, usePluginSources, usePluginEnabled } from "./plugins";
import { rememberSource, selectSmart, useProbeMode, type Measurement, type Probe } from "./smartSources";
import { useParallelSources, useStreamStrategy } from "./player-tools/parallel";
import { deliveryGrade, latencyGrade } from "./player-tools/streamPolicy";
import { streamObservation } from "./player-tools/streamHistory";
import { episodeIdentity, matchingEpisode } from "./sourceEpisodes";
import { useSourceSearch } from "./useSourceSearch";
import { useText } from "./preferences";
import { Button, Problem, Waiting } from "./ui";
import { ListSkeleton } from "./ListSkeleton";
import type { AggregateMatches } from "./AggregatePlayer";
import "./source-choice.css";

type SampleState = { sample: Measurement; phase: "latency" | "body" | "done" };

function SourceMeasurements({ sample, phase }: SampleState) {
  const t = useText();
  const { latencyMs, headersOnly, bytesPerSecond, requiredBytesPerSecond, failed } = sample;
  const latency = latencyMs === undefined ? undefined : latencyGrade(latencyMs);
  const capacity = bytesPerSecond === undefined ? undefined : deliveryGrade(bytesPerSecond, requiredBytesPerSecond);
  const latencyText = latency === "fast" ? t("低", "Low") : latency === "fair" ? t("中", "Medium") : t("高", "High");
  const capacityText = capacity === "fast" ? t("余量充足", "Headroom") : capacity === "fair" ? t("接近所需", "Near demand") : t("低于所需", "Below demand");
  const missing = failed ? t("未测得", "Unavailable") : "—";
  return (
    <dl className="source-measurements">
      <div className="source-metric" data-tone={latency} data-probing={phase === "latency" || undefined}>
        <dt>{headersOnly ? t("响应头延迟", "Response header latency") : t("首包延迟", "First-byte latency")}</dt>
        <dd>{latencyMs === undefined ? (phase === "latency" ? t("等待响应", "Waiting") : missing) : `${latencyMs} ms`}
          {latency && <span>{latencyText}</span>}
        </dd>
      </div>
      <div className="source-metric" data-tone={capacity} data-probing={phase === "body" || undefined}>
        <dt>{t("有效吞吐", "Effective throughput")}</dt>
        <dd>{bytesPerSecond === undefined ? (phase === "body" ? t("取样中", "Reading") : missing) : `${Math.round(bytesPerSecond / 1024)} KiB/s`}
          {capacity && <span>{capacityText}</span>}
        </dd>
      </div>
      {!!sample.observedFragments && (
        <div className="source-played-sample">
          <dt>{t("近期实播", "Recent playback")}</dt>
          <dd>{t(`${sample.lateFragments ?? 0}/${sample.observedFragments} 段到达偏慢`,
            `${sample.lateFragments ?? 0}/${sample.observedFragments} segments delivered late`)}</dd>
        </div>
      )}
    </dl>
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
  const sources = usePluginSources("playback");
  const pluginKeys = new Set(sources.data?.filter(s => s.providerPlugin).map(s => s.key));
  const t = useText();
  const nav = useNavigate();
  const location = useLocation();
  const { progress, retry, findMore } = matches;
  useEffect(() => { findMore?.(); }, [findMore]);
  const permitted = useEnabledSourceKeys("playback");
  const account = client.getQueryData<Session>(["/api/session"])?.username ?? "";
  const smart = usePluginEnabled("smart-source") === true;
  const strategy = useStreamStrategy(account);
  const parallel = useParallelSources();
  const probeMode = useProbeMode();
  const canMeasure = smart && strategy !== "saving" && probeMode !== "weight";
  const probe = useRef<AbortController | undefined>(undefined);
  const list = useRef<HTMLUListElement>(null);
  const deferredOrder = useRef<string[] | undefined>(undefined);
  const [ranked, setRanked] = useState<string[]>([]);
  const [samples, setSamples] = useState<Record<string, SampleState>>({});
  const [checking, setChecking] = useState(false);
  const [measureStatus, setMeasureStatus] = useState<"sorted" | "error">();
  const [selected, select] = useState<SourceCandidate>();
  useEffect(() => {
    setChecking(false);
    setSamples({});
    setRanked([]);
    setMeasureStatus(undefined);
    deferredOrder.current = undefined;
    return () => probe.current?.abort();
  }, [account, canMeasure, probeMode, strategy, parallel, episode, film.source, film.id, selected]);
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
  const candidates = matches.candidates.filter((f) => permitted?.has(f.source) && candidateKey(f) !== candidateKey(film));
  const positions = new Map(ranked.map((key, index) => [key, index]));
  const options = [...candidates].sort((a, b) =>
    (positions.get(candidateKey(a)) ?? ranked.length) - (positions.get(candidateKey(b)) ?? ranked.length));
  async function measure() {
    probe.current?.abort();
    const controller = new AbortController();
    probe.current = controller;
    const measured = new Map<string, Probe>();
    deferredOrder.current = undefined;
    setSamples({});
    setChecking(true);
    setMeasureStatus(undefined);
    try {
      const ordered = await selectSmart([film, ...options], episode, measured, { remaining: 4 }, controller.signal, {
        account, parallel, strategy, reference: film, rate: video?.playbackRate,
        report: (candidate, sample, phase) => {
          if (!controller.signal.aborted)
            setSamples((values) => ({ ...values, [candidateKey(candidate)]: { sample, phase } }));
        },
      });
      if (controller.signal.aborted) return;
      const order = ordered.map(candidateKey);
      if (list.current?.contains(document.activeElement)) deferredOrder.current = order;
      else setRanked(order);
      setMeasureStatus([...measured.values()].some(({ sample }) => sample.latencyMs !== undefined) ? "sorted" : "error");
    } catch {
      if (!controller.signal.aborted) setMeasureStatus("error");
    } finally {
      if (!controller.signal.aborted) setChecking(false);
    }
  }
  function metrics(candidate: SourceCandidate) {
    const key = candidateKey(candidate);
    const isCurrent = key === candidateKey(film);
    const identity = isCurrent ? episode : episodeIdentity(film, episode);
    const history = identity === undefined ? undefined : streamObservation({
      account, source: candidate.source, id: candidate.id, episode: identity,
    }, video?.playbackRate ?? 1)?.sample;
    const previous = matches.samples?.get(key);
    const tested = previous?.film && (isCurrent ? episode : matchingEpisode(film, episode, previous.film));
    const saved = history ?? (tested !== undefined && tested === previous?.episode ? previous?.sample : undefined);
    const value = samples[key] ?? (saved && { sample: saved, phase: "done" as const });
    return value && <SourceMeasurements {...value} />;
  }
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
          <h3>{selected.source_name}{pluginKeys.has(selected.source) && <PluginSourceIcon />}</h3>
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
            <dd><strong>{film.source_name}{pluginKeys.has(film.source) && <PluginSourceIcon />}</strong><Check size={18} aria-hidden /></dd>
          </dl>
          {metrics(film)}
          {options.length > 0 && <>
            <div className="source-alternatives-head">
              <h3 className="source-alternatives">{t("其他片源", "Other sources")}</h3>
              {canMeasure && <Button className="text-action source-measure-button" aria-disabled={checking}
                onPress={() => { if (!checking) void measure(); }}>
                {checking ? t("测速中…", "Measuring…") : t("测速并排序", "Measure and sort")}
              </Button>}
            </div>
            {(checking || measureStatus) && <p className="source-measure-note" role="status">
              {checking ? t("正在检测最多四条线路。", "Checking up to four sources.") :
                measureStatus === "sorted" ? t("已完成测速。吞吐余量按当前倍速估算。", "Checks complete. Headroom is estimated at the current speed.") :
                t("暂未测得可用样本。", "No usable sample was available.")}
            </p>}
            <ul className="source-options" ref={list} onBlur={(event) => {
              if (deferredOrder.current && !event.currentTarget.contains(event.relatedTarget)) {
                setRanked(deferredOrder.current);
                deferredOrder.current = undefined;
              }
            }}>
              {options.map((f) => (
                <li key={`${f.source}+${f.id}`}>
                  <Button
                    className="picker-row"
                    onPress={() => select(f)}
                  >
                    <span>
                      <strong>{f.source_name}{pluginKeys.has(f.source) && <PluginSourceIcon />}</strong>
                      <small>
                        {f.year?.match(/^\d{4}$/)?.[0]}
                      </small>
                    </span>
                    <ChevronRight size={17} />
                  </Button>
                  {metrics(f)}
                </li>
              ))}
            </ul>
          </>}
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
  const label = t("切换片源", "Switch source");
  return (
    <DialogTrigger onOpenChange={onOpenChange}>
      <Button className="text-action source-trigger" aria-label={label}>
        <ListVideo size={17} aria-hidden />
        <span>{label}</span>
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
