import { useCallback, useEffect, useId, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { api, query } from "../api";
import Media from "../media";
import NasMetadata from "../NasMetadata";
import PlayerStage from "../player-tools/PlayerStage";
import { audioChoices, selectAudio, watchMediaChoices } from "../player-tools/mediaChoices";
import { usePlugins } from "../plugins";
import { useText } from "../preferences";
import type { Item } from "./api";
import "./audio.css";

type Track = {
  index: number;
  codecName?: string;
  tags?: { title?: string; language?: string };
};
type Graph = { context: AudioContext; video: HTMLVideoElement; gain: GainNode };

export default function NasVideo({ item, path, owner, changed }: {
  item: Item;
  path: string;
  owner: boolean;
  changed: () => void;
}) {
  const t = useText();
  const title = item.displayTitle || item.name;
  const id = useId();
  const { user } = usePlugins();
  const base = `/api/nas/items/${encodeURIComponent(item.id)}`;
  const [video, setVideo] = useState<HTMLVideoElement | null>(null);
  const [native, setNative] = useState<ReturnType<typeof audioChoices>>();
  const nativeSelection = native && native.labels.length > 1 ? native : undefined;
  const { data: tracks = [] } = useQuery({
    queryKey: ["nas-library", user, "audio", item.sourceId, item.id],
    queryFn: ({ signal }) => api<Track[]>(query(`${base}/audio-tracks`, { source: item.sourceId }), { signal }),
    enabled: !!video && !nativeSelection,
    staleTime: 120_000,
    retry: false,
    refetchOnWindowFocus: false,
  });
  const [track, setTrack] = useState<number>();
  const [loading, setLoading] = useState(false);
  const [failed, setFailed] = useState(false);
  const graph = useRef<Graph>(null);
  const receiveVideo = useCallback((element: HTMLVideoElement | null) => setVideo(element), []);

  useEffect(() => () => { void graph.current?.context.close().catch(() => {}); }, []);
  useEffect(() => {
    if (video) return watchMediaChoices(video, () => setNative(audioChoices(video)));
  }, [video]);

  function choose(value: string) {
    setFailed(false);
    if (video && nativeSelection) {
      selectAudio(video, Number(value));
      setTrack(undefined);
      return;
    }
    if (value === "original") {
      setLoading(false);
      setTrack(undefined);
      return;
    }
    if (!video) return;
    try {
      let current = graph.current;
      if (current?.video !== video) {
        if (current) void current.context.close().catch(() => {});
        const context = new AudioContext();
        const gain = context.createGain();
        try {
          context.createMediaElementSource(video).connect(gain).connect(context.destination);
        } catch (error) {
          void context.close().catch(() => {});
          throw error;
        }
        current = graph.current = { context, video, gain };
      }
      void current.context.resume().catch(() => {
        if (graph.current !== current) return;
        setTrack(undefined);
        setLoading(false);
        setFailed(true);
      });
      setTrack(Number(value));
    } catch {
      setFailed(true);
    }
  }

  useEffect(() => {
    const current = graph.current;
    if (!video || track === undefined || nativeSelection || current?.video !== video) return;
    const { gain } = current;
    const audio = new Audio();
    audio.preload = "auto";
    let start = 0;
    let ready = false;
    let stalled = video.readyState < HTMLMediaElement.HAVE_FUTURE_DATA;
    let active = true;
    let lastRestart = 0;
    let open = false;
    let play: Promise<void> | undefined;
    let align = true;
    const restore = () => { gain.gain.value = 1; };
    const failure = () => {
      if (!active) return;
      restore();
      setTrack(undefined);
      setLoading(false);
      setFailed(true);
    };
    const load = () => {
      start = video.currentTime;
      ready = false;
      align = open = true;
      lastRestart = performance.now();
      setLoading(true);
      audio.src = query(`${base}/audio`, { source: item.sourceId, track, start: start.toFixed(3) });
      audio.load();
    };
    const volume = () => {
      audio.volume = video.volume;
      audio.muted = video.muted;
    };
    const sync = () => {
      if (video.paused || video.seeking || stalled || video.ended) {
        audio.pause();
        return;
      }
      if (!open) load();
      if (!ready) return;
      const desired = video.currentTime - start;
      if (align || Math.abs(desired - audio.currentTime) > 0.4) {
        for (let i = 0; i < audio.buffered.length; i++) {
          if (desired < audio.buffered.start(i) || desired >= audio.buffered.end(i)) continue;
          align = false;
          audio.currentTime = desired;
          break;
        }
      }
      const drift = desired - audio.currentTime;
      if (Math.abs(drift) > 1.25 && performance.now() - lastRestart > 5000) {
        load();
        return;
      }
      audio.playbackRate = Math.min(4, video.playbackRate * (Math.abs(drift) < 0.1 ? 1 : drift > 0 ? 1.08 : 0.92));
      if (audio.paused && !play) {
        play = audio.play();
        void play.catch((error: unknown) => {
          if (!(error instanceof DOMException) || error.name !== "AbortError") failure();
        }).finally(() => { play = undefined; });
      }
    };
    const available = () => { ready = true; sync(); };
    const playing = () => { stalled = false; sync(); };
    const wait = () => { stalled = true; audio.pause(); };
    const seeked = () => {
      audio.pause();
      open = false;
      stalled = video.readyState < HTMLMediaElement.HAVE_FUTURE_DATA;
      sync();
    };
    const audioPlaying = () => {
      gain.gain.value = 0;
      setLoading(false);
    };
    const events = { playing, pause: sync, waiting: wait, seeking: wait, seeked, ended: sync, ratechange: sync, timeupdate: sync, volumechange: volume };
    for (const [name, listener] of Object.entries(events)) video.addEventListener(name, listener);
    audio.addEventListener("canplay", available);
    audio.addEventListener("playing", audioPlaying);
    audio.addEventListener("error", failure);
    audio.addEventListener("ended", restore);
    volume();
    if (!video.paused) load();
    return () => {
      active = false;
      restore();
      for (const [name, listener] of Object.entries(events)) video.removeEventListener(name, listener);
      audio.removeEventListener("canplay", available);
      audio.removeEventListener("playing", audioPlaying);
      audio.removeEventListener("error", failure);
      audio.removeEventListener("ended", restore);
      audio.pause();
      audio.removeAttribute("src");
      audio.load();
    };
  }, [video, track, nativeSelection, base, item.sourceId]);

  const browserTracks = nativeSelection?.labels;
  const audioControl = browserTracks || (tracks.length > 1 && typeof AudioContext === "function") ? (
    <div className="nas-audio-controls">
      <label htmlFor={id}>{t("音轨", "Audio track")}</label>
      <select id={id} value={nativeSelection?.selected ?? track ?? "original"} onChange={(event) => choose(event.target.value)} disabled={!video}>
        {browserTracks ? (
          <>
            {nativeSelection?.selected === -1 && <option value={-1} disabled>{t("原始音轨", "Original audio")}</option>}
            {browserTracks.map((label, index) => <option value={index} key={index}>{label || t(`音轨 ${index + 1}`, `Track ${index + 1}`)}</option>)}
          </>
        ) : (
          <>
            <option value="original">{t("原始音轨", "Original audio")}</option>
            {tracks.map((stream, index) => <option value={stream.index} key={stream.index}>
              {[stream.tags?.title || t(`音轨 ${index + 1}`, `Track ${index + 1}`), stream.tags?.language, stream.codecName?.toUpperCase()].filter(Boolean).join(" · ")}
            </option>)}
          </>
        )}
      </select>
      <span role="status">{failed ? t("音轨切换失败，已恢复原始音轨。", "Could not switch tracks. Original audio restored.") : loading && track !== undefined && !nativeSelection ? t("正在加载音轨…", "Loading audio track…") : null}</span>
    </div>
  ) : null;

  return (
    <>
      <PlayerStage title={title} viewModes overlay={audioControl}>
        <Media url={path} title={title} onElement={receiveVideo} />
      </PlayerStage>
      <NasMetadata item={item} owner={owner} onMatchChanged={changed} />
    </>
  );
}
