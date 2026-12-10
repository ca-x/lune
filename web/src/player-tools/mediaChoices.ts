import type Hls from "hls.js";

type NativeTrack = { label: string; language: string; enabled: boolean };
type NativeTracks = EventTarget & ArrayLike<NativeTrack>;
type AudioVideo = HTMLVideoElement & { audioTracks?: NativeTracks };
export type PlayerAudioTracks = {
  options: { id: string; label: string }[];
  selected: string;
  select: (id: string) => void;
  status?: string;
};
const engines = new WeakMap<HTMLVideoElement, Hls>();
const changed = "lune-media-choices";

/** Connect the active HLS instance without opening a second stream. */
export function bindHlsChoices(video: HTMLVideoElement, engine: Hls) {
  const events = (engine.constructor as typeof Hls).Events;
  const updates = [
    events.MANIFEST_PARSED,
    events.LEVELS_UPDATED,
    events.LEVEL_SWITCHING,
    events.AUDIO_TRACKS_UPDATED,
    events.AUDIO_TRACK_SWITCHED,
    events.SUBTITLE_TRACKS_UPDATED,
    events.SUBTITLE_TRACK_SWITCH,
    events.ERROR,
  ];
  const notify = () => video.dispatchEvent(new Event(changed));
  const detach = () => {
    updates.forEach((event) => engine.off(event, notify));
    engine.off(events.DESTROYING, detach);
    if (engines.get(video) === engine) {
      engines.delete(video);
      notify();
    }
  };
  engines.set(video, engine);
  updates.forEach((event) => engine.on(event, notify));
  engine.on(events.DESTROYING, detach);
  notify();
}
function trackLabel(name?: string, language?: string) {
  if (!name || name === language) return language || "";
  return language ? `${name} · ${language}` : name;
}

function distinguishLabels(labels: string[]) {
  return labels.map((label, i) =>
    label && labels.indexOf(label) !== labels.lastIndexOf(label)
      ? `${label} (${i + 1})`
      : label,
  );
}

export function audioChoices(video: AudioVideo) {
  const engine = engines.get(video);
  const tracks = engine ? [] : Array.from(video.audioTracks || []);
  const labels = engine
    ? engine.audioTracks.map((track) => trackLabel(track.name, track.lang))
    : tracks.map((track) => trackLabel(track.label, track.language));
  return {
    labels: distinguishLabels(labels),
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

export function qualityChoices(video: HTMLVideoElement) {
  const engine = engines.get(video);
  if (!engine || engine.levels.length < 2) return { labels: [], selected: -1 };
  const { levels, manualLevel } = engine;
  const labels = levels.map((level) => {
    const resolution = level.height ? `${level.height}p` : "";
    const bitrate = level.bitrate ? `${Math.round(level.bitrate / 1000)} kbps` : "";
    if (!resolution) return bitrate;
    if (bitrate && levels.some((other) => other !== level && other.height === level.height)) {
      return `${resolution} · ${bitrate}`;
    }
    return resolution;
  });
  return { labels: distinguishLabels(labels), selected: levels[manualLevel] ? manualLevel : -1 };
}

export function selectQuality(video: HTMLVideoElement, index: number) {
  const engine = engines.get(video);
  if (engine && (index === -1 || engine.levels[index]) && engine.manualLevel !== index) {
    engine.nextLevel = index;
  }
}

function browserSubtitles(video: HTMLVideoElement, engine?: Hls) {
  const owned = new Set(engine?.allSubtitleTracks.map((track) => track.trackNode?.track));
  video.querySelectorAll<HTMLTrackElement>("track[data-lune-danmu]").forEach((node) => owned.add(node.track));
  return Array.from(video.textTracks || []).filter((track) =>
    (track.kind === "subtitles" || track.kind === "captions") && !owned.has(track),
  );
}

export function subtitleChoices(video: HTMLVideoElement) {
  const engine = engines.get(video);
  const native = browserSubtitles(video, engine);
  const choices = [
    ...(engine?.subtitleTracks || []).map((track, i) => ({
      value: `hls:${i}`,
      label: trackLabel(track.name, track.lang),
    })),
    ...native.map((track, i) => ({
      value: `native:${i}`,
      label: trackLabel(track.label, track.language),
    })),
  ];
  const nativeSelected = native.findIndex((track) => track.mode === "showing");
  let selected = "off";
  if (engine?.subtitleDisplay && engine.subtitleTracks[engine.subtitleTrack]) {
    selected = `hls:${engine.subtitleTrack}`;
  } else if (nativeSelected >= 0) {
    selected = `native:${nativeSelected}`;
  }
  const labels = distinguishLabels(choices.map((choice) => choice.label));
  return { options: choices.map((choice, i) => ({ ...choice, label: labels[i] })), selected };
}

export function selectSubtitle(video: HTMLVideoElement, value: string) {
  const engine = engines.get(video);
  const native = browserSubtitles(video, engine);
  const [kind, index] = value.split(":");
  const trackIndex = Number(index);
  const hlsTrack = kind === "hls" && engine?.subtitleTracks[trackIndex];
  const nativeTrack = kind === "native" && native[trackIndex];
  if (value !== "off" && !hlsTrack && !nativeTrack) return;
  if (engine) {
    engine.subtitleDisplay = !!hlsTrack;
    engine.subtitleTrack = hlsTrack ? trackIndex : -1;
  }
  native.forEach((track) => {
    track.mode = track === nativeTrack ? "showing" : "disabled";
  });
}

export function watchMediaChoices(video: AudioVideo, update: () => void) {
  let audio: NativeTracks | undefined;
  let text: TextTrackList | undefined;
  const events = ["change", "addtrack", "removetrack"];
  function refresh() {
    if (audio !== video.audioTracks || text !== video.textTracks) {
      for (const event of events) {
        audio?.removeEventListener(event, update);
        text?.removeEventListener(event, update);
        video.audioTracks?.addEventListener(event, update);
        video.textTracks?.addEventListener(event, update);
      }
      audio = video.audioTracks;
      text = video.textTracks;
    }
    update();
  }
  const signals = ["loadedmetadata", "emptied", changed];
  signals.forEach((e) => video.addEventListener(e, refresh));
  refresh();
  return () => {
    signals.forEach((e) => video.removeEventListener(e, refresh));
    for (const event of events) {
      audio?.removeEventListener(event, update);
      text?.removeEventListener(event, update);
    }
  };
}
