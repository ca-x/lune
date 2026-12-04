import { createContext, useEffect, useState, type ReactNode } from "react";
import { Maximize, Minimize, Monitor } from "lucide-react";
import { useText } from "../preferences";
import { useWebFullscreen } from "./useWebFullscreen";
import "./cinema.css";

export const FullscreenActions = createContext<ReactNode>(null);

type NativeVideo = HTMLVideoElement & { webkitEnterFullscreen?: () => void };

export default function PlayerStage({ title, heading, children }: {
  title: string;
  heading?: ReactNode;
  children: ReactNode;
}) {
  const t = useText();
  const { stage, webToggle, webFullscreen, toggleWebFullscreen } = useWebFullscreen();
  const [nativeFullscreen, setNativeFullscreen] = useState(false);
  const [fullscreenError, setFullscreenError] = useState(false);
  const supportsNativeFullscreen = document.fullscreenEnabled || "webkitEnterFullscreen" in HTMLVideoElement.prototype;

  useEffect(() => {
    function sync() {
      setNativeFullscreen(stage.current === document.fullscreenElement);
    }
    document.addEventListener("fullscreenchange", sync);
    return () => document.removeEventListener("fullscreenchange", sync);
  }, [stage]);

  async function toggleNativeFullscreen() {
    const frame = stage.current;
    if (!frame) return;
    setFullscreenError(false);
    try {
      if (document.fullscreenElement === frame) await document.exitFullscreen();
      else if (document.fullscreenEnabled) await frame.requestFullscreen();
      else frame.querySelector<NativeVideo>("video")?.webkitEnterFullscreen?.();
    } catch {
      setFullscreenError(true);
    }
  }

  const webLabel = t("网页全屏", "Web fullscreen");
  const nativeLabel = t("全屏", "Fullscreen");
  const actions = <>
    <button type="button" ref={webToggle} aria-pressed={webFullscreen} aria-label={webLabel}
      title={webFullscreen ? t("退出网页全屏", "Exit web fullscreen") : webLabel} onClick={toggleWebFullscreen}>
      <Monitor size={18} aria-hidden />
    </button>
    {supportsNativeFullscreen && (
      <button type="button" aria-pressed={nativeFullscreen} aria-label={nativeLabel}
        title={nativeFullscreen ? t("退出全屏", "Exit fullscreen") : nativeLabel} onClick={toggleNativeFullscreen}>
        {nativeFullscreen ? <Minimize size={18} aria-hidden /> : <Maximize size={18} aria-hidden />}
      </button>
    )}
  </>;

  return (
    <div ref={stage} className="cinema-stage" data-web-fullscreen={webFullscreen || undefined}
      role={webFullscreen ? "dialog" : undefined} aria-modal={webFullscreen || undefined}
      aria-label={webFullscreen ? title : undefined}>
      {heading}
      <div className="cinema-playback">
        <FullscreenActions.Provider value={actions}>{children}</FullscreenActions.Provider>
        {fullscreenError && <p className="cinema-fullscreen-error" role="status">
          {t("浏览器未能进入全屏。", "The browser could not enter fullscreen.")}
        </p>}
      </div>
    </div>
  );
}
