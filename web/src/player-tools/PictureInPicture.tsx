import { useEffect, useState } from "react";
import type Artplayer from "artplayer";
import { PictureInPicture2 } from "lucide-react";
import { useText } from "../preferences";

type PresentationMode = "inline" | "picture-in-picture" | "fullscreen";
type WebKitVideo = HTMLVideoElement & {
  webkitPresentationMode?: PresentationMode;
  webkitSupportsPresentationMode?: (mode: PresentationMode) => boolean;
  webkitSetPresentationMode?: (mode: PresentationMode) => void;
};

function state(video: WebKitVideo) {
  const doc = video.ownerDocument;
  const standardAPI = typeof video.requestPictureInPicture === "function";
  const standard = standardAPI && doc.pictureInPictureEnabled;
  const webkit = !standardAPI && typeof video.webkitSetPresentationMode === "function" &&
    video.webkitSupportsPresentationMode?.("picture-in-picture") === true;
  return {
    standard,
    webkit,
    active: doc.pictureInPictureElement === video || video.webkitPresentationMode === "picture-in-picture",
    ready: !video.error && video.readyState >= video.HAVE_METADATA && video.videoWidth > 0,
  };
}

async function leave(video: WebKitVideo) {
  const doc = video.ownerDocument;
  if (doc.pictureInPictureElement === video) await doc.exitPictureInPicture();
  else if (video.webkitPresentationMode === "picture-in-picture") video.webkitSetPresentationMode?.("inline");
}

export default function PictureInPicture({ art }: { art: Artplayer }) {
  const t = useText();
  const video: WebKitVideo = art.video;
  const [current, setCurrent] = useState(() => state(video));
  const [error, setError] = useState("");
  useEffect(() => {
    const events = ["loadedmetadata", "emptied", "resize", "error", "playing", "enterpictureinpicture", "leavepictureinpicture", "webkitpresentationmodechanged"];
    function sync() { setCurrent(state(video)); }
    for (const event of events) video.addEventListener(event, sync);
    sync();
    return () => {
      for (const event of events) video.removeEventListener(event, sync);
      void leave(video).catch(() => {});
    };
  }, [video]);

  if (!current.standard && !current.webkit && !current.active) return null;
  const label = t("画中画", "Picture-in-picture");
  const available = current.ready || current.active;
  async function toggle() {
    if (!available) return;
    setError("");
    try {
      if (state(video).active) await leave(video);
      else if (current.standard) await video.requestPictureInPicture();
      else video.webkitSetPresentationMode?.("picture-in-picture");
      if (!video.isConnected) await leave(video);
    } catch {
      if (art.isDestroy) return;
      const message = t("无法切换画中画。", "Could not switch picture-in-picture.");
      art.notice.show = message;
      setError(message);
    }
  }
  return <>
    <button type="button" className="art-lune-pip" aria-label={label}
      title={current.active ? t("退出画中画", "Exit picture-in-picture") : label}
      aria-pressed={current.active} aria-disabled={!available || undefined} onClick={() => void toggle()}>
      <PictureInPicture2 size={18} aria-hidden />
    </button>
    <span className="sr-only" role="status">{error}</span>
  </>;
}
