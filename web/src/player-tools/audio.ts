import type Hls from "hls.js";

type NativeTrack = { label: string; language: string; enabled: boolean };
type NativeTracks = EventTarget & ArrayLike<NativeTrack>;
type AudioVideo = HTMLVideoElement & { audioTracks?: NativeTracks };
const engines = new WeakMap<HTMLVideoElement, Hls>();
const changed = "lune-audio-tracks";

/** Connect the active HLS instance without opening a second stream. */
export function bindHlsAudio(video: HTMLVideoElement, engine: Hls) {
  const events = (engine.constructor as typeof Hls).Events;
  const notify = () => video.dispatchEvent(new Event(changed));
  const detach = () => {
    engine.off(events.AUDIO_TRACKS_UPDATED, notify);
    engine.off(events.AUDIO_TRACK_SWITCHED, notify);
    engine.off(events.DESTROYING, detach);
    if (engines.get(video) === engine) {
      engines.delete(video);
      notify();
    }
  };
  engines.set(video, engine);
  engine.on(events.AUDIO_TRACKS_UPDATED, notify);
  engine.on(events.AUDIO_TRACK_SWITCHED, notify);
  engine.on(events.DESTROYING, detach);
  notify();
}
function trackLabel(name?: string, language?: string) {
  if (!name || name === language) return language || "";
  return language ? `${name} · ${language}` : name;
}

export function audioChoices(video: AudioVideo) {
  const engine = engines.get(video);
  const tracks = engine ? [] : Array.from(video.audioTracks || []);
  const labels = engine
    ? engine.audioTracks.map((track) => trackLabel(track.name, track.lang))
    : tracks.map((track) => trackLabel(track.label, track.language));
  return {
    labels: labels.map((label, i) =>
      label && labels.indexOf(label) !== labels.lastIndexOf(label)
        ? `${label} (${i + 1})`
        : label,
    ),
    selected: engine
      ? engine.audioTrack
      : tracks.findIndex((track) => track.enabled),
  };
}
export function selectAudio(video: AudioVideo, index: number) {
  const engine = engines.get(video);
  if (engine) {
    if (engine.audioTracks[index]) engine.audioTrack = index;
    return;
  }
  const list = video.audioTracks;
  if (!list?.[index]) return;
  Array.from(list).forEach((track, i) => {
    track.enabled = i === index;
  });
}
export function watchAudio(video: AudioVideo, update: () => void) {
  let list: NativeTracks | undefined;
  const events = ["change", "addtrack", "removetrack"];
  function refresh() {
    if (list !== video.audioTracks) {
      events.forEach((e) => list?.removeEventListener(e, update));
      list = video.audioTracks;
      events.forEach((e) => list?.addEventListener(e, update));
    }
    update();
  }
  const signals = ["loadedmetadata", "emptied", changed];
  signals.forEach((e) => video.addEventListener(e, refresh));
  refresh();
  return () => {
    signals.forEach((e) => video.removeEventListener(e, refresh));
    events.forEach((e) => list?.removeEventListener(e, update));
  };
}
