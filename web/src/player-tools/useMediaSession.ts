import { useEffect, useRef } from "react";
import type { AdjacentEpisode, TogglePlayback } from "./ArtMedia";
import { jump, savedSeekStep } from "./playback";

let activeVideo: HTMLVideoElement | undefined;

export function useMediaSession(video: HTMLVideoElement | undefined, title: string, cover: string,
  togglePlayback: TogglePlayback, adjacent: AdjacentEpisode | undefined) {
  const controls = useRef({ title, cover, togglePlayback, adjacent });
  controls.current = { title, cover, togglePlayback, adjacent };
  const refresh = useRef<() => void>(undefined);
  useEffect(() => {
    const session = navigator.mediaSession;
    if (!video || !session || typeof session.setActionHandler !== "function") return;
    const element = video;

    function setAction(action: MediaSessionAction, handler: MediaSessionActionHandler | null) {
      try { session.setActionHandler(action, handler); } catch { /* Support varies by action. */ }
    }
    function setPosition(position?: MediaPositionState) {
      try { session.setPositionState?.(position); } catch { /* Position reporting is optional. */ }
    }
    function seek(position: number | undefined, fast = false) {
      const { duration } = element;
      if (position === undefined || !Number.isFinite(position) || !Number.isFinite(duration) || duration <= 0) return;
      const target = Math.max(0, Math.min(position, duration));
      if (fast && typeof element.fastSeek === "function" && element.seekable.length) element.fastSeek(target);
      else jump(element, target - element.currentTime);
    }
    function relativeSeek(direction: -1 | 1, offset = savedSeekStep()) {
      if (Number.isFinite(offset)) jump(element, direction * offset);
    }
    function updateMetadata() {
      if (activeVideo !== element) return;
      const { title, cover, adjacent } = controls.current;
      if (typeof MediaMetadata === "function") {
        session.metadata = new MediaMetadata({ title, artwork: cover ? [{ src: cover }] : [] });
      }
      setAction("previoustrack", adjacent?.available?.previous ? () => { controls.current.adjacent?.(-1); } : null);
      setAction("nexttrack", adjacent?.available?.next ? () => { controls.current.adjacent?.(1); } : null);
    }
    function sync() {
      if (activeVideo !== element) return;
      const { paused, ended, duration, currentTime, playbackRate, currentSrc, error } = element;
      session.playbackState = !currentSrc || error ? "none" : paused || ended ? "paused" : "playing";
      if (Number.isFinite(duration) && duration > 0 && Number.isFinite(currentTime) && playbackRate > 0) {
        setPosition({ duration, position: Math.max(0, Math.min(currentTime, duration)), playbackRate });
      } else setPosition();
    }
    const actions = {
      play: () => { if (element.paused) controls.current.togglePlayback(element, "play"); },
      pause: () => { if (!element.paused) controls.current.togglePlayback(element, "pause"); },
      seekbackward: ({ seekOffset }: MediaSessionActionDetails) => relativeSeek(-1, seekOffset),
      seekforward: ({ seekOffset }: MediaSessionActionDetails) => relativeSeek(1, seekOffset),
      seekto: ({ seekTime, fastSeek }: MediaSessionActionDetails) => seek(seekTime, fastSeek),
    } satisfies Partial<Record<MediaSessionAction, MediaSessionActionHandler>>;
    const actionNames = Object.keys(actions) as (keyof typeof actions)[];
    function activate() {
      if (activeVideo !== element) {
        activeVideo = element;
        for (const name of actionNames) setAction(name, actions[name]);
        updateMetadata();
      }
      sync();
    }
    const events = ["pause", "ended", "loadedmetadata", "durationchange", "ratechange", "seeked", "emptied", "error"];
    element.addEventListener("play", activate);
    element.addEventListener("playing", sync);
    for (const event of events) element.addEventListener(event, sync);
    refresh.current = updateMetadata;
    if (!element.paused) activate();
    return () => {
      element.removeEventListener("play", activate);
      element.removeEventListener("playing", sync);
      for (const event of events) element.removeEventListener(event, sync);
      refresh.current = undefined;
      if (activeVideo !== element) return;
      activeVideo = undefined;
      for (const action of [...actionNames, "previoustrack", "nexttrack"] as const) setAction(action, null);
      session.metadata = null;
      session.playbackState = "none";
      setPosition();
    };
  }, [video]);
  const previous = adjacent?.available?.previous;
  const next = adjacent?.available?.next;
  useEffect(() => { refresh.current?.(); }, [title, cover, previous, next]);
}
