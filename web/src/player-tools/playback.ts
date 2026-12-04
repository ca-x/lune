export function savedValue(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}
export function storeValue(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    /* Storage is optional in private browsing. */
  }
}
export function seekStep(raw: string | null) {
  const step = Number(raw);
  return Number.isInteger(step) && step >= 3 && step <= 60 ? step : 10;
}

export function savedSeekStep() {
  return seekStep(savedValue("lune.seekStep") ?? savedValue("seek_time"));
}

export function adjacentEpisode(
  params: URLSearchParams,
  episode: number,
  delta: number,
  count: number,
) {
  const next = episode + delta;
  if (next < 1 || next > count) return null;
  const updated = new URLSearchParams(params);
  for (const key of ["index", "t", "time"]) updated.delete(key);
  updated.set("episode", String(next));
  return updated;
}

export function jump(video: HTMLVideoElement, seconds: number) {
  const ranges = video.seekable;
  if (!ranges.length || !Number.isFinite(video.currentTime)) return;
  const time = video.currentTime + seconds;
  // Snap across discontinuities in the direction of travel.
  for (let i = 0; i < ranges.length; i++) {
    if (time < ranges.start(i)) {
      video.currentTime =
        seconds < 0 && i > 0 ? ranges.end(i - 1) : ranges.start(i);
      return;
    }
    if (time <= ranges.end(i)) {
      video.currentTime = time;
      return;
    }
  }
  video.currentTime = ranges.end(ranges.length - 1);
}

export function playerKeys(
  video: HTMLVideoElement,
  step: number,
  adjacent: (delta: number) => boolean,
  togglePlayback: (video: HTMLVideoElement) => void,
) {
  const oldTab = video.getAttribute("tabindex");
  if (oldTab === null) video.tabIndex = 0;
  const doc = video.ownerDocument;
  const neutral = (node: EventTarget | null) =>
    node === doc.body ||
    node === doc.documentElement ||
    (node instanceof HTMLElement && node.matches("main#content"));
  function keydown(event: KeyboardEvent) {
    // Native media buttons and the timeline retarget keyboard events to the
    // video host, but only the directly focused video matches :focus.
    const onVideo =
      event.target === video &&
      doc.activeElement === video &&
      video.matches(":focus");
    const onPage = neutral(event.target) && neutral(doc.activeElement);
    if (
      (!onVideo && !onPage) ||
      event.defaultPrevented ||
      event.isComposing ||
      event.ctrlKey ||
      event.metaKey ||
      event.shiftKey ||
      doc.designMode === "on" ||
      (event.target instanceof HTMLElement && event.target.isContentEditable) ||
      doc.getSelection()?.isCollapsed === false ||
      !/^\/play\/?$/.test(doc.location.pathname)
    )
      return;
    const key = event.key.toLowerCase();
    if (
      onPage &&
      (event.altKey ||
        ![" ", "arrowleft", "arrowright", "arrowup", "arrowdown", "f"].includes(
          key,
        ))
    )
      return;
    // A non-modal popover may leave DOM focus on the page behind it.
    const overlays = doc.querySelectorAll(
      ":is(:popover-open, dialog[open], [role=dialog], [aria-modal=true], [role=menu], [role=listbox])",
    );
    if (Array.from(overlays).some((el) => el.getClientRects().length)) return;
    if (event.altKey) {
      if (
        !event.repeat &&
        (key === "arrowleft" || key === "arrowright") &&
        adjacent(key === "arrowleft" ? -1 : 1)
      ) {
        event.preventDefault();
        event.stopPropagation();
      }
      return;
    }
    if (key === "arrowleft" || key === "arrowright")
      jump(video, key === "arrowleft" ? -step : step);
    else if (key === "arrowup" || key === "arrowdown")
      video.volume = Math.min(
        1,
        Math.max(
          0,
          Math.round((video.volume + (key === "arrowup" ? 0.1 : -0.1)) * 100) /
            100,
        ),
      );
    else if (key === " " || key === "k") {
      if (!event.repeat) togglePlayback(video);
    } else if (key === "m") {
      if (!event.repeat) video.muted = !video.muted;
    } else if (key === "f" && doc.fullscreenEnabled) {
      if (!event.repeat)
        void (
          doc.fullscreenElement
            ? doc.exitFullscreen()
            : (video.closest(".cinema-stage") ?? video).requestFullscreen()
        ).catch(() => {});
    } else return;
    event.preventDefault();
    event.stopPropagation();
  }
  // Capture before the browser forwards video keystrokes to its native controls.
  doc.addEventListener("keydown", keydown, true);
  return () => {
    doc.removeEventListener("keydown", keydown, true);
    if (oldTab === null) video.removeAttribute("tabindex");
  };
}

/** The shell owns the speed selector and persisted value. load() may reset playbackRate
 * during HLS attachment or relay fallback, so restore it when metadata is available. */
export function keepSpeed(video: HTMLVideoElement) {
  function restore() {
    const speed = Number(savedValue("lune.speed"));
    if (![0.5, 0.75, 1, 1.25, 1.5, 1.75, 2].includes(speed)) return;
    if (video.defaultPlaybackRate !== speed) video.defaultPlaybackRate = speed;
    if (video.playbackRate !== speed) video.playbackRate = speed;
  }
  function rememberDefault() {
    if (
      video.playbackRate === Number(savedValue("lune.speed")) &&
      video.defaultPlaybackRate !== video.playbackRate
    )
      video.defaultPlaybackRate = video.playbackRate;
  }
  const controlsList = (
    video as HTMLVideoElement & { controlsList?: DOMTokenList }
  ).controlsList;
  const hadRate = controlsList?.contains("noplaybackrate");
  controlsList?.add("noplaybackrate");
  restore();
  video.addEventListener("loadedmetadata", restore);
  video.addEventListener("ratechange", rememberDefault);
  return () => {
    video.removeEventListener("loadedmetadata", restore);
    video.removeEventListener("ratechange", rememberDefault);
    if (!hadRate) controlsList?.remove("noplaybackrate");
  };
}
