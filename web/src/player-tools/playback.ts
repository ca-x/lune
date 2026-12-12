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
  return Number.isInteger(step) && step >= 3 && step <= 60 ? step : 5;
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

export function changeVolume(video: HTMLVideoElement, step: number) {
  const percent = Math.min(100, Math.max(0, Math.round(video.volume * 100) + step));
  video.muted = false;
  video.volume = percent / 100;
  return percent;
}

export function playerKeys(
  video: HTMLVideoElement,
  togglePlayback: (video: HTMLVideoElement) => void,
  {
    adjacent,
    fullscreen,
    notice,
    locked,
    t = (zh) => zh,
  }: {
    adjacent?: (delta: number) => boolean;
    fullscreen?: () => void;
    notice?: (text: string) => void;
    locked?: () => boolean;
    t?: (zh: string, en: string) => string;
  } = {},
) {
  const oldTab = video.getAttribute("tabindex");
  if (oldTab === null) video.tabIndex = 0;
  const doc = video.ownerDocument;
  const stage = video.closest(".cinema-stage");
  const neutral = (node: EventTarget | null) =>
    node === doc.body ||
    node === doc.documentElement ||
    (node instanceof HTMLElement && node.matches("main#content"));
  // The stage, its heading and the player chrome all belong to the player.
  const inside = (node: EventTarget | null) =>
    node instanceof Node && !!stage?.contains(node);
  // Keys pressed on a control belong to that control: Space activates a
  // button, arrows move a slider, and text goes into an input.
  const interactive = (node: EventTarget | null) =>
    node instanceof Element &&
    !!node.closest(
      "input, select, textarea, button, a[href], summary, [contenteditable], [role=button], [role=slider], [role=listbox], .art-lune-panel",
    );
  function keydown(event: KeyboardEvent) {
    // Native media buttons and the timeline retarget keyboard events to the
    // video host, but only the directly focused video matches :focus. The
    // player may also own focus on non-interactive chrome, or the page may
    // have nothing focused at all.
    const onVideo =
      event.target === video &&
      doc.activeElement === video &&
      video.matches(":focus");
    const seekFromControl =
      !event.altKey && (event.key === "ArrowLeft" || event.key === "ArrowRight") &&
      event.target instanceof HTMLElement && event.target === doc.activeElement &&
      inside(event.target) && event.target.matches(".art-bottom :is(button, [role=button])") &&
      !event.target.closest(".art-lune-panel, [role=menu], [role=listbox], [role=slider], [aria-expanded=true], [contenteditable]");
    const onPage =
      (neutral(event.target) || inside(event.target)) &&
      (neutral(doc.activeElement) || inside(doc.activeElement)) &&
      !interactive(event.target) &&
      !interactive(doc.activeElement);
    if (
      (!onVideo && !onPage && !seekFromControl) ||
      event.defaultPrevented ||
      event.isComposing ||
      locked?.() ||
      event.ctrlKey ||
      event.metaKey ||
      doc.designMode === "on" ||
      (event.target instanceof HTMLElement && event.target.isContentEditable) ||
      doc.getSelection()?.isCollapsed === false
    )
      return;
    const key = event.key.toLowerCase();
    // A non-modal popover may leave DOM focus on the page behind it. The
    // stage itself becomes a dialog while it fills the viewport.
    const overlays = doc.querySelectorAll(
      ":is(:popover-open, dialog[open], [role=dialog], [aria-modal=true], [role=menu], [role=listbox])",
    );
    if (
      Array.from(overlays).some(
        (el) => el !== stage && !stage?.contains(el) && el.getClientRects().length,
      )
    )
      return;
    if (event.altKey) {
      // Alt + ← / → changes episode, so it only applies to a series player.
      if (
        onPage &&
        adjacent &&
        !event.repeat &&
        (key === "arrowleft" || key === "arrowright") &&
        adjacent(key === "arrowleft" ? -1 : 1)
      ) {
        event.preventDefault();
        event.stopPropagation();
      }
      return;
    }
    const seekBy = (seconds: number) => {
      if (seekFromControl) video.focus({ preventScroll: true });
      const before = video.currentTime;
      jump(video, seconds);
      const moved = Math.round(Math.abs(video.currentTime - before));
      if (moved && notice)
        notice(
          seconds < 0
            ? t(`后退 ${moved} 秒`, `Back ${moved} s`)
            : t(`前进 ${moved} 秒`, `Forward ${moved} s`),
        );
    };
    const seekable =
      video.seekable.length > 0 && Number.isFinite(video.currentTime);
    const step = savedSeekStep();
    const left = key === "arrowleft" || key === "j";
    const right = key === "arrowright" || key === "l";
    if ((left || right) && seekable)
      seekBy(
        (left ? -1 : 1) *
          (key === "j" || key === "l" ? 10 : event.shiftKey ? step * 5 : step),
      );
    else if (key === "," || key === ".")
      // Frame stepping only makes sense while paused.
      seekable && video.paused && seekBy((key === "," ? -1 : 1) / 30);
    else if ((key === "home" || key === "end") && seekable)
      Number.isFinite(video.duration) &&
        video.duration > 0 &&
        seekBy((key === "home" ? 0 : video.duration) - video.currentTime);
    else if (/^[0-9]$/.test(key) && seekable && Number.isFinite(video.duration) && video.duration > 0) {
      const fraction = Number(key) / 10;
      jump(video, video.duration * fraction - video.currentTime);
    } else if (key === "arrowup" || key === "arrowdown") {
      const percent = changeVolume(video, key === "arrowup" ? 10 : -10);
      notice?.(t(`音量 ${percent}%`, `Volume ${percent}%`));
    } else if (key === " " || key === "k") {
      if (!event.repeat) togglePlayback(video);
    } else if (key === "m") {
      if (!event.repeat) {
        video.muted = !video.muted;
        notice?.(video.muted ? t("静音", "Muted") : t("取消静音", "Unmuted"));
      }
    } else if (key === "f" && (fullscreen || doc.fullscreenEnabled)) {
      if (!event.repeat) {
        if (fullscreen) fullscreen();
        else void (doc.fullscreenElement ? doc.exitFullscreen() : (stage ?? video).requestFullscreen()).catch(() => {});
      }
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
