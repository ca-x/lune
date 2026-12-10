import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { api, query } from "../api";
import { audioChoices, watchMediaChoices, type PlayerAudioTracks } from "../player-tools/mediaChoices";
import { usePlugins } from "../plugins";
import { useText } from "../preferences";
import type { Item } from "./api";

type Track = {
  index: number;
  codecName?: string;
  tags?: { title?: string; language?: string };
};
type Graph = { context: AudioContext; video: HTMLVideoElement; gain: GainNode };
const AUDIO_START_LIMIT_MS = 22_000;

export function useNasAudio(item: Item, video: HTMLVideoElement | null): PlayerAudioTracks | undefined {
  const t = useText();
  const { user } = usePlugins();
  const base = `/api/nas/items/${encodeURIComponent(item.id)}`;
  const [nativeSelection, setNativeSelection] = useState(false);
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

  useEffect(() => () => { void graph.current?.context.close().catch(() => {}); }, []);
  useEffect(() => {
    if (video) return watchMediaChoices(video, () => setNativeSelection(audioChoices(video).labels.length > 1));
  }, [video]);

  function choose(value: string) {
    setFailed(false);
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
    let started = false;
    let resumeAfterBuffer = false;
    let startupTimer: number | undefined;
    const clearStartupTimer = () => {
      window.clearTimeout(startupTimer);
      startupTimer = undefined;
    };
    const restore = () => { gain.gain.value = 1; };
    const resumeVideo = () => {
      if (!resumeAfterBuffer) return;
      resumeAfterBuffer = false;
      void video.play().catch(() => {});
    };
    const failure = () => {
      if (!active) return;
      restore();
      resumeVideo();
      setTrack(undefined);
      setLoading(false);
      setFailed(true);
    };
    const load = () => {
      clearStartupTimer();
      start = video.currentTime;
      ready = started = false;
      align = open = true;
      lastRestart = performance.now();
      // Keep the seek position fixed while a new SMB/FFmpeg stream buffers.
      // A progressive response may build its audio buffer slower than the video clock.
      resumeAfterBuffer ||= !video.paused;
      if (resumeAfterBuffer) video.pause();
      setLoading(true);
      startupTimer = window.setTimeout(failure, AUDIO_START_LIMIT_MS);
      audio.src = query(`${base}/audio`, { source: item.sourceId, track, start: start.toFixed(3) });
      audio.load();
    };
    const volume = () => {
      audio.volume = video.volume;
      audio.muted = video.muted;
    };
    const sync = () => {
      if (resumeAfterBuffer) return;
      if (video.paused || video.seeking || stalled || video.ended) {
        audio.pause();
        if (video.paused || video.seeking || video.ended) {
          clearStartupTimer();
          if (!started) setLoading(false);
        }
        return;
      }
      if (!open) {
        load();
        return;
      }
      if (!started && startupTimer === undefined) {
        setLoading(true);
        startupTimer = window.setTimeout(failure, AUDIO_START_LIMIT_MS);
      }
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
      if (Math.abs(drift) > 1.25) {
        // Let the first response build a seekable buffer before considering another request.
        if (!started) return;
        if (performance.now() - lastRestart > 5000) {
          load();
          return;
        }
      }
      audio.playbackRate = Math.min(4, video.playbackRate * (Math.abs(drift) < 0.1 ? 1 : drift > 0 ? 1.08 : 0.92));
      if (audio.paused && !play) {
        play = audio.play();
        void play.catch((error: unknown) => {
          if (!(error instanceof DOMException) || error.name !== "AbortError") failure();
        }).finally(() => { play = undefined; });
      }
    };
    const available = () => { ready = true; resumeVideo(); sync(); };
    const playing = () => { stalled = false; sync(); };
    const wait = () => { stalled = true; audio.pause(); };
    const seeked = () => {
      audio.pause();
      open = false;
      clearStartupTimer();
      setLoading(false);
      stalled = video.readyState < HTMLMediaElement.HAVE_FUTURE_DATA;
      if (resumeAfterBuffer) load();
      else sync();
    };
    const audioPlaying = () => {
      started = true;
      clearStartupTimer();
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
    sync();
    return () => {
      active = false;
      clearStartupTimer();
      restore();
      for (const [name, listener] of Object.entries(events)) video.removeEventListener(name, listener);
      audio.removeEventListener("canplay", available);
      audio.removeEventListener("playing", audioPlaying);
      audio.removeEventListener("error", failure);
      audio.removeEventListener("ended", restore);
      audio.pause();
      audio.removeAttribute("src");
      audio.load();
      if (video.isConnected) resumeVideo();
    };
  }, [video, track, nativeSelection, base, item.sourceId]);

  if (tracks.length < 2 || typeof AudioContext !== "function") return;
  return {
    options: [
      { id: "original", label: t("原始音轨", "Original audio") },
      ...tracks.map((stream, index) => ({
        id: String(stream.index),
        label: [
          stream.tags?.title || t(`音轨 ${index + 1}`, `Track ${index + 1}`),
          stream.tags?.language,
          stream.codecName?.toUpperCase(),
        ].filter(Boolean).join(" · "),
      })),
    ],
    selected: track === undefined ? "original" : String(track),
    select: choose,
    status: failed
      ? t("音轨切换失败，已恢复原始音轨。", "Could not switch tracks. Original audio restored.")
      : loading && track !== undefined ? t("正在加载音轨…", "Loading audio track…") : undefined,
  };
}
