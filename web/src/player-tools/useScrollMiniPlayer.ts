import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import { pageScrollViewport } from "../pageScroll";
import "./scroll-mini-player.css";

type PlatformVideo = HTMLVideoElement & {
  webkitPresentationMode?: string;
  webkitDisplayingFullscreen?: boolean;
};

export function useScrollMiniPlayer({ frame, playback, enabled }: {
  frame: RefObject<HTMLDivElement | null>;
  playback: RefObject<HTMLDivElement | null>;
  enabled: boolean;
}) {
  const [floating, setFloating] = useState(false);
  const returning = useRef(false);

  useEffect(() => {
    const slot = playback.current;
    const stage = frame.current;
    if (!enabled || !slot || !stage || typeof IntersectionObserver !== "function") {
      setFloating(false);
      return;
    }
    const desktop = matchMedia("(min-width: 62rem) and (pointer: fine)");
    const doc = slot.ownerDocument;
    const viewport = pageScrollViewport();
    let video: PlatformVideo | null = null;

    function sync() {
      if (!slot || !stage) return;
      if (!video || !slot.contains(video)) video = slot.querySelector<PlatformVideo>(".art-media video");
      const aboveViewport = slot.getBoundingClientRect().bottom <= (viewport?.getBoundingClientRect().top ?? 0);
      if (!aboveViewport) returning.current = false;
      const rendered = slot.hasAttribute("data-mini");
      const media = video?.closest<HTMLElement>(".art-media");
      const presentation = video?.webkitPresentationMode;
      if (!video || !media || !desktop.matches || !aboveViewport || returning.current ||
          doc.fullscreenElement || doc.pictureInPictureElement === video ||
          presentation === "picture-in-picture" || presentation === "fullscreen" || video.webkitDisplayingFullscreen ||
          stage.hasAttribute("data-web-fullscreen") || video.ended || video.error || !video.videoWidth ||
          (!rendered && (video.paused || video.readyState < video.HAVE_CURRENT_DATA))) {
        setFloating(false);
        return;
      }
      if (!rendered) {
        const height = media.getBoundingClientRect().height;
        if (!height) return;
        slot.style.setProperty("--cinema-mini-slot-height", `${height}px`);
      }
      setFloating(true);
    }

    const intersection = new IntersectionObserver(sync, { root: viewport });
    intersection.observe(slot);
    const size = typeof ResizeObserver === "function" ? new ResizeObserver(sync) : undefined;
    size?.observe(slot);
    const children = new MutationObserver(() => {
      if (!video || !slot.contains(video)) sync();
    });
    children.observe(slot, { subtree: true, childList: true });
    const events = ["play", "playing", "pause", "ended", "emptied", "error", "enterpictureinpicture", "leavepictureinpicture",
      "webkitpresentationmodechanged", "webkitbeginfullscreen", "webkitendfullscreen"];
    for (const event of events) slot.addEventListener(event, sync, true);
    desktop.addEventListener("change", sync);
    doc.addEventListener("fullscreenchange", sync);
    sync();
    return () => {
      intersection.disconnect();
      size?.disconnect();
      children.disconnect();
      for (const event of events) slot.removeEventListener(event, sync, true);
      desktop.removeEventListener("change", sync);
      doc.removeEventListener("fullscreenchange", sync);
      slot.style.removeProperty("--cinema-mini-slot-height");
    };
  }, [enabled, frame, playback]);

  const returnToVideo = useCallback(() => {
    const slot = playback.current;
    if (!slot) return;
    returning.current = true;
    slot.scrollIntoView({ block: "center", behavior: "instant" });
    slot.querySelector("video")?.focus({ preventScroll: true });
    setFloating(false);
  }, [playback]);

  return { floating: enabled && floating, returnToVideo };
}
